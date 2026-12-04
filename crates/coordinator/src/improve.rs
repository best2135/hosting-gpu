use std::{io, path::PathBuf, process::Stdio, sync::Arc, time::Duration};

use axum::{Extension, Json, Router, extract::State, http::StatusCode, routing::get};
use protocol::{ImproveMessage, ImproveRole, ImproveState, ImproveThread, Me};
use serde::Deserialize;
use tokio::{io::AsyncWriteExt, process::Command, sync::Mutex, time::timeout};

use crate::store::Store;

const TITLE: &str = "Improve hosting-gpu";
const CLI_TIMEOUT: Duration = Duration::from_secs(30);
const PREAMBLE: &str = "This is the shared improvement thread for the hosting-gpu dashboard. \
Messages come from different tailnet users and are prefixed [from <login>]. \
Put each change on its own branch from origin/main and open a PR for the owner to merge. \
Never push to main, restart or touch the running hosting-gpu-coordinator service, or modify the production checkout. \
Keep replies short.";

type ApiError = (StatusCode, String);

#[derive(Clone)]
pub struct Improve {
    store: Store,
    bin: PathBuf,
    project: PathBuf,
    model: Option<(String, String)>,
    creating: Arc<Mutex<Option<String>>>,
}

impl Improve {
    pub fn routes(
        store: Store,
        bin: PathBuf,
        project: PathBuf,
        model: Option<(String, String)>,
    ) -> Router {
        Router::new()
            .route("/improve", get(show).post(post))
            .with_state(Self {
                store,
                bin,
                project,
                model,
                creating: Arc::default(),
            })
    }

    async fn cli(&self, mut command: Command, input: Option<&str>) -> Result<Vec<u8>, ApiError> {
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Improve is not set up on this coordinator.".into(),
                )
            } else {
                bad_gateway(error)
            }
        })?;
        let stdin = child.stdin.take();
        let (sent, output) = timeout(CLI_TIMEOUT, async {
            tokio::join!(
                async {
                    if let (Some(mut stdin), Some(input)) = (stdin, input) {
                        stdin.write_all(input.as_bytes()).await?;
                    }
                    Ok::<(), io::Error>(())
                },
                child.wait_with_output(),
            )
        })
        .await
        .map_err(|_| bad_gateway("T3 CLI timed out"))?;
        let output = output.map_err(bad_gateway)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.trim();
            return Err(if detail.is_empty() {
                bad_gateway(output.status)
            } else {
                bad_gateway(detail)
            });
        }
        sent.map_err(bad_gateway)?;
        Ok(output.stdout)
    }

    async fn read(&self) -> Result<Option<ImproveThread>, ApiError> {
        let mut command = Command::new(&self.bin);
        let Some(id) = self.store.improve_thread_id().await.map_err(internal)? else {
            command.arg("--version");
            self.cli(command, None).await?;
            return Ok(None);
        };
        command.args(["thread", "show", "--json", "--messages", "100", &id]);
        parse_show(&self.cli(command, None).await?)
            .map(Some)
            .map_err(bad_gateway)
    }

    async fn send(&self, message: String) -> Result<(), ApiError> {
        let mut command = Command::new(&self.bin);
        let mut created = self.creating.lock().await;
        let id = match created.as_deref() {
            Some(id) => {
                self.store
                    .insert_improve_thread(id)
                    .await
                    .map_err(internal)?;
                created.take()
            }
            None => self.store.improve_thread_id().await.map_err(internal)?,
        };
        if let Some(id) = id {
            drop(created);
            command.args(["thread", "send", "--json", &id, "-"]);
            self.cli(command, Some(&message)).await?;
        } else {
            command.args([
                "thread",
                "start",
                "--json",
                "--title",
                TITLE,
                "--worktree",
                "origin/main",
                "--branch",
                "improve/shared",
            ]);
            if let Some((provider, model)) = &self.model {
                command.args(["--provider", provider, "--model", model]);
            }
            command.arg(&self.project).arg("-");
            let first = format!("{PREAMBLE}\n\n{message}");
            let output = self.cli(command, Some(&first)).await?;
            let Started { thread_id } = serde_json::from_slice(&output).map_err(bad_gateway)?;
            // Retain the ID if SQLite rejects the write so a retry cannot start a second thread.
            *created = Some(thread_id.clone());
            self.store
                .insert_improve_thread(&thread_id)
                .await
                .map_err(internal)?;
            *created = None;
        }
        Ok(())
    }
}

