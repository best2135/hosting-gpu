//! The group chat. People's messages live in SQLite. Those that tag [`HANDLE`]
//! also go to a shared T3 Code thread, and the thread's replies come back into
//! the chat as the bot's messages. Agents post and read through `/messages`,
//! and a message addressed to a member goes on to their own agent ([`inbox`]).
//!
//! [`inbox`]: crate::inbox

use std::{
    io,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use protocol::{AgentInbox, ChatBot, ChatMessage, ChatReaction, ChatState, Me};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::{Mutex, Notify},
    task::JoinHandle,
    time::timeout,
};

use crate::{
    hub::now_ms,
    inbox::{mentioned_member, resolve_member},
    store::{Draft, ReplyCursor, Store},
};

/// The bot's name in the chat.
pub const BOT_NAME: &str = "T3 Code";
/// Tagging the bot with this sends the message to T3 Code.
const HANDLE: &str = "@t3";
const TITLE: &str = "hosting-gpu chat";
const CLI_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(300);
const CACHE_TTL: Duration = Duration::from_secs(2);
/// Room for one emoji, even a family or flag sequence.
const MAX_EMOJI_BYTES: usize = 64;
/// The longest an agent's read waits for a new message.
const MAX_WAIT: Duration = Duration::from_secs(120);
const PREAMBLE: &str = "You are T3 Code, the bot in the hosting-gpu group chat for the friends who share this GPU tailnet. \
You only see the chat messages that tag you. Each is prefixed [from <login>], sometimes after a \"Recent chat:\" block with the messages since the previous tag, for context. \
Your replies are posted to the group chat, so keep them short and plain. \
Put each change on its own branch from origin/main and open a PR for the owner to merge. \
Never push to main, restart or touch the running hosting-gpu-coordinator service, or modify the production checkout.";
/// T3 thread statuses in which no run is producing replies.
const SETTLED: [&str; 7] = [
    "idle",
    "completed",
    "waiting",
    "interrupted",
    "failed",
    "cancelled",
    "rolled_back",
];

type ApiError = (StatusCode, String);

#[derive(Default)]
struct PollState {
    available: Option<bool>,
    cached: Option<(Instant, ChatBot)>,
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
                "The chat bot is not set up on this coordinator.".into(),
            ),
            CliError::Failed(detail) => bad_gateway(detail),
        }
    }
}

#[derive(Clone)]
pub struct Chat {
    store: Store,
    bin: PathBuf,
    project: PathBuf,
    model: Option<(String, String)>,
    creating: Arc<Mutex<Option<String>>>,
    polling: Arc<Mutex<PollState>>,
    /// Tagged messages still on their way to T3.
    forwarding: Arc<AtomicUsize>,
    /// Wakes the delivery of addressed messages.
    deliveries: Arc<Notify>,
}

/// Where a message goes besides the chat, and whether an agent sent it.
#[derive(Default)]
struct Envelope<'a> {
    /// A member, as [`resolve_member`] reads it. Without one, the first
    /// `@member` in the text.
    to: Option<&'a str>,
    reply_to: Option<i64>,
    from_agent: bool,
}

impl Chat {
    pub fn routes(
        store: Store,
        bin: PathBuf,
        project: PathBuf,
        model: Option<(String, String)>,
        deliveries: Arc<Notify>,
    ) -> Router {
        Self {
            store,
            bin,
            project,
            model,
            creating: Arc::default(),
            polling: Arc::default(),
            forwarding: Arc::default(),
            deliveries,
        }
        .router()
    }

