//! SQLite persistence. A host's spec is stored as JSON of its wire type, and
//! telemetry as mergeable per-minute folds.

use std::{collections::BTreeMap, str::FromStr};

use anyhow::Context;
use protocol::{
    Artifact, BlobHash, ChatMessage, ChatReaction, Host, HostId, HostSpec, HostStatus, Job,
    JobDetail, JobId, Me, Member, SandboxId, ServiceId, Task, TaskId, TelemetryRollup, UnixMs,
    UserLogin,
};
use sqlx::{
    QueryBuilder, Row, Sqlite, SqliteConnection, SqlitePool, Transaction,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{
    chat::BOT_NAME,
    jobs::{JobChange, RenderJob},
    registry::Write,
    rollup::{GpuFold, MinuteFold},
    sandboxes::SandboxRecord,
    services::ServiceRecord,
};

/// The most chat messages one read returns.
const CHAT_PAGE: i64 = 200;
/// The most earlier messages forwarded with one that tags the bot.
const CHAT_CONTEXT: i64 = 10;
/// The most messages an agent's first read returns, and the most undelivered
/// messages one delivery pass hands out.
const INBOX_PAGE: i64 = 50;

/// What a new chat message says and where it goes. Who sent it is separate,
/// so nothing in here can claim another sender.
#[derive(Debug, Default, Clone, Copy)]
pub struct Draft<'a> {
    pub text: &'a str,
    pub to_bot: bool,
    pub to: Option<&'a UserLogin>,
    pub reply_to: Option<i64>,
    pub from_agent: bool,
}

/// One read of an agent's messages: the new ones, and the cursor to pass next.
#[derive(Debug, PartialEq)]
pub struct InboxPage {
    pub messages: Vec<ChatMessage>,
    pub cursor: i64,
}

/// How far the chat has copied the bot's replies from its T3 thread: the run of
/// the last copied reply, and how many of that run's replies were copied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyCursor {
    pub run: Option<String>,
    pub in_run: i64,
}

fn chat_message(row: &sqlx::sqlite::SqliteRow) -> ChatMessage {
    ChatMessage {
        id: row.get("id"),
        author: row.get::<Option<String>, _>("author").map(UserLogin),
        display_name: row.get("display_name"),
        text: row.get("text"),
        created_at_ms: row.get("created_at_ms"),
        to_bot: row.get("to_bot"),
        to: row.get::<Option<String>, _>("recipient").map(UserLogin),
        reply_to: row.get("reply_to"),
        from_agent: row.get("from_agent"),
        delivered_at_ms: row.get("delivered_at_ms"),
    }
}

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
    /// The newest chat message id, so readers can wait for the next one.
    newest_chat: std::sync::Arc<watch::Sender<i64>>,
}

impl Store {
    pub async fn open(path: &str) -> anyhow::Result<Self> {
        let options = SqliteConnectOptions::from_str(path)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePool::connect_with(options)
            .await
            .with_context(|| format!("opening {path}"))?;
        sqlx::migrate!().run(&pool).await?;
        let newest: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM chat_messages")
            .fetch_one(&pool)
            .await?;
        Ok(Store {
            pool,
            newest_chat: std::sync::Arc::new(watch::channel(newest).0),
        })
    }

    /// Changes whenever a chat message is added.
    pub fn chat_changes(&self) -> watch::Receiver<i64> {
        self.newest_chat.subscribe()
    }