async fn show(State(improve): State<Improve>) -> Result<Json<ImproveState>, ApiError> {
    let state = match improve.read().await {
        Ok(thread) => ImproveState {
            thread,
            available: true,
        },
        Err((StatusCode::SERVICE_UNAVAILABLE, _)) => ImproveState {
            thread: None,
            available: false,
        },
        Err(error) => return Err(error),
    };
    Ok(Json(state))
}

#[derive(Deserialize)]
struct Prompt {
    message: String,
}

async fn post(
    State(improve): State<Improve>,
    Extension(caller): Extension<Me>,
    Json(prompt): Json<Prompt>,
) -> Result<StatusCode, ApiError> {
    let message = prompt.message.trim();
    if message.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Enter a message.".into()));
    }
    let message = format!("[from {}] {}", caller.login.0, message);
    // Persist the created thread even if the HTTP request is dropped.
    tokio::spawn(async move { improve.send(message).await })
        .await
        .map_err(internal)??;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Started {
    thread_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Thread {
    thread_id: String,
    link: String,
    title: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Message {
    role: ImproveRole,
    text: String,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Shown {
    thread: T3Thread,
    messages: Vec<T3Message>,
}

fn parse_show(output: &[u8]) -> serde_json::Result<ImproveThread> {
    let Shown { thread, messages } = serde_json::from_slice(output)?;
    let messages = messages
        .into_iter()
        .map(|message| {
            let mut text = message.text;
            if message.role == ImproveRole::User
                && let Some(body) = text
                    .strip_prefix(PREAMBLE)
                    .and_then(|rest| rest.strip_prefix("\n\n"))
            {
                text = body.to_owned();
            }
            ImproveMessage {
                role: message.role,
                text,
                created_at: message.created_at,
            }
        })
        .collect();
    Ok(ImproveThread {
        thread_id: thread.thread_id,
        link: thread.link,
        title: thread.title,
        status: thread.status,
        messages,
    })
}

fn bad_gateway(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::BAD_GATEWAY, format!("T3 CLI: {error}"))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!("Improve: {error}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not save or load the shared thread.".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_captured_t3_thread_show() {
        let thread = parse_show(include_bytes!("fixtures/t3-thread-show.json")).unwrap();
        assert_eq!(thread.title, "scratch: improve CLI probe");
        assert_eq!(thread.status, "waiting");
        assert!(
            thread
                .link
                .ends_with("mcp%3A00000000-0000-4000-8000-000000000001")
        );
        assert_eq!(
            thread.messages,
            [
                ImproveMessage {
                    role: ImproveRole::User,
                    text: "reply with the word ok".into(),
                    created_at: None
                },
                ImproveMessage {
                    role: ImproveRole::Assistant,
                    text: "ok".into(),
                    created_at: None
                },
            ],
        );
    }

    #[tokio::test]
    async fn concurrent_first_posts_share_one_thread_and_reuse_it_after_restart() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("coordinator.db");
        let db = db_path.to_str().unwrap();
        let bin = dir.path().join("t3-test");
        std::fs::write(
            &bin,
            r#"#!/bin/sh
set -eu
case "$2" in
    start)
        test "$*" = "thread start --json --title Improve hosting-gpu --worktree origin/main --branch improve/shared . -"
        test ! -e "$0.first"
        cat > "$0.first"
        printf '{"threadId":"shared-test"}\n'
        ;;
    send)
        test "$*" = "thread send --json shared-test -"
        cat > "$0.next"
        ;;
    *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let make_state = |store| Improve {
            store,
            bin: bin.clone(),
            project: ".".into(),
            model: None,
            creating: Arc::default(),
        };
        let improve = make_state(Store::open(db).await.unwrap());
        let alice = "[from alice@github] Improve the host list.";
        let bob = "[from bob@github] Improve the job form.";
        let (one, two) = tokio::join!(improve.send(alice.into()), improve.send(bob.into()));
        one.unwrap();
        two.unwrap();
        let first = std::fs::read_to_string(bin.with_extension("first")).unwrap();
        let next = std::fs::read_to_string(bin.with_extension("next")).unwrap();
        let prompt = first.strip_prefix(&format!("{PREAMBLE}\n\n")).unwrap();
        assert!((prompt == alice && next == bob) || (prompt == bob && next == alice));
        drop(improve);

        let restarted = make_state(Store::open(db).await.unwrap());
        let after_restart = "[from alice@github] Show the previous result.";
        restarted.send(after_restart.into()).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(bin.with_extension("next")).unwrap(),
            after_restart,
        );
    }
}