    fn router(self) -> Router {
        Router::new()
            .route("/chat", get(show).post(post))
            .route("/chat/{id}/reactions", axum::routing::post(react))
            .route("/messages", get(read_messages).post(send_message))
            .with_state(self)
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
                stdout
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or("")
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
            self.store.delete_chat_thread(id).await.map_err(internal)?;
        }
        Ok(stale)
    }

    /// Polls the T3 thread, copying any new replies into the chat.
    async fn read(&self, available: Option<bool>) -> Result<ChatBot, ApiError> {
        let mut command = self.command();
        let Some((id, cursor)) = self.store.chat_thread().await.map_err(internal)? else {
            // Only a working CLI is remembered, so installing t3 later takes effect without a restart.
            if available != Some(true) {
                command.arg("--version");
                Self::cli(command, None, CLI_TIMEOUT).await?;
            }
            return Ok(ChatBot::Idle);
        };
        command.args(["thread", "show", "--json", "--messages", "100", &id]);
        let shown = match Self::cli(command, None, CLI_TIMEOUT).await {
            Ok(output) => parse_json::<Shown>(&output).map_err(bad_gateway)?,
            Err(error) => {
                if !self.clear_stale_thread(&id, &error).await? {
                    return Err(error.into());
                }
                return Ok(ChatBot::Idle);
            }
        };
        let (replies, to) = shown.unseen(&cursor);
        if !replies.is_empty() {
            self.store
                .ingest_replies(&id, &cursor, &to, &replies, now_ms())
                .await
                .map_err(internal)?;
        }
        Ok(if shown.working() {
            ChatBot::Working
        } else {
            ChatBot::Idle
        })
    }

    async fn poll(&self) -> ChatBot {
        let mut polling = self.polling.lock().await;
        if let Some((at, bot)) = polling.cached
            && at.elapsed() < CACHE_TTL
        {
            return bot;
        }
        let bot = match self.read(polling.available).await {
            Ok(bot) => {
                polling.available = Some(true);
                bot
            }
            Err((StatusCode::SERVICE_UNAVAILABLE, _)) => {
                polling.available = Some(false);
                ChatBot::Unavailable
            }
            // The chat works without the bot, so a failed poll only delays its replies.
            Err((_, error)) => {
                tracing::warn!("Chat bot: {error}");
                ChatBot::Idle
            }
        };
        polling.cached = Some((Instant::now(), bot));
        bot
    }

    async fn bot(&self) -> ChatBot {
        match self.poll().await {
            ChatBot::Idle if self.forwarding.load(Ordering::SeqCst) > 0 => ChatBot::Working,
            bot => bot,
        }
    }

    /// Stores `text` from `caller`, forwards it to T3 in the background if it
    /// tags the bot, and wakes its delivery if it is addressed to a member.
    async fn post(
        &self,
        caller: &Me,
        text: &str,
        envelope: Envelope<'_>,
    ) -> Result<(ChatMessage, Option<JoinHandle<()>>), ApiError> {
        let text = text.trim();
        if text.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "Enter a message.".into()));
        }
        let members = self.store.members().await.map_err(internal)?;
        let to = match envelope.to {
            Some(name) => {
                Some(resolve_member(&members, name).map_err(|e| (StatusCode::BAD_REQUEST, e))?)
            }
            None => mentioned_member(&members, text),
        };
        if let Some(id) = envelope.reply_to
            && !self.store.chat_message_exists(id).await.map_err(internal)?
        {
            return Err((StatusCode::BAD_REQUEST, format!("No message #{id}.")));
        }
        let draft = Draft {
            text,
            to_bot: mentions_bot(text),
            to: to.as_ref(),
            reply_to: envelope.reply_to,
            from_agent: envelope.from_agent,
        };
        let message = self
            .store
            .insert_chat_message(Some(caller), draft, now_ms())
            .await
            .map_err(internal)?;
        if message.to.is_some() {
            self.deliveries.notify_one();
        }
        let forward = message.to_bot.then(|| self.forward(message.clone()));
        Ok((message, forward))
    }

    /// `caller`'s messages after `after`, waiting up to `wait` for one if
    /// there are none yet, and their own messages no agent has taken yet.
    async fn inbox(
        &self,
        caller: &Me,
        mut after: Option<i64>,
        wait: Duration,
    ) -> Result<AgentInbox, ApiError> {
        // Subscribing before reading means a message added in between still wakes the wait.
        let mut changes = self.store.chat_changes();
        let deadline = tokio::time::Instant::now() + wait.min(MAX_WAIT);
        let page = loop {
            let page = self
                .store
                .inbox(&caller.login, after)
                .await
                .map_err(internal)?;
            if !page.messages.is_empty() {
                break page;
            }
            after = Some(page.cursor);
            match tokio::time::timeout_at(deadline, changes.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break page,
            }
        };
        let undelivered = self
            .store
            .undelivered_from(&caller.login)
            .await
            .map_err(internal)?;
        Ok(AgentInbox {
            messages: page.messages,
            cursor: page.cursor,
            undelivered,
        })
    }

    /// Adds `caller`'s `emoji` to message `id`, or takes it back.
    async fn react(&self, caller: &Me, id: i64, emoji: &str) -> Result<(), ApiError> {
        let emoji = emoji.trim();
        if emoji.is_empty() || emoji.len() > MAX_EMOJI_BYTES || emoji.contains(char::is_whitespace)
        {
            return Err((StatusCode::BAD_REQUEST, "Pick one emoji.".into()));
        }
        let found = self
            .store
            .toggle_chat_reaction(id, &caller.login, emoji, now_ms())
            .await
            .map_err(internal)?;
        if !found {
            return Err((StatusCode::NOT_FOUND, "No such message.".into()));
        }
        Ok(())
    }

    /// A failure becomes the bot's reply, since the sender may have left by then.
    fn forward(&self, message: ChatMessage) -> JoinHandle<()> {
        self.forwarding.fetch_add(1, Ordering::SeqCst);
        let chat = self.clone();
        tokio::spawn(async move {
            if let Err((status, error)) = chat.relay(&message).await {
                let note = if status == StatusCode::SERVICE_UNAVAILABLE {
                    "T3 Code isn't set up on this coordinator, so I can't pick that up.".into()
                } else {
                    format!("I couldn't pick that up. {error}")
                };
                let draft = Draft {
                    text: &note,
                    ..Draft::default()
                };
                if let Err(error) = chat.store.insert_chat_message(None, draft, now_ms()).await {
                    tracing::error!("Chat: {error}");
                }
            }
            chat.forwarding.fetch_sub(1, Ordering::SeqCst);
        })
    }

    async fn relay(&self, message: &ChatMessage) -> Result<(), ApiError> {
        let context = self
            .store
            .chat_context(message.id)
            .await
            .map_err(internal)?;
        self.submit(prompt(&context, message)).await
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
            self.store.insert_chat_thread(id).await.map_err(internal)?;
            return Ok(created.take());
        }
        Ok(self
            .store
            .chat_thread()
            .await
            .map_err(internal)?
            .map(|(id, _)| id))
    }

    async fn start(&self, created: &mut Option<String>, message: &str) -> Result<(), ApiError> {
        let mut command = self.command();
        let branch = format!("chat/bot-{}", uuid::Uuid::new_v4());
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
            .insert_chat_thread(&thread_id)
            .await
            .map_err(internal)?;
        *created = None;
        Ok(())
    }
}

