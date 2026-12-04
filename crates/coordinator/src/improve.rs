use std::{
    io,
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{Extension, Json, Router, extract::State, http::StatusCode, routing::get};
use protocol::{ImproveMessage, ImproveRole, ImproveState, ImproveThread, Me};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{io::AsyncWriteExt, process::Command, sync::Mutex, time::timeout};

use crate::store::Store;

const TITLE: &str = "Improve hosting-gpu";
const CLI_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(300);
const CACHE_TTL: Duration = Duration::from_secs(2);
const PREAMBLE: &str = "This is the shared improvement thread for the hosting-gpu dashboard. \
Messages come from different tailnet users and are prefixed [from <login>]. \
Put each change on its own branch from origin/main and open a PR for the owner to merge. \
Never push to main, restart or touch the running hosting-gpu-coordinator service, or modify the production checkout. \
Keep replies short.";

type ApiError = (StatusCode, String);
type StateResult = Result<ImproveState, ApiError>;

#[derive(Default)]
struct PollState {
    available: Option<bool>,
    cached: Option<(Instant, StateResult)>,
}

enum CliError {
    Unavailable,
    Failed(String),
}

impl CliError {
    fn failed(error: impl std::fmt::Display) -> Self {
        Self::Failed(error.to_string())
    }

    fn missing_thread(&self, id: &str) -> bool {
        let Self::Failed(detail) = self else {
            return false;
        };
        let missing = format!("Thread {id} was not found.");
        let gone = format!("Thread {id} is no longer available.");
        detail.lines().any(|line| {
            let line = line.trim();
            line == missing || line == gone
        })
    }
}

impl From<CliError> for ApiError {
    fn from(error: CliError) -> Self {
        match error {
            CliError::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Improve is not set up on this coordinator.".into(),
            ),
            CliError::Failed(detail) => bad_gateway(detail),
        }
    }
}