    pub async fn chat_thread(&self) -> sqlx::Result<Option<(String, ReplyCursor)>> {
        let row = sqlx::query(
            "SELECT thread_id, ingested_run, ingested_in_run FROM chat_thread WHERE singleton = 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| {
            let cursor = ReplyCursor {
                run: row.get("ingested_run"),
                in_run: row.get("ingested_in_run"),
            };
            (row.get("thread_id"), cursor)
        }))
    }

    pub async fn insert_chat_thread(&self, thread_id: &str) -> sqlx::Result<()> {
        sqlx::query("INSERT INTO chat_thread (singleton, thread_id) VALUES (1, ?)")
            .bind(thread_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn delete_chat_thread(&self, thread_id: &str) -> sqlx::Result<()> {
        sqlx::query("DELETE FROM chat_thread WHERE singleton = 1 AND thread_id = ?")
            .bind(thread_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Appends a message from `author`, or from the bot when it is `None`.
    pub async fn insert_chat_message(
        &self,
        author: Option<&Me>,
        draft: Draft<'_>,
        at: UnixMs,
    ) -> sqlx::Result<ChatMessage> {
        let mut conn = self.pool.acquire().await?;
        let message = Self::append_chat_message(&mut conn, author, draft, at).await?;
        self.newest_chat.send_replace(message.id);
        Ok(message)
    }

    async fn append_chat_message(
        conn: &mut SqliteConnection,
        author: Option<&Me>,
        draft: Draft<'_>,
        at: UnixMs,
    ) -> sqlx::Result<ChatMessage> {
        let display_name = match author {
            None => BOT_NAME.to_owned(),
            Some(me) if draft.from_agent => format!("{}'s agent", me.display_name),
            Some(me) => me.display_name.clone(),
        };
        let id = sqlx::query(
            "INSERT INTO chat_messages
                 (author, display_name, text, created_at_ms, to_bot, recipient, reply_to, from_agent)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(author.map(|me| &me.login.0))
        .bind(&display_name)
        .bind(draft.text)
        .bind(at)
        .bind(draft.to_bot)
        .bind(draft.to.map(|login| &login.0))
        .bind(draft.reply_to)
        .bind(draft.from_agent)
        .execute(conn)
        .await?
        .last_insert_rowid();
        Ok(ChatMessage {
            id,
            author: author.map(|me| me.login.clone()),
            display_name,
            text: draft.text.to_owned(),
            created_at_ms: at,
            to_bot: draft.to_bot,
            to: draft.to.cloned(),
            reply_to: draft.reply_to,
            from_agent: draft.from_agent,
            delivered_at_ms: None,
        })
    }

    pub async fn chat_message_exists(&self, id: i64) -> sqlx::Result<bool> {
        Ok(sqlx::query("SELECT 1 FROM chat_messages WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .is_some())
    }

    /// Messages for `login`'s agent after `after`, oldest first: those
    /// addressed to them and those to the whole chat, leaving out their own
    /// agent's. Without `after`, the latest [`INBOX_PAGE`] of them.
    pub async fn inbox(&self, login: &UserLogin, after: Option<i64>) -> sqlx::Result<InboxPage> {
        let mut tx = self.pool.begin().await?;
        let newest: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM chat_messages")
            .fetch_one(&mut *tx)
            .await?;
        let mut rows = sqlx::query(
            "SELECT * FROM chat_messages
             WHERE id > ?1 AND id <= ?2
               AND (recipient IS NULL OR recipient = ?3)
               AND NOT (author IS ?3 AND from_agent)
             ORDER BY id DESC LIMIT ?4",
        )
        .bind(after.unwrap_or(0))
        .bind(newest)
        .bind(&login.0)
        .bind(if after.is_some() {
            CHAT_PAGE
        } else {
            INBOX_PAGE
        })
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        rows.reverse();
        let messages: Vec<ChatMessage> = rows.iter().map(chat_message).collect();
        // A full page may stop short of the newest message, so the next read starts after it.
        let cursor = match messages.last() {
            Some(last) if after.is_some() && messages.len() == CHAT_PAGE as usize => last.id,
            _ => newest,
        };
        Ok(InboxPage { messages, cursor })
    }

    /// `login`'s messages to members whose agents have not taken them yet.
    pub async fn undelivered_from(&self, login: &UserLogin) -> sqlx::Result<Vec<ChatMessage>> {
        let rows = sqlx::query(
            "SELECT * FROM chat_messages
             WHERE author = ? AND recipient IS NOT NULL AND delivered_at_ms IS NULL
             ORDER BY id LIMIT ?",
        )
        .bind(&login.0)
        .bind(INBOX_PAGE)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(chat_message).collect())
    }

    /// The oldest undelivered addressed messages, for every recipient.
    pub async fn undelivered(&self) -> sqlx::Result<Vec<ChatMessage>> {
        let rows = sqlx::query(
            "SELECT * FROM chat_messages
             WHERE recipient IS NOT NULL AND delivered_at_ms IS NULL
             ORDER BY id LIMIT ?",
        )
        .bind(INBOX_PAGE)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(chat_message).collect())
    }

    /// Marks `recipient`'s messages up to `through` delivered.
    pub async fn mark_delivered(
        &self,
        recipient: &UserLogin,
        through: i64,
        at: UnixMs,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE chat_messages SET delivered_at_ms = ?
             WHERE recipient = ? AND id <= ? AND delivered_at_ms IS NULL",
        )
        .bind(at)
        .bind(&recipient.0)
        .bind(through)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Up to [`CHAT_PAGE`] messages, oldest first: the first ones after `after`,
    /// or the latest ones without it.
    pub async fn chat_messages(&self, after: Option<i64>) -> sqlx::Result<Vec<ChatMessage>> {
        let rows = match after {
            Some(after) => {
                sqlx::query("SELECT * FROM chat_messages WHERE id > ? ORDER BY id LIMIT ?")
                    .bind(after)
                    .bind(CHAT_PAGE)
                    .fetch_all(&self.pool)
                    .await?
            }
            None => {
                let mut rows = sqlx::query("SELECT * FROM chat_messages ORDER BY id DESC LIMIT ?")
                    .bind(CHAT_PAGE)
                    .fetch_all(&self.pool)
                    .await?;
                rows.reverse();
                rows
            }
        };
        Ok(rows.iter().map(chat_message).collect())
    }

    /// Adds `login`'s `emoji` to message `id`, or removes it if it is already
    /// there. Returns false if there is no such message.
    pub async fn toggle_chat_reaction(
        &self,
        id: i64,
        login: &UserLogin,
        emoji: &str,
        at: UnixMs,
    ) -> sqlx::Result<bool> {
        let mut tx = self.pool.begin().await?;
        let exists = sqlx::query("SELECT 1 FROM chat_messages WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .is_some();
        if !exists {
            return Ok(false);
        }
        let removed = sqlx::query(
            "DELETE FROM chat_reactions WHERE message_id = ? AND emoji = ? AND login = ?",
        )
        .bind(id)
        .bind(emoji)
        .bind(&login.0)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if removed == 0 {
            sqlx::query(
                "INSERT INTO chat_reactions (message_id, login, emoji, created_at_ms)
                 VALUES (?, ?, ?, ?)",
            )
            .bind(id)
            .bind(&login.0)
            .bind(emoji)
            .bind(at)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// The reactions on the latest [`CHAT_PAGE`] messages, by message, then by
    /// each emoji's first use.
    pub async fn chat_reactions(&self) -> sqlx::Result<Vec<ChatReaction>> {
        let rows = sqlx::query(
            "SELECT message_id, emoji, login FROM chat_reactions
             WHERE message_id >= COALESCE(
                 (SELECT id FROM chat_messages ORDER BY id DESC LIMIT 1 OFFSET ?1 - 1), 0)
             ORDER BY message_id, created_at_ms, rowid",
        )
        .bind(CHAT_PAGE)
        .fetch_all(&self.pool)
        .await?;
        let mut reactions: Vec<ChatReaction> = Vec::new();
        for row in &rows {
            let message_id: i64 = row.get("message_id");
            let emoji: String = row.get("emoji");
            let login = UserLogin(row.get("login"));
            let found = reactions
                .iter_mut()
                .rev()
                .take_while(|reaction| reaction.message_id == message_id)
                .find(|reaction| reaction.emoji == emoji);
            match found {
                Some(reaction) => reaction.logins.push(login),
                None => reactions.push(ChatReaction {
                    message_id,
                    emoji,
                    logins: vec![login],
                }),
            }
        }
        Ok(reactions)
    }

    /// The people's messages since the last one before `id` that tagged the bot,
    /// at most [`CHAT_CONTEXT`] of them, oldest first.
    pub async fn chat_context(&self, id: i64) -> sqlx::Result<Vec<ChatMessage>> {
        let mut rows = sqlx::query(
            "SELECT * FROM chat_messages
             WHERE id < ?1 AND author IS NOT NULL
               AND id > COALESCE((SELECT MAX(id) FROM chat_messages WHERE to_bot AND id < ?1), 0)
             ORDER BY id DESC LIMIT ?2",
        )
        .bind(id)
        .bind(CHAT_CONTEXT)
        .fetch_all(&self.pool)
        .await?;
        rows.reverse();
        Ok(rows.iter().map(chat_message).collect())
    }

    /// Appends the bot's `replies` and moves the thread's cursor from `from` to
    /// `to`. Does nothing, and returns false, if the cursor is no longer at `from`.
    pub async fn ingest_replies(
        &self,
        thread_id: &str,
        from: &ReplyCursor,
        to: &ReplyCursor,
        replies: &[&str],
        at: UnixMs,
    ) -> sqlx::Result<bool> {
        let mut tx = self.pool.begin().await?;
        let moved = sqlx::query(
            "UPDATE chat_thread SET ingested_run = ?, ingested_in_run = ?
             WHERE singleton = 1 AND thread_id = ? AND ingested_run IS ? AND ingested_in_run = ?",
        )
        .bind(&to.run)
        .bind(to.in_run)
        .bind(thread_id)
        .bind(&from.run)
        .bind(from.in_run)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if moved == 0 {
            return Ok(false);
        }
        let mut newest = None;
        for reply in replies {
            let draft = Draft {
                text: reply,
                ..Draft::default()
            };
            newest = Some(
                Self::append_chat_message(&mut tx, None, draft, at)
                    .await?
                    .id,
            );
        }
        tx.commit().await?;
        if let Some(id) = newest {
            self.newest_chat.send_replace(id);
        }
        Ok(true)
    }

    pub async fn insert_job(&self, entry: &RenderJob) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO jobs (id, created_at, record, inputs) VALUES (?, ?, ?, ?)")
            .bind(entry.job.id.0.to_string())
            .bind(entry.job.created_at)
            .bind(serde_json::to_string(&entry.job)?)
            .bind(serde_json::to_string(&entry.inputs)?)
            .execute(&mut *tx)
            .await?;
        Self::write_tasks(&mut tx, entry.tasks.iter()).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn write_jobs(&self, changes: &BTreeMap<JobId, JobChange>) -> anyhow::Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for change in changes.values() {
            sqlx::query("UPDATE jobs SET record = ?, finished_at = ? WHERE id = ?")
                .bind(serde_json::to_string(&change.job)?)
                .bind(change.job.finished_at)
                .bind(change.job.id.0.to_string())
                .execute(&mut *tx)
                .await?;
            Self::write_tasks(&mut tx, change.tasks.values()).await?;
            for artifact in &change.artifacts {
                Self::insert_artifact(&mut tx, artifact).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn attach_artifact(&self, artifact: &Artifact) -> anyhow::Result<()> {
        let mut connection = self.pool.acquire().await?;
        Self::insert_artifact(&mut connection, artifact).await
    }

    async fn insert_artifact(
        connection: &mut SqliteConnection,
        artifact: &Artifact,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO artifacts (task_id, rel_path, frame, hash, size_bytes)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(artifact.task_id.0.to_string())
        .bind(&artifact.rel_path)
        .bind(artifact.frame)
        .bind(&artifact.hash.0)
        .bind(i64::try_from(artifact.size_bytes)?)
        .execute(connection)
        .await?;
        Ok(())
    }

    async fn write_tasks<'a>(
        tx: &mut Transaction<'_, Sqlite>,
        tasks: impl Iterator<Item = &'a Task>,
    ) -> anyhow::Result<()> {
        let mut tasks = tasks.peekable();
        while tasks.peek().is_some() {
            let rows = tasks
                .by_ref()
                .take(200)
                .map(|task| {
                    Ok((
                        task.id.0.to_string(),
                        task.job_id.0.to_string(),
                        task.index,
                        serde_json::to_string(task)?,
                    ))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            let mut query =
                QueryBuilder::new("INSERT INTO tasks (id, job_id, task_index, record) ");
            query.push_values(rows, |mut row, (id, job_id, index, record)| {
                row.push_bind(id)
                    .push_bind(job_id)
                    .push_bind(index)
                    .push_bind(record);
            });
            query.push(" ON CONFLICT (id) DO UPDATE SET record = excluded.record");
            query.build().execute(&mut **tx).await?;
        }
        Ok(())
    }

    pub async fn jobs(&self, since: UnixMs) -> anyhow::Result<Vec<Job>> {
        let records: Vec<String> = sqlx::query_scalar(
            "SELECT record FROM jobs WHERE created_at >= ? ORDER BY created_at DESC, id DESC",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        decode_records(records)
    }

    pub async fn unfinished_jobs(&self) -> anyhow::Result<Vec<RenderJob>> {
        let mut tx = self.pool.begin().await?;
        let rows = sqlx::query("SELECT record, inputs FROM jobs WHERE finished_at IS NULL")
            .fetch_all(&mut *tx)
            .await?;
        let mut jobs = Vec::new();
        for row in rows {
            let job: Job = serde_json::from_str(row.get("record"))?;
            let inputs = serde_json::from_str(row.get("inputs"))?;
            let tasks = Self::job_tasks(&mut tx, job.id).await?;
            let paths = Self::job_artifacts(&mut tx, job.id)
                .await?
                .into_iter()
                .map(|artifact| artifact.rel_path)
                .collect();
            jobs.push(RenderJob::load(job, inputs, tasks, paths));
        }
        tx.commit().await?;
        Ok(jobs)
    }

    pub async fn job(&self, id: JobId) -> anyhow::Result<Option<Job>> {
        let record: Option<String> = sqlx::query_scalar("SELECT record FROM jobs WHERE id = ?")
            .bind(id.0.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(record
            .map(|record| serde_json::from_str(&record))
            .transpose()?)
    }

    pub async fn job_detail(&self, id: JobId) -> anyhow::Result<Option<JobDetail>> {
        let mut tx = self.pool.begin().await?;
        let record: Option<String> = sqlx::query_scalar("SELECT record FROM jobs WHERE id = ?")
            .bind(id.0.to_string())
            .fetch_optional(&mut *tx)
            .await?;
        let Some(record) = record else {
            return Ok(None);
        };
        let detail = JobDetail {
            job: serde_json::from_str(&record)?,
            tasks: Self::job_tasks(&mut tx, id).await?,
            artifacts: Self::job_artifacts(&mut tx, id).await?,
        };
        tx.commit().await?;
        Ok(Some(detail))
    }

    pub async fn outputs(&self, id: JobId) -> anyhow::Result<Option<Vec<Artifact>>> {
        let mut tx = self.pool.begin().await?;
        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM jobs WHERE id = ?")
            .bind(id.0.to_string())
            .fetch_optional(&mut *tx)
            .await?;
        if exists.is_none() {
            return Ok(None);
        }
        let outputs = Self::job_artifacts(&mut tx, id).await?;
        tx.commit().await?;
        Ok(Some(outputs))
    }

    async fn job_tasks(tx: &mut Transaction<'_, Sqlite>, id: JobId) -> anyhow::Result<Vec<Task>> {
        let records =
            sqlx::query_scalar("SELECT record FROM tasks WHERE job_id = ? ORDER BY task_index")
                .bind(id.0.to_string())
                .fetch_all(&mut **tx)
                .await?;
        decode_records(records)
    }

    async fn job_artifacts(
        tx: &mut Transaction<'_, Sqlite>,
        id: JobId,
    ) -> anyhow::Result<Vec<Artifact>> {
        let rows = sqlx::query(
            "SELECT a.task_id, a.rel_path, a.frame, a.hash, a.size_bytes
             FROM artifacts a JOIN tasks t ON a.task_id = t.id
             WHERE t.job_id = ? ORDER BY a.frame, a.rel_path, t.task_index",
        )
        .bind(id.0.to_string())
        .fetch_all(&mut **tx)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(Artifact {
                    task_id: TaskId(row.get::<String, _>("task_id").parse()?),
                    rel_path: row.get("rel_path"),
                    frame: row.get("frame"),
                    hash: BlobHash(row.get("hash")),
                    size_bytes: u64::try_from(row.get::<i64, _>("size_bytes"))?,
                })
            })
            .collect()
    }

    pub async fn task_exists(&self, id: TaskId) -> anyhow::Result<bool> {
        let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM tasks WHERE id = ?")
            .bind(id.0.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(found.is_some())
    }

    pub async fn session_task_exists(&self, id: TaskId) -> anyhow::Result<bool> {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM tasks WHERE id = ? AND json_extract(record, '$.payload.engine') = 'session'",
        )
        .bind(id.0.to_string())
        .fetch_optional(&self.pool)
        .await?;
        Ok(found.is_some())
    }

    /// Every stored host. Status is not stored, so these come back offline.
    pub async fn hosts(&self) -> anyhow::Result<Vec<Host>> {
        let rows = sqlx::query("SELECT id, owner, spec, last_seen FROM hosts")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|row| {
                let spec: HostSpec = serde_json::from_str(row.get("spec"))?;
                Ok(Host {
                    id: HostId(row.get::<String, _>("id").parse()?),
                    owner: UserLogin(row.get("owner")),
                    spec,
                    status: HostStatus::Offline,
                    last_seen: row.get("last_seen"),
                    update: Default::default(),
                })
            })
            .collect()
    }

    pub async fn services(&self) -> anyhow::Result<Vec<ServiceRecord>> {
        let records = sqlx::query_scalar("SELECT record FROM services ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        decode_records(records)
    }

    pub async fn put_service(&self, record: &ServiceRecord) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO services (id, record) VALUES (?, ?)
             ON CONFLICT (id) DO UPDATE SET record = excluded.record",
        )
        .bind(record.id.0.to_string())
        .bind(serde_json::to_string(record)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_service(&self, id: ServiceId) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM services WHERE id = ?")
            .bind(id.0.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn sandboxes(&self) -> anyhow::Result<(Vec<SandboxRecord>, Vec<HostId>)> {
        let records = sqlx::query_scalar("SELECT record FROM sandboxes ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        let off: Vec<String> = sqlx::query_scalar("SELECT host_id FROM sandbox_hosts_off")
            .fetch_all(&self.pool)
            .await?;
        let off = off
            .iter()
            .map(|id| Ok(HostId(Uuid::parse_str(id)?)))
            .collect::<anyhow::Result<_>>()?;
        Ok((decode_records(records)?, off))
    }

    pub async fn put_sandbox(&self, record: &SandboxRecord) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO sandboxes (id, record) VALUES (?, ?)
             ON CONFLICT (id) DO UPDATE SET record = excluded.record",
        )
        .bind(record.id.0.to_string())
        .bind(serde_json::to_string(record)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_sandbox(&self, id: SandboxId) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM sandboxes WHERE id = ?")
            .bind(id.0.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_sandboxes_enabled(&self, host: HostId, enabled: bool) -> anyhow::Result<()> {
        let query = if enabled {
            "DELETE FROM sandbox_hosts_off WHERE host_id = ?"
        } else {
            "INSERT INTO sandbox_hosts_off (host_id) VALUES (?) ON CONFLICT DO NOTHING"
        };
        sqlx::query(query)
            .bind(host.0.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn host_exists(&self, id: HostId) -> anyhow::Result<bool> {
        let row = sqlx::query("SELECT 1 FROM hosts WHERE id = ?")
            .bind(id.0.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    pub async fn apply(&self, write: &Write) -> anyhow::Result<()> {
        match write {
            Write::Host(host) => {
                // A host's owner never changes, so a row with another owner is left alone.
                let done = sqlx::query(
                    "INSERT INTO hosts (id, owner, spec, last_seen) VALUES (?, ?, ?, ?)
                     ON CONFLICT (id) DO UPDATE SET spec = excluded.spec, last_seen = excluded.last_seen
                     WHERE hosts.owner = excluded.owner",
                )
                .bind(host.id.0.to_string())
                .bind(&host.owner.0)
                .bind(serde_json::to_string(&host.spec)?)
                .bind(host.last_seen)
                .execute(&self.pool)
                .await?;
                anyhow::ensure!(
                    done.rows_affected() == 1,
                    "host {} is stored with another owner",
                    host.id.0
                );
            }
            Write::Rollup(id, fold) => self.merge_fold(*id, fold).await?,
        }
        Ok(())
    }

    /// Adds `fold` to whatever is already stored for its minute.
    async fn merge_fold(&self, id: HostId, fold: &MinuteFold) -> anyhow::Result<()> {
        let id = id.0.to_string();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO minute_folds (host_id, minute, samples, cpu_sum, ram_max) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (host_id, minute) DO UPDATE SET
                samples = samples + excluded.samples,
                cpu_sum = cpu_sum + excluded.cpu_sum,
                ram_max = max(ram_max, excluded.ram_max)",
        )
        .bind(&id)
        .bind(fold.minute)
        .bind(fold.samples)
        .bind(fold.cpu_sum)
        .bind(fold.ram_max as i64)
        .execute(&mut *tx)
        .await?;
        for (index, gpu) in &fold.gpus {
            sqlx::query(
                "INSERT INTO gpu_minute_folds
                    (host_id, minute, gpu_index, samples, util_sum, vram_max, temp_max, power_sum, power_samples)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT (host_id, minute, gpu_index) DO UPDATE SET
                    samples = samples + excluded.samples,
                    util_sum = util_sum + excluded.util_sum,
                    vram_max = max(vram_max, excluded.vram_max),
                    temp_max = max(temp_max, excluded.temp_max),
                    power_sum = power_sum + excluded.power_sum,
                    power_samples = power_samples + excluded.power_samples",
            )
            .bind(&id)
            .bind(fold.minute)
            .bind(index)
            .bind(gpu.samples)
            .bind(gpu.util_sum)
            .bind(gpu.vram_max as i64)
            .bind(gpu.temp_max)
            .bind(gpu.power_sum)
            .bind(gpu.power_samples)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Rollups for `id` with `minute >= since`, oldest first.
    pub async fn history(&self, id: HostId, since: UnixMs) -> anyhow::Result<Vec<TelemetryRollup>> {
        let id = id.0.to_string();
        // One read transaction, so a flush that commits between the two
        // queries cannot mix CPU and GPU rows from different moments.
        let mut tx = self.pool.begin().await?;
        let minutes = sqlx::query(
            "SELECT minute, samples, cpu_sum, ram_max FROM minute_folds
             WHERE host_id = ? AND minute >= ? ORDER BY minute",
        )
        .bind(&id)
        .bind(since)
        .fetch_all(&mut *tx)
        .await?;
        let mut folds: BTreeMap<UnixMs, MinuteFold> = minutes
            .iter()
            .map(|row| {
                let minute = row.get("minute");
                let fold = MinuteFold {
                    minute,
                    samples: row.get("samples"),
                    cpu_sum: row.get("cpu_sum"),
                    ram_max: row.get::<i64, _>("ram_max") as u64,
                    gpus: BTreeMap::new(),
                };
                (minute, fold)
            })
            .collect();
        let gpus = sqlx::query(
            "SELECT minute, gpu_index, samples, util_sum, vram_max, temp_max, power_sum, power_samples
             FROM gpu_minute_folds WHERE host_id = ? AND minute >= ?",
        )
        .bind(&id)
        .bind(since)
        .fetch_all(&mut *tx)
        .await?;
        for row in &gpus {
            let Some(fold) = folds.get_mut(&row.get("minute")) else {
                continue;
            };
            let gpu = GpuFold {
                samples: row.get("samples"),
                util_sum: row.get("util_sum"),
                vram_max: row.get::<i64, _>("vram_max") as u64,
                temp_max: row.get("temp_max"),
                power_sum: row.get("power_sum"),
                power_samples: row.get("power_samples"),
            };
            fold.gpus.insert(row.get("gpu_index"), gpu);
        }
        Ok(folds.into_values().map(MinuteFold::close).collect())
    }

    /// Records that `me` was just identified. Safe to repeat.
    pub async fn record_member(&self, me: &Me, at: UnixMs) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO members (login, display_name, profile_pic_url, first_seen_ms, last_seen_ms)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (login) DO UPDATE SET
                display_name = excluded.display_name,
                profile_pic_url = excluded.profile_pic_url,
                last_seen_ms = max(last_seen_ms, excluded.last_seen_ms)",
        )
        .bind(&me.login.0)
        .bind(&me.display_name)
        .bind(&me.profile_pic_url)
        .bind(at)
        .bind(at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Everyone identified so far, most recently seen first.
    pub async fn members(&self) -> anyhow::Result<Vec<Member>> {
        let rows = sqlx::query(
            "SELECT login, display_name, profile_pic_url, first_seen_ms, last_seen_ms
             FROM members ORDER BY last_seen_ms DESC, login",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|row| Member {
                login: UserLogin(row.get("login")),
                display_name: row.get("display_name"),
                profile_pic_url: row.get("profile_pic_url"),
                first_seen_ms: row.get("first_seen_ms"),
                last_seen_ms: row.get("last_seen_ms"),
            })
            .collect())
    }

    pub async fn prune_rollups(&self, before: UnixMs) -> anyhow::Result<u64> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM gpu_minute_folds WHERE minute < ?")
            .bind(before)
            .execute(&mut *tx)
            .await?;
        let done = sqlx::query("DELETE FROM minute_folds WHERE minute < ?")
            .bind(before)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(done.rows_affected())
    }
}

fn decode_records<T: serde::de::DeserializeOwned>(records: Vec<String>) -> anyhow::Result<Vec<T>> {
    records
        .iter()
        .map(|record| Ok(serde_json::from_str(record)?))
        .collect()
}

#[cfg(test)]
mod tests {
    use protocol::{CpuSpec, GpuRollup};
    use uuid::Uuid;

    use super::*;
    use crate::rollup::tests::{gpu, sample};

    fn host(id: HostId, hostname: &str, last_seen: UnixMs) -> Host {
        Host {
            id,
            owner: UserLogin("alice@github".into()),
            spec: HostSpec {
                hostname: hostname.into(),
                os: "Linux".into(),
                kernel: "6".into(),
                agent_version: "0.1.0".into(),
                cpu: CpuSpec {
                    model: "cpu".into(),
                    physical_cores: 8,
                    threads: 16,
                    max_mhz: 5000,
                },
                ram_bytes: 64,
                disks: vec![],
                gpus: vec![],
                engines: vec![],
                capabilities: Default::default(),
                build: None,
            },
            status: HostStatus::Idle,
            last_seen,
            update: Default::default(),
        }
    }

    #[tokio::test]
    async fn hosts_and_rollups_round_trip_and_prune() {
        let store = Store::open("sqlite::memory:").await.unwrap();
        let id = HostId(Uuid::from_u128(1));
        assert!(!store.host_exists(id).await.unwrap());

        store
            .apply(&Write::Host(host(id, "box-a", 1_000)))
            .await
            .unwrap();
        store
            .apply(&Write::Host(host(id, "box-b", 2_000)))
            .await
            .unwrap();
        assert!(store.host_exists(id).await.unwrap());

        let loaded = store.hosts().await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].spec.hostname, "box-b");
        assert_eq!(loaded[0].status, HostStatus::Offline);
        assert_eq!(loaded[0].last_seen, 2_000);

        let r1 = MinuteFold::new(&sample(
            60_000,
            12.5,
            100,
            vec![gpu(0, 50.0, 1024, 60.0, Some(180.0))],
        ));
        let r2 = MinuteFold::new(&sample(120_000, 25.0, 200, vec![]));
        store.apply(&Write::Rollup(id, r1.clone())).await.unwrap();
        store.apply(&Write::Rollup(id, r2.clone())).await.unwrap();
        let (r1, r2) = (r1.close(), r2.close());

        assert_eq!(
            store.history(id, 60_000).await.unwrap(),
            vec![r1, r2.clone()]
        );
        assert_eq!(store.history(id, 120_000).await.unwrap(), vec![r2.clone()]);

        assert_eq!(store.prune_rollups(120_000).await.unwrap(), 1);
        assert_eq!(store.history(id, 0).await.unwrap(), vec![r2]);
    }

    #[tokio::test]
    async fn flushes_of_the_same_minute_merge() {
        let store = Store::open("sqlite::memory:").await.unwrap();
        let id = HostId(Uuid::from_u128(1));
        store.apply(&Write::Host(host(id, "box", 0))).await.unwrap();
        let mut first = MinuteFold::new(&sample(
            60_000,
            80.0,
            100,
            vec![gpu(0, 90.0, 8, 70.0, Some(300.0))],
        ));
        first.push(&sample(61_000, 50.0, 40, vec![gpu(0, 30.0, 4, 50.0, None)]));
        let second = MinuteFold::new(&sample(
            62_000,
            20.0,
            10,
            vec![gpu(0, 60.0, 2, 40.0, Some(100.0))],
        ));

        store.apply(&Write::Rollup(id, first)).await.unwrap();
        store.apply(&Write::Rollup(id, second)).await.unwrap();

        assert_eq!(
            store.history(id, 0).await.unwrap(),
            vec![TelemetryRollup {
                minute: 60_000,
                cpu_util_avg: 50.0,
                ram_used_max: 100,
                gpus: vec![GpuRollup {
                    index: 0,
                    util_avg: 60.0,
                    vram_used_max: 8,
                    temp_max: 70.0,
                    power_avg: Some(200.0),
                }],
            }]
        );
    }

    #[tokio::test]
    async fn rollups_stored_before_folds_are_served_unchanged() {
        let path =
            std::env::temp_dir().join(format!("hosting-gpu-migrate-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let url = format!("sqlite://{}?mode=rwc", path.display());
        let id = HostId(Uuid::from_u128(1));
        let old = TelemetryRollup {
            minute: 60_000,
            cpu_util_avg: 12.5,
            ram_used_max: 100,
            gpus: vec![GpuRollup {
                index: 0,
                util_avg: 50.0,
                vram_used_max: 1024,
                temp_max: 60.0,
                power_avg: None,
            }],
        };
        {
            let pool = SqlitePool::connect(&url).await.unwrap();
            let mut first = sqlx::migrate!();
            first.migrations = first.migrations[..1].to_vec().into();
            first.run(&pool).await.unwrap();
            sqlx::query("INSERT INTO hosts VALUES (?, 'alice@github', '{}', 0)")
                .bind(id.0.to_string())
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO telemetry_rollups VALUES (?, ?, ?)")
                .bind(id.0.to_string())
                .bind(old.minute)
                .bind(serde_json::to_string(&old).unwrap())
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }

        let store = Store::open(&url).await.unwrap();

        assert_eq!(store.history(id, 0).await.unwrap(), vec![old]);
    }

    #[tokio::test]
    async fn members_upsert_and_list_most_recent_first() {
        let store = Store::open("sqlite::memory:").await.unwrap();
        let person = |login: &str, name: &str, pic: Option<&str>| Me {
            login: UserLogin(login.into()),
            display_name: name.into(),
            profile_pic_url: pic.map(Into::into),
        };
        store
            .record_member(&person("alice@github", "Alice", None), 1_000)
            .await
            .unwrap();
        store
            .record_member(&person("bob@github", "Bob", None), 2_000)
            .await
            .unwrap();
        store
            .record_member(
                &person("alice@github", "Alice L", Some("https://a/p.png")),
                3_000,
            )
            .await
            .unwrap();
        // A late write from a stale cache entry never moves last_seen back.
        store
            .record_member(&person("bob@github", "Bob", None), 1_500)
            .await
            .unwrap();

        let members = store.members().await.unwrap();
        assert_eq!(
            members,
            vec![
                Member {
                    login: UserLogin("alice@github".into()),
                    display_name: "Alice L".into(),
                    profile_pic_url: Some("https://a/p.png".into()),
                    first_seen_ms: 1_000,
                    last_seen_ms: 3_000,
                },
                Member {
                    login: UserLogin("bob@github".into()),
                    display_name: "Bob".into(),
                    profile_pic_url: None,
                    first_seen_ms: 2_000,
                    last_seen_ms: 2_000,
                },
            ]
        );
    }
}