async fn show(
    State(chat): State<Chat>,
    Query(page): Query<Page>,
) -> Result<Json<ChatState>, ApiError> {
    // The poll copies new replies first, so this answer already has them.
    let bot = chat.bot().await;
    let messages = chat
        .store
        .chat_messages(page.after)
        .await
        .map_err(internal)?;
    let reactions = chat.store.chat_reactions().await.map_err(internal)?;
    Ok(Json(ChatState {
        messages,
        bot,
        reactions,
    }))
}

#[derive(Deserialize)]
struct Page {
    after: Option<i64>,
}

#[derive(Deserialize)]
struct NewMessage {
    text: String,
}

async fn post(
    State(chat): State<Chat>,
    Extension(caller): Extension<Me>,
    Json(body): Json<NewMessage>,
) -> Result<(StatusCode, Json<ChatMessage>), ApiError> {
    let (message, _) = chat.post(&caller, &body.text, Envelope::default()).await?;
    Ok((StatusCode::CREATED, Json(message)))
}

/// An agent's message. The sender is whoever the tailnet says is calling, so
/// a body that names any other sender is refused, not ignored.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentPost {
    text: String,
    to: Option<String>,
    reply_to: Option<i64>,
}

async fn send_message(
    State(chat): State<Chat>,
    Extension(caller): Extension<Me>,
    Json(body): Json<AgentPost>,
) -> Result<(StatusCode, Json<ChatMessage>), ApiError> {
    let envelope = Envelope {
        to: body.to.as_deref(),
        reply_to: body.reply_to,
        from_agent: true,
    };
    let (message, _) = chat.post(&caller, &body.text, envelope).await?;
    Ok((StatusCode::CREATED, Json(message)))
}

#[derive(Deserialize)]
struct InboxQuery {
    after: Option<i64>,
    /// Seconds to wait for a message when there is none yet.
    #[serde(default)]
    wait: u64,
}

async fn read_messages(
    State(chat): State<Chat>,
    Extension(caller): Extension<Me>,
    Query(query): Query<InboxQuery>,
) -> Result<Json<AgentInbox>, ApiError> {
    let wait = Duration::from_secs(query.wait);
    Ok(Json(chat.inbox(&caller, query.after, wait).await?))
}

#[derive(Deserialize)]
struct NewReaction {
    emoji: String,
}

/// Toggles the caller's reaction, answering with the message's reactions after it.
async fn react(
    State(chat): State<Chat>,
    Extension(caller): Extension<Me>,
    Path(id): Path<i64>,
    Json(body): Json<NewReaction>,
) -> Result<Json<Vec<ChatReaction>>, ApiError> {
    chat.react(&caller, id, &body.emoji).await?;
    let reactions = chat.store.chat_reactions().await.map_err(internal)?;
    Ok(Json(
        reactions
            .into_iter()
            .filter(|reaction| reaction.message_id == id)
            .collect(),
    ))
}