#[derive(Clone)]
pub struct Improve {
    store: Store,
    bin: PathBuf,
    project: PathBuf,
    model: Option<(String, String)>,
    creating: Arc<Mutex<Option<String>>>,
    polling: Arc<Mutex<PollState>>,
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
                polling: Arc::default(),
            })
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.bin);
        command.args(["--log-level", "error"]);
        command
    }

    async fn cli(
        mut command: Command,
        input: Option<&str>,
        deadline: Duration,
    ) -> Result<Vec<u8>, CliError> {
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
                CliError::Unavailable
            } else {
                CliError::failed(error)
            }
        })?;
        let stdin = child.stdin.take();
        let (sent, output) = timeout(deadline, async {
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
        .map_err(|_| CliError::failed("command timed out"))?;
        let output = output.map_err(CliError::failed)?;
        if !output.status.success() {
            if output.status.code() == Some(127) {
                return Err(CliError::Unavailable);
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            // Without stderr, stdout may hold a whole stack trace; its first line names the error.
            let detail = if stderr.trim().is_empty() {
                stdout.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("")
            } else {
                stderr.trim()
            };
            let tail = detail
                .char_indices()
                .rev()
                .nth(2047)
                .map_or(detail, |(start, _)| &detail[start..]);
            return Err(if detail.is_empty() {
                CliError::failed(output.status)
            } else {
                CliError::failed(tail)
            });
        }
        if let Err(error) = sent
            && error.kind() != io::ErrorKind::BrokenPipe
        {
            return Err(CliError::failed(error));
        }
        Ok(output.stdout)
    }

    async fn clear_stale_thread(&self, id: &str, error: &CliError) -> Result<bool, ApiError> {
        let stale = error.missing_thread(id);
        if stale {
            self.store
                .delete_improve_thread(id)
                .await
                .map_err(internal)?;
        }
        Ok(stale)
    }

    async fn read(&self, available: Option<bool>) -> StateResult {
        let mut command = self.command();
        let Some(id) = self.store.improve_thread_id().await.map_err(internal)? else {
            // Only a working CLI is remembered, so installing t3 later takes effect without a restart.
            let available = match available {
                Some(true) => true,
                _ => {
                    command.arg("--version");
                    Self::cli(command, None, CLI_TIMEOUT).await?;
                    true
                }
            };
            return Ok(ImproveState {
                thread: None,
                available,
            });
        };
        command.args(["thread", "show", "--json", "--messages", "100", &id]);
        let thread = match Self::cli(command, None, CLI_TIMEOUT).await {
            Ok(output) => Some(parse_show(&output).map_err(bad_gateway)?),
            Err(error) => {
                if !self.clear_stale_thread(&id, &error).await? {
                    return Err(error.into());
                }
                None
            }
        };
        Ok(ImproveState {
            thread,
            available: true,
        })
    }

    async fn state(&self) -> StateResult {
        let mut polling = self.polling.lock().await;
        if let Some((at, state)) = &polling.cached
            && at.elapsed() < CACHE_TTL
        {
            return state.clone();
        }
        let state = match self.read(polling.available).await {
            Err((StatusCode::SERVICE_UNAVAILABLE, _)) => Ok(ImproveState {
                thread: None,
                available: false,
            }),
            result => result,
        };
        if let Ok(state) = &state {
            polling.available = Some(state.available);
        }
        polling.cached = Some((Instant::now(), state.clone()));
        state
    }

    async fn submit(&self, message: String) -> Result<(), ApiError> {
        let result = self.send(message).await;
        let mut polling = self.polling.lock().await;
        match result {
            Ok(()) => polling.available = Some(true),
            Err((StatusCode::SERVICE_UNAVAILABLE, _)) => polling.available = Some(false),
            Err(_) => {}
        }
        polling.cached = None;
        result
    }

    async fn send(&self, message: String) -> Result<(), ApiError> {
        // A thread deleted in T3 is replaced, and the message goes to the new one.
        for _ in 0..2 {
            let mut created = self.creating.lock().await;
            let Some(id) = self.thread_id(&mut created).await? else {
                return self.start(&mut created, &message).await;
            };
            drop(created);
            let mut command = self.command();
            command.args(["thread", "send", "--json", &id, "-"]);
            match Self::cli(command, Some(&message), CLI_TIMEOUT).await {
                Ok(_) => return Ok(()),
                Err(error) if self.clear_stale_thread(&id, &error).await? => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(bad_gateway("the T3 thread disappeared twice; try again"))
    }

    /// The shared thread's ID, saving one a previous start could not store.
    async fn thread_id(&self, created: &mut Option<String>) -> Result<Option<String>, ApiError> {
        if let Some(id) = created.as_deref() {
            self.store
                .insert_improve_thread(id)
                .await
                .map_err(internal)?;
            return Ok(created.take());
        }
        self.store.improve_thread_id().await.map_err(internal)
    }

    async fn start(&self, created: &mut Option<String>, message: &str) -> Result<(), ApiError> {
        let mut command = self.command();
        let branch = format!("improve/shared-{}", uuid::Uuid::new_v4());
        command.args([
            "thread",
            "start",
            "--json",
            "--title",
            TITLE,
            "--worktree",
            "origin/main",
            "--branch",
            &branch,
        ]);
        if let Some((provider, model)) = &self.model {
            command.args(["--provider", provider, "--model", model]);
        }
        command.arg(&self.project).arg("-");
        let first = format!("{PREAMBLE}\n\n{message}");
        let output = Self::cli(command, Some(&first), START_TIMEOUT).await?;
        let Started { thread_id } = parse_json(&output).map_err(bad_gateway)?;
        // Retain the ID if SQLite rejects the write so a retry cannot start a second thread.
        *created = Some(thread_id.clone());
        self.store
            .insert_improve_thread(&thread_id)
            .await
            .map_err(internal)?;
        *created = None;
        Ok(())
    }
}

async fn show(State(improve): State<Improve>) -> Result<Json<ImproveState>, ApiError> {
    improve.state().await.map(Json)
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
    tokio::spawn(async move { improve.submit(message).await })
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
#[serde(tag = "role", rename_all = "lowercase")]
enum T3Message {
    User(T3MessageBody),
    Assistant(T3MessageBody),
    System(T3MessageBody),
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3MessageBody {
    text: String,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct Shown {
    thread: T3Thread,
    messages: Vec<T3Message>,
}

fn parse_json<T: DeserializeOwned>(output: &[u8]) -> serde_json::Result<T> {
    let mut json = output.trim_ascii_start();
    while !json.starts_with(b"{") {
        let Some(newline) = json.iter().position(|&byte| byte == b'\n') else {
            break;
        };
        json = json[newline + 1..].trim_ascii_start();
    }
    serde_json::Deserializer::from_slice(json)
        .into_iter()
        .next()
        .unwrap_or_else(|| serde_json::from_slice(json))
}

fn parse_show(output: &[u8]) -> serde_json::Result<ImproveThread> {
    let Shown { thread, messages } = parse_json(output)?;
    let messages = messages
        .into_iter()
        .filter_map(|message| {
            let (role, body) = match message {
                T3Message::User(body) => (ImproveRole::User, body),
                T3Message::Assistant(body) => (ImproveRole::Assistant, body),
                T3Message::System(body) => (ImproveRole::System, body),
                T3Message::Unknown => return None,
            };
            let T3MessageBody {
                mut text,
                created_at,
            } = body;
            if role == ImproveRole::User
                && let Some(body) = text
                    .strip_prefix(PREAMBLE)
                    .and_then(|rest| rest.strip_prefix("\n\n"))
            {
                text = body.to_owned();
            }
            Some(ImproveMessage {
                role,
                text,
                created_at,
            })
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
    use std::{os::unix::fs::PermissionsExt, path::Path};

    const SHOWN: &[u8] = include_bytes!("fixtures/t3-thread-show.json");

    fn fake_cli(dir: &Path, script: &str) -> PathBuf {
        let bin = dir.join("t3-test");
        std::fs::write(
            &bin,
            format!("#!/bin/sh\nset -eu\ntest \"$1 $2\" = '--log-level error'\nshift 2\n{script}"),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        bin
    }

    async fn test_improve(bin: PathBuf) -> Improve {
        let store = Store::open(bin.with_extension("db").to_str().unwrap())
            .await
            .unwrap();
        Improve {
            store,
            bin,
            project: ".".into(),
            model: None,
            creating: Arc::default(),
            polling: Arc::default(),
        }
    }

    #[test]
    fn parses_captured_t3_thread_show() {
        let thread = parse_show(SHOWN).unwrap();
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

    #[test]
    fn parses_show_and_start_with_cli_logs() {
        let mut output = b"preparing command\n".to_vec();
        output.extend_from_slice(SHOWN);
        output.extend_from_slice(b"\nfinished command\n");
        assert_eq!(parse_show(&output).unwrap(), parse_show(SHOWN).unwrap());
        let started =
            parse_json::<Started>(b"{\"threadId\":\"new-thread\"}\nfinished command\n").unwrap();
        assert_eq!(started.thread_id, "new-thread");
    }

    #[test]
    fn drops_unknown_roles_without_requiring_message_text() {
        let mut shown: serde_json::Value = serde_json::from_slice(SHOWN).unwrap();
        shown["messages"]
            .as_array_mut()
            .unwrap()
            .insert(1, serde_json::json!({"role": "tool", "runId": "example"}));
        let output = serde_json::to_vec(&shown).unwrap();
        assert_eq!(parse_show(&output).unwrap(), parse_show(SHOWN).unwrap());
    }

    const MISSING_ID: &str = "00000000-0000-4000-8000-ffffffffffff";

    #[tokio::test]
    async fn missing_thread_is_replaced_on_the_next_post() {
        for command in ["show", "send"] {
            let dir = tempfile::tempdir().unwrap();
            let bin = fake_cli(
                dir.path(),
                r#"
case "$1 $2" in
    'thread show')
        printf 'Thread %s is no longer available.\n' "$6" >&2
        exit 1
        ;;
    'thread send')
        printf 'Thread %s was not found.\n' "$4"
        exit 1
        ;;
    'thread start')
        test "${9#improve/shared-}" != "$9"
        cat > "$0.first"
        printf '{"threadId":"replacement"}\n'
        ;;
    *) exit 1 ;;
esac
"#,
            );
            let improve = test_improve(bin.clone()).await;
            improve
                .store
                .insert_improve_thread(MISSING_ID)
                .await
                .unwrap();
            // A stale poll clears the thread, and the next message starts a new one.
            // A stale send starts the new thread itself, with the same message.
            let message = if command == "show" {
                let state = improve.state().await.unwrap();
                assert!(state.available);
                assert!(state.thread.is_none());
                assert!(improve.store.improve_thread_id().await.unwrap().is_none());
                "hello replacement"
            } else {
                "first attempt"
            };
            improve.submit(message.into()).await.unwrap();
            assert_eq!(
                improve.store.improve_thread_id().await.unwrap().as_deref(),
                Some("replacement"),
            );
            assert!(
                std::fs::read_to_string(bin.with_extension("first"))
                    .unwrap()
                    .ends_with(&format!("\n\n{message}")),
            );
        }
    }

    #[tokio::test]
    async fn concurrent_polls_share_cli_output_until_post_invalidates_it() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_cli(
            dir.path(),
            r#"
case "$2" in
    show)
        echo show >> "$0.calls"
        sleep 0.1
        cat "$0.json"
        ;;
    send) cat >/dev/null ;;
    *) exit 1 ;;
esac
"#,
        );
        std::fs::write(bin.with_extension("json"), SHOWN).unwrap();
        let improve = test_improve(bin.clone()).await;
        improve
            .store
            .insert_improve_thread("shared-test")
            .await
            .unwrap();

        let (first, second, third) =
            tokio::join!(improve.state(), improve.state(), improve.state());
        let first = first.unwrap();
        assert!(first.thread.is_some());
        assert_eq!(first, second.unwrap());
        assert_eq!(first, third.unwrap());
        let calls = bin.with_extension("calls");
        assert_eq!(std::fs::read_to_string(&calls).unwrap(), "show\n");

        improve.submit("new message".into()).await.unwrap();
        assert_eq!(improve.state().await.unwrap(), first);
        assert_eq!(std::fs::read_to_string(calls).unwrap(), "show\nshow\n");
    }

    #[tokio::test]
    async fn unavailable_cli_is_rechecked_until_it_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_cli(
            dir.path(),
            r#"
test "$1" = '--version'
echo version >> "$0.calls"
test -e "$0.installed" || exit 127
"#,
        );
        let improve = test_improve(bin.clone()).await;
        assert!(!improve.state().await.unwrap().available);
        std::fs::write(bin.with_extension("installed"), "").unwrap();
        tokio::time::sleep(CACHE_TTL).await;
        assert!(improve.state().await.unwrap().available);
        tokio::time::sleep(CACHE_TTL).await;
        assert!(improve.state().await.unwrap().available);
        assert_eq!(
            std::fs::read_to_string(bin.with_extension("calls")).unwrap(),
            "version\nversion\n",
        );
    }

    #[tokio::test]
    async fn concurrent_first_posts_share_one_thread_and_reuse_it_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_cli(
            dir.path(),
            r#"
case "$2" in
    start)
        case "$*" in
            'thread start --json --title Improve hosting-gpu --worktree origin/main --branch improve/shared-'*' . -') ;;
            *) exit 1 ;;
        esac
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
        );
        let improve = test_improve(bin.clone()).await;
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

        let restarted = test_improve(bin.clone()).await;
        let after_restart = "[from alice@github] Show the previous result.";
        restarted.send(after_restart.into()).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(bin.with_extension("next")).unwrap(),
            after_restart,
        );
    }
}