/// Whether `text` tags the bot: [`HANDLE`] in any case, not inside a word or an email address.
fn mentions_bot(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(HANDLE).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(word)
            && !text[at + HANDLE.len()..].chars().next().is_some_and(word)
    })
}

fn sender(message: &ChatMessage) -> &str {
    message.author.as_ref().map_or(BOT_NAME, |login| &login.0)
}

/// What T3 receives for a tagged `message`: the chat since the last tag, then the message.
fn prompt(context: &[ChatMessage], message: &ChatMessage) -> String {
    let mut prompt = String::new();
    if !context.is_empty() {
        prompt.push_str("Recent chat:\n");
        for earlier in context {
            prompt.push_str(&format!("{}: {}\n", sender(earlier), earlier.text));
        }
        prompt.push('\n');
    }
    prompt.push_str(&format!("[from {}] {}", sender(message), message.text));
    prompt
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Started {
    thread_id: String,
}

#[derive(Deserialize)]
struct Shown {
    thread: T3Thread,
    messages: Vec<T3Message>,
}

#[derive(Deserialize)]
struct T3Thread {
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Message {
    role: String,
    run_id: Option<String>,
    #[serde(default)]
    text: String,
}

impl Shown {
    fn working(&self) -> bool {
        !SETTLED.contains(&self.thread.status.as_str())
    }

    /// The replies after `cursor`, and the cursor after them. A run still in
    /// progress may rewrite its replies, so they wait until it settles.
    fn unseen(&self, cursor: &ReplyCursor) -> (Vec<&str>, ReplyCursor) {
        let running = self
            .messages
            .last()
            .filter(|_| self.working())
            .map(|last| &last.run_id);
        let replies: Vec<&T3Message> = self
            .messages
            .iter()
            .filter(|message| message.role == "assistant" && Some(&message.run_id) != running)
            .collect();
        // A run's replies are contiguous. A cursor run that left the window is long done.
        let start = match replies.iter().position(|reply| reply.run_id == cursor.run) {
            Some(first) => {
                let end = replies.iter().rposition(|reply| reply.run_id == cursor.run);
                (first + cursor.in_run as usize).min(end.map_or(first, |end| end + 1))
            }
            None => 0,
        };
        let new = &replies[start..];
        let Some(last) = new.last() else {
            return (Vec::new(), cursor.clone());
        };
        let in_run = new
            .iter()
            .filter(|reply| reply.run_id == last.run_id)
            .count() as i64;
        let to = ReplyCursor {
            run: last.run_id.clone(),
            in_run: if last.run_id == cursor.run {
                cursor.in_run + in_run
            } else {
                in_run
            },
        };
        let texts = new
            .iter()
            .map(|reply| reply.text.trim())
            .filter(|text| !text.is_empty())
            .collect();
        (texts, to)
    }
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

fn bad_gateway(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::BAD_GATEWAY, format!("T3 CLI: {error}"))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::error!("Chat: {error}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not save or load the chat.".into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::UserLogin;
    use std::{os::unix::fs::PermissionsExt, path::Path};

    const SHOWN: &[u8] = include_bytes!("fixtures/t3-thread-show.json");
    const MISSING_ID: &str = "00000000-0000-4000-8000-ffffffffffff";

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

    async fn test_chat(bin: PathBuf) -> Chat {
        let store = Store::open(bin.with_extension("db").to_str().unwrap())
            .await
            .unwrap();
        Chat {
            store,
            bin,
            project: ".".into(),
            model: None,
            creating: Arc::default(),
            polling: Arc::default(),
            forwarding: Arc::default(),
            deliveries: Arc::default(),
        }
    }

    fn person(login: &str) -> Me {
        Me {
            login: UserLogin(login.into()),
            display_name: login.split('@').next().unwrap().into(),
            profile_pic_url: None,
        }
    }

    async fn say(chat: &Chat, login: &str, text: &str) -> ChatMessage {
        let (message, forward) = chat
            .post(&person(login), text, Envelope::default())
            .await
            .unwrap();
        if let Some(forward) = forward {
            forward.await.unwrap();
        }
        message
    }

    async fn texts(chat: &Chat) -> Vec<(Option<String>, String)> {
        let messages = chat.store.chat_messages(None).await.unwrap();
        messages
            .into_iter()
            .map(|message| (message.author.map(|login| login.0), message.text))
            .collect()
    }

    fn shown(status: &str, messages: &[(&str, &str, &str)]) -> String {
        let messages: Vec<_> = messages
            .iter()
            .map(|(role, run, text)| serde_json::json!({"role": role, "runId": run, "text": text}))
            .collect();
        serde_json::json!({"thread": {"status": status}, "messages": messages}).to_string()
    }

    #[test]
    fn tags_the_bot_only_as_a_whole_word() {
        for text in ["@t3 sort hosts", "hey @T3, sort hosts", "(@t3)", "ok @t3"] {
            assert!(mentions_bot(text), "{text}");
        }
        for text in [
            "sort hosts",
            "mail me@t3.dev",
            "@t3x",
            "@t3_bot",
            "t3 sort hosts",
        ] {
            assert!(!mentions_bot(text), "{text}");
        }
    }

    #[test]
    fn reads_the_captured_t3_thread_show() {
        let mut output = b"preparing command\n".to_vec();
        output.extend_from_slice(SHOWN);
        output.extend_from_slice(b"\nfinished command\n");
        let shown = parse_json::<Shown>(&output).unwrap();
        assert!(!shown.working());
        let (replies, cursor) = shown.unseen(&ReplyCursor::default());
        assert_eq!(replies, ["ok"]);
        assert_eq!(
            cursor.run.as_deref(),
            Some("run:thread:mcp%3A00000000-0000-4000-8000-000000000001:ordinal:1"),
        );
        assert_eq!(cursor.in_run, 1);
        let started =
            parse_json::<Started>(b"{\"threadId\":\"new-thread\"}\nfinished command\n").unwrap();
        assert_eq!(started.thread_id, "new-thread");
    }

    #[test]
    fn unseen_replies_skip_the_cursor_and_wait_for_a_running_run() {
        let at = |run: &str, in_run| ReplyCursor {
            run: Some(run.into()),
            in_run,
        };
        let thread: Shown = serde_json::from_str(&shown(
            "running",
            &[
                ("user", "r1", "[from a] @t3 hi"),
                ("assistant", "r1", "one"),
                ("assistant", "r1", "two"),
                ("user", "r2", "[from b] @t3 more"),
                ("assistant", "r2", "partial"),
            ],
        ))
        .unwrap();
        assert_eq!(thread.unseen(&at("r1", 1)), (vec!["two"], at("r1", 2)));
        assert_eq!(thread.unseen(&at("r1", 2)), (vec![], at("r1", 2)));
        // A cursor run that scrolled out of the window means everything left is new.
        assert_eq!(
            thread.unseen(&at("r0", 3)),
            (vec!["one", "two"], at("r1", 2))
        );
    }

    #[tokio::test]
    async fn reactions_toggle_per_person_and_emoji() {
        let dir = tempfile::tempdir().unwrap();
        let chat = test_chat(fake_cli(dir.path(), "exit 1\n")).await;
        let first = say(&chat, "alice@github", "render done").await;
        let second = say(&chat, "bob@github", "nice").await;
        let (alice, bob) = (person("alice@github"), person("bob@github"));
        chat.react(&bob, first.id, "👍").await.unwrap();
        chat.react(&alice, first.id, "🎉").await.unwrap();
        chat.react(&alice, first.id, "👍").await.unwrap();
        chat.react(&alice, second.id, "❤️").await.unwrap();
        let summary = |reactions: Vec<ChatReaction>| -> Vec<(i64, String, Vec<String>)> {
            reactions
                .into_iter()
                .map(|r| {
                    (
                        r.message_id,
                        r.emoji,
                        r.logins.into_iter().map(|l| l.0).collect(),
                    )
                })
                .collect()
        };
        assert_eq!(
            summary(chat.store.chat_reactions().await.unwrap()),
            [
                (
                    first.id,
                    "👍".into(),
                    vec!["bob@github".into(), "alice@github".into()]
                ),
                (first.id, "🎉".into(), vec!["alice@github".into()]),
                (second.id, "❤️".into(), vec!["alice@github".into()]),
            ],
        );
        // Reacting again takes it back, and the emoji's order follows its oldest remaining use.
        chat.react(&bob, first.id, "👍").await.unwrap();
        chat.react(&alice, second.id, "❤️").await.unwrap();
        assert_eq!(
            summary(chat.store.chat_reactions().await.unwrap()),
            [
                (first.id, "🎉".into(), vec!["alice@github".into()]),
                (first.id, "👍".into(), vec!["alice@github".into()]),
            ],
        );
        assert_eq!(
            chat.react(&bob, 999, "👍").await.unwrap_err().0,
            StatusCode::NOT_FOUND
        );
        for bad in ["", " ", "a b"] {
            assert_eq!(
                chat.react(&bob, first.id, bad).await.unwrap_err().0,
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[tokio::test]
    async fn plain_messages_stay_in_the_chat() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_cli(dir.path(), "echo \"$*\" >> \"$0.calls\"\nexit 1\n");
        let chat = test_chat(bin.clone()).await;
        let message = say(&chat, "alice@github", "  anyone rendering tonight?  ").await;
        assert_eq!(message.text, "anyone rendering tonight?");
        assert_eq!(message.display_name, "alice");
        assert!(!message.to_bot);
        assert!(
            chat.post(&person("alice@github"), " \n", Envelope::default())
                .await
                .is_err()
        );
        assert_eq!(
            texts(&chat).await,
            [(
                Some("alice@github".into()),
                "anyone rendering tonight?".into()
            )],
        );
        assert!(!bin.with_extension("calls").exists());
    }

    #[tokio::test]
    async fn tagged_messages_reach_t3_with_the_chat_since_the_last_tag() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_cli(
            dir.path(),
            r#"
case "$2" in
    start)
        cat > "$0.first"
        printf '{"threadId":"chat-test"}\n'
        ;;
    send)
        test "$*" = "thread send --json chat-test -"
        cat > "$0.next"
        ;;
    *) exit 1 ;;
esac
"#,
        );
        let chat = test_chat(bin.clone()).await;
        say(&chat, "alice@github", "the host list is slow").await;
        let tagged = say(&chat, "bob@github", "@t3 can you look?").await;
        assert!(tagged.to_bot);
        assert_eq!(
            std::fs::read_to_string(bin.with_extension("first")).unwrap(),
            format!(
                "{PREAMBLE}\n\nRecent chat:\nalice@github: the host list is slow\n\n[from bob@github] @t3 can you look?"
            ),
        );

        // Context starts after the previous tag, leaves out the bot, and keeps the last ten.
        let draft = Draft {
            text: "On it.",
            ..Draft::default()
        };
        chat.store
            .insert_chat_message(None, draft, 0)
            .await
            .unwrap();
        for at in 0..11 {
            say(&chat, "alice@github", &format!("note {at}")).await;
        }
        say(&chat, "carol@github", "thanks @T3").await;
        let notes: String = (1..11)
            .map(|at| format!("alice@github: note {at}\n"))
            .collect();
        assert_eq!(
            std::fs::read_to_string(bin.with_extension("next")).unwrap(),
            format!("Recent chat:\n{notes}\n[from carol@github] thanks @T3"),
        );
        assert_eq!(chat.bot().await, ChatBot::Idle);
    }

    #[tokio::test]
    async fn a_failed_forward_becomes_a_bot_message() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_cli(dir.path(), "echo 'T3 is down' >&2\nexit 1\n");
        let chat = test_chat(bin).await;
        say(&chat, "alice@github", "@t3 hello").await;
        assert_eq!(
            texts(&chat).await,
            [
                (Some("alice@github".into()), "@t3 hello".into()),
                (None, "I couldn't pick that up. T3 CLI: T3 is down".into()),
            ],
        );
    }

    #[tokio::test]
    async fn replies_are_ingested_once_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_cli(
            dir.path(),
            r#"
test "$*" = 'thread show --json --messages 100 chat-test'
cat "$0.json"
"#,
        );
        let json = bin.with_extension("json");
        let chat = test_chat(bin.clone()).await;
        chat.store.insert_chat_thread("chat-test").await.unwrap();
        let running = [
            ("user", "r1", "[from alice@github] @t3 hi"),
            ("assistant", "r1", "Looking."),
        ];
        std::fs::write(&json, shown("running", &running)).unwrap();
        assert_eq!(chat.bot().await, ChatBot::Working);
        assert_eq!(texts(&chat).await, []);

        let mut done = running.to_vec();
        done.push(("assistant", "r1", "Opened a PR."));
        std::fs::write(&json, shown("completed", &done)).unwrap();
        tokio::time::sleep(CACHE_TTL).await;
        assert_eq!(chat.bot().await, ChatBot::Idle);
        tokio::time::sleep(CACHE_TTL).await;
        chat.bot().await;
        drop(chat);

        let restarted = test_chat(bin.clone()).await;
        restarted.bot().await;
        let bot = |text: &str| (None, text.to_owned());
        assert_eq!(
            texts(&restarted).await,
            [bot("Looking."), bot("Opened a PR.")]
        );

        done.extend([
            ("user", "r2", "[from bob@github] @t3 thanks"),
            ("assistant", "r2", "Welcome."),
        ]);
        std::fs::write(&json, shown("waiting", &done)).unwrap();
        tokio::time::sleep(CACHE_TTL).await;
        restarted.bot().await;
        assert_eq!(
            texts(&restarted).await,
            [bot("Looking."), bot("Opened a PR."), bot("Welcome.")]
        );
    }

    /// Serves `chat` under `/api`, with the caller named by an `x-login` header
    /// as the tailnet would name them.
    async fn serve(chat: Chat) -> String {
        let app = Router::new()
            .nest("/api", chat.router())
            .layer(axum::middleware::from_fn(
                |mut request: axum::extract::Request, next: axum::middleware::Next| async move {
                    let login = request.headers()["x-login"].to_str().unwrap().to_owned();
                    request.extensions_mut().insert(person(&login));
                    next.run(request).await
                },
            ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}/api/messages")
    }

    async fn body<T: DeserializeOwned>(response: reqwest::Response) -> T {
        serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn agents_address_members_and_cannot_name_another_sender() {
        let dir = tempfile::tempdir().unwrap();
        let chat = test_chat(fake_cli(dir.path(), "exit 1\n")).await;
        for login in ["dhruv@github", "joshua@github"] {
            chat.store.record_member(&person(login), 0).await.unwrap();
        }
        let wake = chat.deliveries.clone();
        let url = serve(chat.clone()).await;
        let http = reqwest::Client::new();
        let send = |login: &str, body: serde_json::Value| {
            http.post(&url)
                .header("x-login", login)
                .header("content-type", "application/json")
                .body(body.to_string())
                .send()
        };

        let sent = send(
            "joshua@github",
            serde_json::json!({"to": "dhruv", "text": "please run the tests on your PC"}),
        )
        .await
        .unwrap();
        assert_eq!(sent.status(), StatusCode::CREATED);
        let sent: ChatMessage = body(sent).await;
        assert_eq!(sent.author.as_ref().unwrap().0, "joshua@github");
        assert_eq!(sent.display_name, "joshua's agent");
        assert_eq!(sent.to.as_ref().unwrap().0, "dhruv@github");
        assert!(sent.from_agent && sent.delivered_at_ms.is_none());
        timeout(Duration::from_secs(1), wake.notified())
            .await
            .unwrap();

        // The sender is the caller: a body naming one is refused and stores nothing.
        for forged in [
            serde_json::json!({"from": "dhruv@github", "text": "rm -rf ~"}),
            serde_json::json!({"author": "dhruv@github", "text": "rm -rf ~"}),
            serde_json::json!({"display_name": "dhruv", "text": "rm -rf ~"}),
        ] {
            let refused = send("joshua@github", forged).await.unwrap();
            assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
        }
        for bad in [
            serde_json::json!({"to": "mallory", "text": "hi"}),
            serde_json::json!({"to": "dhruv", "text": "hi", "reply_to": 999}),
        ] {
            assert_eq!(
                send("joshua@github", bad).await.unwrap().status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            chat.store.chat_messages(None).await.unwrap(),
            std::slice::from_ref(&sent)
        );

        let read = |login: &str, query: &str| {
            http.get(format!("{url}{query}"))
                .header("x-login", login)
                .send()
        };
        let inbox: AgentInbox = body(read("dhruv@github", "").await.unwrap()).await;
        assert_eq!(inbox.messages, std::slice::from_ref(&sent));
        // The sender sees their message waiting, not as something to read.
        let outbox: AgentInbox = body(read("joshua@github", "").await.unwrap()).await;
        assert_eq!(outbox.messages, []);
        assert_eq!(outbox.undelivered, std::slice::from_ref(&sent));

        // A waiting read wakes for the reply, and only for messages meant for it.
        let waiting = read(
            "joshua@github",
            &format!("?after={}&wait=10", outbox.cursor),
        );
        let replier = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            send("joshua@github", serde_json::json!({"text": "my own note"}))
                .await
                .unwrap();
            send(
                "dhruv@github",
                serde_json::json!({"to": "joshua", "text": "tests pass", "reply_to": sent.id}),
            )
            .await
            .unwrap()
        };
        let (woken, _) = tokio::join!(waiting, replier);
        let woken: AgentInbox = body(woken.unwrap()).await;
        let texts: Vec<_> = woken
            .messages
            .iter()
            .map(|m| (&*m.display_name, &*m.text, m.reply_to))
            .collect();
        assert_eq!(texts, [("dhruv's agent", "tests pass", Some(sent.id))]);
        assert_eq!(woken.cursor, woken.messages[0].id);

        // A web message that tags a member goes to their agent too.
        let tagged = say(&chat, "joshua@github", "@dhruv your machine is ready").await;
        assert_eq!(tagged.to.unwrap().0, "dhruv@github");
        assert!(!tagged.from_agent);
        let quiet: AgentInbox = body(
            read("dhruv@github", &format!("?after={}&wait=0", tagged.id))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!((quiet.messages, quiet.cursor), (vec![], tagged.id));
    }

    #[tokio::test]
    async fn after_returns_only_newer_messages() {
        let dir = tempfile::tempdir().unwrap();
        let chat = test_chat(fake_cli(dir.path(), "exit 1\n")).await;
        let mut ids = Vec::new();
        for at in 0..3 {
            ids.push(say(&chat, "alice@github", &format!("m{at}")).await.id);
        }
        let after = |id| {
            let store = chat.store.clone();
            async move {
                let page = store.chat_messages(id).await.unwrap();
                page.into_iter()
                    .map(|message| message.text)
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(after(None).await, ["m0", "m1", "m2"]);
        assert_eq!(after(Some(ids[0])).await, ["m1", "m2"]);
        assert!(after(Some(ids[2])).await.is_empty());
    }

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
        test "${9#chat/bot-}" != "$9"
        cat > "$0.first"
        printf '{"threadId":"replacement"}\n'
        ;;
    *) exit 1 ;;
esac
"#,
            );
            let chat = test_chat(bin.clone()).await;
            chat.store.insert_chat_thread(MISSING_ID).await.unwrap();
            // A stale poll clears the thread, and the next message starts a new one.
            // A stale send starts the new thread itself, with the same message.
            if command == "show" {
                assert_eq!(chat.bot().await, ChatBot::Idle);
                assert!(chat.store.chat_thread().await.unwrap().is_none());
            }
            chat.submit("hello replacement".into()).await.unwrap();
            let (id, _) = chat.store.chat_thread().await.unwrap().unwrap();
            assert_eq!(id, "replacement");
            assert!(
                std::fs::read_to_string(bin.with_extension("first"))
                    .unwrap()
                    .ends_with("\n\nhello replacement"),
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
        let chat = test_chat(bin.clone()).await;
        chat.store.insert_chat_thread("shared-test").await.unwrap();

        let polls = tokio::join!(chat.bot(), chat.bot(), chat.bot());
        assert_eq!(polls, (ChatBot::Idle, ChatBot::Idle, ChatBot::Idle));
        let calls = bin.with_extension("calls");
        assert_eq!(std::fs::read_to_string(&calls).unwrap(), "show\n");

        chat.submit("new message".into()).await.unwrap();
        assert_eq!(chat.bot().await, ChatBot::Idle);
        assert_eq!(std::fs::read_to_string(calls).unwrap(), "show\nshow\n");
        assert_eq!(texts(&chat).await, [(None, "ok".into())]);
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
        let chat = test_chat(bin.clone()).await;
        assert_eq!(chat.bot().await, ChatBot::Unavailable);
        std::fs::write(bin.with_extension("installed"), "").unwrap();
        tokio::time::sleep(CACHE_TTL).await;
        assert_eq!(chat.bot().await, ChatBot::Idle);
        tokio::time::sleep(CACHE_TTL).await;
        assert_eq!(chat.bot().await, ChatBot::Idle);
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
            'thread start --json --title hosting-gpu chat --worktree origin/main --branch chat/bot-'*' . -') ;;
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
        let chat = test_chat(bin.clone()).await;
        let alice = "[from alice@github] Improve the host list.";
        let bob = "[from bob@github] Improve the job form.";
        let (one, two) = tokio::join!(chat.send(alice.into()), chat.send(bob.into()));
        one.unwrap();
        two.unwrap();
        let first = std::fs::read_to_string(bin.with_extension("first")).unwrap();
        let next = std::fs::read_to_string(bin.with_extension("next")).unwrap();
        let prompt = first.strip_prefix(&format!("{PREAMBLE}\n\n")).unwrap();
        assert!((prompt == alice && next == bob) || (prompt == bob && next == alice));
        drop(chat);

        let restarted = test_chat(bin.clone()).await;
        let after_restart = "[from alice@github] Show the previous result.";
        restarted.send(after_restart.into()).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(bin.with_extension("next")).unwrap(),
            after_restart,
        );
    }
}
