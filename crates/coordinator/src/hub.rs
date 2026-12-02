//! The one task that owns the `Registry`. Handlers reach it through `Hub`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use protocol::{
    BrowserEvent, HostId, HostWithRecent, Job, JobId, TaskId, TaskOutcome, Telemetry, UnixMs,
    UserLogin,
};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    time::Instant,
};
use tracing::{error, info};

use crate::{
    files::Files,
    jobs::{JOB_HISTORY_MS, RenderJob, TaskUpdate},
    registry::{
        AgentTx, ConnId, Effects, Hello, HelloError, MonoMs, Now, PauseError, Registry, Write,
    },
    rollup::MINUTE_MS,
    store::Store,
};

const ROLLUP_RETENTION_MS: UnixMs = 7 * 24 * 60 * MINUTE_MS;

/// Reads both clocks. `mono` counts from the hub's start on tokio's clock.
#[derive(Clone, Copy)]
struct Clock(Instant);

impl Clock {
    fn now(self) -> Now {
        Now {
            wall: now_ms(),
            mono: self.0.elapsed().as_millis() as MonoMs,
        }
    }
}

pub fn now_ms() -> UnixMs {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock before 1970")
        .as_millis() as UnixMs
}

#[allow(clippy::large_enum_variant)]
enum Command {
    Hello {
        conn: ConnId,
        hello: Hello,
        agent: AgentTx,
        reply: oneshot::Sender<Result<(), HelloError>>,
    },
    Telemetry {
        conn: ConnId,
        sample: Telemetry,
    },
    PausedChanged {
        conn: ConnId,
        paused: bool,
    },
    Disconnected {
        conn: ConnId,
    },
    Hosts {
        reply: oneshot::Sender<Vec<HostWithRecent>>,
    },
    Pause {
        host_id: HostId,
        caller: UserLogin,
        paused: bool,
        reply: oneshot::Sender<Result<(), PauseError>>,
    },
    CreateJob {
        entry: RenderJob,
        reply: oneshot::Sender<anyhow::Result<Job>>,
    },
    CancelJob {
        id: JobId,
        caller: UserLogin,
        reply: oneshot::Sender<anyhow::Result<CancelResult>>,
    },
    Task {
        conn: ConnId,
        id: TaskId,
        attempt: u32,
        update: TaskUpdate,
    },
    Subscribe {
        reply: oneshot::Sender<(BrowserEvent, broadcast::Receiver<BrowserEvent>)>,
    },
    Shutdown {
        reply: oneshot::Sender<bool>,
    },
}

pub enum CancelResult {
    Cancelled,
    UnknownJob,
    NotSubmitter,
    Ended,
}

#[derive(Clone)]
pub struct Hub {
    commands: mpsc::Sender<Command>,
    next_conn: Arc<AtomicU64>,
    pub store: Store,
}

impl Hub {
    pub async fn start(store: Store, files: Files) -> anyhow::Result<Hub> {
        let mut registry = Registry::load(store.hosts().await?);
        let recovery = registry.recover_jobs(store.unfinished_jobs().await?, now_ms());
        apply_jobs(&store, &files, &recovery).await?;
        let (commands, rx) = mpsc::channel(1024);
        let runner_store = store.clone();
        tokio::spawn(async move {
            if let Err(e) = run(registry, runner_store, files, rx).await {
                error!("registry stopped: {e:#}");
            }
        });
        Ok(Hub {
            commands,
            next_conn: Arc::new(AtomicU64::new(1)),
            store,
        })
    }

    pub async fn stopped(&self) {
        self.commands.closed().await;
    }

    pub fn new_conn(&self) -> ConnId {
        ConnId(self.next_conn.fetch_add(1, Ordering::Relaxed))
    }

    async fn ask<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> T {
        let (reply, answer) = oneshot::channel();
        self.send(command(reply)).await;
        answer.await.expect("registry task stopped")
    }

    /// After `shutdown` the registry is gone, and a report sent to it is moot.
    async fn send(&self, command: Command) {
        let _ = self.commands.send(command).await;
    }

    pub async fn hello(
        &self,
        conn: ConnId,
        hello: Hello,
        agent: AgentTx,
    ) -> Result<(), HelloError> {
        self.ask(|reply| Command::Hello {
            conn,
            hello,
            agent,
            reply,
        })
        .await
    }

    pub async fn telemetry(&self, conn: ConnId, sample: Telemetry) {
        self.send(Command::Telemetry { conn, sample }).await
    }

    pub async fn paused_changed(&self, conn: ConnId, paused: bool) {
        self.send(Command::PausedChanged { conn, paused }).await
    }

    pub async fn disconnected(&self, conn: ConnId) {
        self.send(Command::Disconnected { conn }).await
    }

    pub async fn hosts(&self) -> Vec<HostWithRecent> {
        self.ask(|reply| Command::Hosts { reply }).await
    }

    pub async fn pause(
        &self,
        host_id: HostId,
        caller: UserLogin,
        paused: bool,
    ) -> Result<(), PauseError> {
        self.ask(|reply| Command::Pause {
            host_id,
            caller,
            paused,
            reply,
        })
        .await
    }

    pub async fn create_job(&self, entry: RenderJob) -> anyhow::Result<Job> {
        self.ask(|reply| Command::CreateJob { entry, reply }).await
    }

    pub async fn cancel_job(&self, id: JobId, caller: UserLogin) -> anyhow::Result<CancelResult> {
        self.ask(|reply| Command::CancelJob { id, caller, reply })
            .await
    }

    pub async fn task(&self, conn: ConnId, id: TaskId, attempt: u32, update: TaskUpdate) {
        self.send(Command::Task {
            conn,
            id,
            attempt,
            update,
        })
        .await;
    }

    /// Writes every open minute and `last_seen`, closes agent sockets, and
    /// stops the registry.
    /// Writes open minutes and `last_seen`. False if any write failed.
    pub async fn shutdown(&self) -> bool {
        self.ask(|reply| Command::Shutdown { reply }).await
    }

    /// A `Snapshot` and a receiver for every event after it.
    pub async fn subscribe(&self) -> (BrowserEvent, broadcast::Receiver<BrowserEvent>) {
        self.ask(|reply| Command::Subscribe { reply }).await
    }
}

async fn run(
    mut registry: Registry,
    store: Store,
    files: Files,
    mut commands: mpsc::Receiver<Command>,
) -> anyhow::Result<()> {
    let clock = Clock(Instant::now());
    let (events, _) = broadcast::channel(256);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut reconcile = tokio::time::interval(Duration::from_secs(10));
    let mut prune = tokio::time::interval(Duration::from_secs(3600));
    loop {
        let effects = tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Shutdown { reply }) => {
                    let effects = registry.shutdown();
                    let saved = apply(&store, &effects.writes).await;
                    let jobs = apply_jobs(&store, &files, &effects).await;
                    let _ = reply.send(saved && jobs.is_ok());
                    return jobs;
                }
                Some(command) => handle(&mut registry, &store, &files, &events, clock.now(), command).await?,
                None => return Ok(()),
            },
            _ = tick.tick() => registry.tick(clock.now()),
            _ = reconcile.tick() => Effects { reschedule: true, ..Effects::default() },
            _ = prune.tick() => {
                match store.prune_rollups(now_ms() - ROLLUP_RETENTION_MS).await {
                    Ok(n) => info!(rows = n, "pruned rollups older than 7 days"),
                    Err(e) => error!("pruning rollups: {e:#}"),
                }
                Effects::default()
            }
        };
        let reschedule = effects.reschedule;
        publish(&store, &files, &events, effects).await?;
        if reschedule {
            let (effects, dispatches) = registry.schedule(clock.now().wall);
            publish(&store, &files, &events, effects).await?;
            for dispatch in dispatches {
                dispatch
                    .permit
                    .send(protocol::CoordinatorMessage::AssignTask {
                        assignment: dispatch.assignment,
                    });
            }
        }
    }
}

async fn apply_jobs(store: &Store, files: &Files, effects: &Effects) -> anyhow::Result<()> {
    for write in &effects.logs {
        files.write_log(write).await?;
    }
    store.write_jobs(&effects.jobs).await
}

async fn publish(
    store: &Store,
    files: &Files,
    events: &broadcast::Sender<BrowserEvent>,
    effects: Effects,
) -> anyhow::Result<()> {
    apply_jobs(store, files, &effects).await?;
    apply(store, &effects.writes).await;
    for event in effects.events {
        let _ = events.send(event);
    }
    for change in effects.jobs.into_values() {
        let _ = events.send(BrowserEvent::JobUpserted { job: change.job });
        for task in change.tasks.into_values() {
            let _ = events.send(BrowserEvent::TaskUpserted { task });
        }
    }
    Ok(())
}

/// Applies every write, logging failures. True if all of them landed.
async fn apply(store: &Store, writes: &[Write]) -> bool {
    let mut all = true;
    for write in writes {
        if let Err(e) = store.apply(write).await {
            error!("writing {write:?}: {e:#}");
            all = false;
        }
    }
    all
}

/// Stores the host before it goes online, so nothing hears of a host whose
/// ownership is not on disk.
async fn hello_command(
    registry: &mut Registry,
    store: &Store,
    conn: ConnId,
    hello: Hello,
    agent: AgentTx,
    now: Now,
) -> (Result<(), HelloError>, Effects) {
    let (admission, mut effects) = match registry.admit(hello, now) {
        Ok(admitted) => admitted,
        Err(e) => return (Err(e), Effects::default()),
    };
    // A dead session this hello replaced is written first, so its last_seen
    // never lands after the new one's.
    apply(store, &std::mem::take(&mut effects.writes)).await;
    let host = admission.host().clone();
    if let Err(e) = store.apply(&Write::Host(host)).await {
        error!("storing host on hello: {e:#}");
        return (Err(HelloError::NotStored), effects);
    }
    effects.events.push(registry.join(admission, conn, agent));
    (Ok(()), effects)
}

async fn handle(
    registry: &mut Registry,
    store: &Store,
    files: &Files,
    events: &broadcast::Sender<BrowserEvent>,
    now: Now,
    command: Command,
) -> anyhow::Result<Effects> {
    let effects = match command {
        Command::Hello {
            conn,
            hello,
            agent,
            reply,
        } => {
            let (result, mut effects) =
                hello_command(registry, store, conn, hello, agent, now).await;
            effects.reschedule |= result.is_ok();
            let _ = reply.send(result);
            effects
        }
        Command::Telemetry { conn, sample } => registry.telemetry(conn, sample, now),
        Command::PausedChanged { conn, paused } => registry.paused_changed(conn, paused),
        Command::Disconnected { conn } => registry.disconnected(conn),
        Command::Hosts { reply } => {
            let _ = reply.send(registry.hosts());
            Effects::default()
        }
        Command::Pause {
            host_id,
            caller,
            paused,
            reply,
        } => {
            let _ = reply.send(registry.request_pause(host_id, &caller, paused));
            Effects::default()
        }
        Command::CreateJob { entry, reply } => match store.insert_job(&entry).await {
            Ok(()) => {
                let job = entry.job.clone();
                registry.insert_job(entry);
                let _ = reply.send(Ok(job.clone()));
                Effects {
                    events: vec![BrowserEvent::JobUpserted { job }],
                    reschedule: true,
                    ..Effects::default()
                }
            }
            Err(error) => {
                let _ = reply.send(Err(error));
                Effects::default()
            }
        },
        Command::CancelJob { id, caller, reply } => match store.job(id).await {
            Ok(Some(job)) if job.submitter == caller && job.finished_at.is_none() => {
                let effects = registry.cancel_job(&job, now.wall);
                if let Err(error) = publish(store, files, events, effects).await {
                    let _ = reply.send(Err(anyhow::anyhow!("{error:#}")));
                    return Err(error);
                }
                let _ = reply.send(Ok(CancelResult::Cancelled));
                Effects {
                    reschedule: true,
                    ..Effects::default()
                }
            }
            result => {
                let result = result.map(|job| match job {
                    None => CancelResult::UnknownJob,
                    Some(job) if job.submitter != caller => CancelResult::NotSubmitter,
                    Some(_) => CancelResult::Ended,
                });
                let _ = reply.send(result);
                Effects::default()
            }
        },
        Command::Task {
            conn,
            id,
            attempt,
            mut update,
        } => {
            if !registry.accepts(conn, id, attempt) {
                return Ok(Effects::default());
            }
            if let TaskUpdate::Finished(TaskOutcome::Succeeded { outputs }) = &update {
                let result = if registry.output_path_conflicts(id, outputs) {
                    Err("an earlier task already reported an output at the same path".into())
                } else {
                    files.check_outputs(outputs).await
                };
                if let Err(error) = result {
                    update = TaskUpdate::Finished(TaskOutcome::Failed { error });
                }
            }
            registry.report(conn, id, attempt, update, now)
        }
        Command::Subscribe { reply } => {
            let jobs = store.jobs(now.wall - JOB_HISTORY_MS).await?;
            let _ = reply.send((registry.snapshot(jobs), events.subscribe()));
            Effects::default()
        }
        Command::Shutdown { .. } => unreachable!("run handles shutdown"),
    };
    Ok(effects)
}

#[cfg(test)]
mod tests {
    use protocol::{CoordinatorMessage, Host, HostStatus};
    use tokio::sync::mpsc::{Receiver, channel};

    use super::*;
    use crate::{
        registry::{
            AGENT_QUEUE, Write,
            tests::{alice, bob, host_id, spec},
        },
        rollup::tests::sample,
    };

    /// A hub over a fresh database file, and that file's URL.
    async fn start(name: &str) -> (Hub, String) {
        let path =
            std::env::temp_dir().join(format!("hosting-gpu-hub-{name}-{}.db", std::process::id()));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
        let url = format!("sqlite://{}", path.display());
        let hub = Hub::start(
            Store::open(&url).await.unwrap(),
            Files::new(path.with_extension("data")),
        )
        .await
        .unwrap();
        (hub, url)
    }

    async fn hello(
        hub: &Hub,
        owner: UserLogin,
        id: HostId,
    ) -> (
        ConnId,
        Receiver<protocol::CoordinatorMessage>,
        Result<(), HelloError>,
    ) {
        let conn = hub.new_conn();
        let (tx, rx) = channel(AGENT_QUEUE);
        let hello = Hello {
            owner,
            host_id: id,
            spec: spec("box"),
            paused: false,
        };
        let result = hub.hello(conn, hello, tx).await;
        (conn, rx, result)
    }

    #[tokio::test]
    async fn startup_requeues_persisted_attempts_and_resets_their_logs() {
        use protocol::{JobStatus, TaskStatus};

        let temp = tempfile::tempdir().unwrap();
        let files = Files::new(temp.path().into());
        let store = Store::open("sqlite::memory:").await.unwrap();
        let now = now_ms();
        let mut entry = crate::registry::job_tests::entry("1-2", vec![], now);
        entry.job.status = JobStatus::Running;
        entry.job.frames_done = 1;
        for (task, status) in entry
            .tasks
            .iter_mut()
            .zip([TaskStatus::Assigned, TaskStatus::Running])
        {
            task.status = status;
            task.host = Some(host_id(2));
            task.gpu_index = Some(task.index);
            task.failed_on = vec![host_id(1)];
            task.attempt = 4;
            files
                .write_log(&crate::registry::LogWrite::Append(
                    task.id,
                    vec!["old".into()],
                ))
                .await
                .unwrap();
        }
        entry.tasks[1].frames_done = 1;
        entry.tasks[1].started_at = Some(now);
        store.insert_job(&entry).await.unwrap();

        let hub = Hub::start(store.clone(), files.clone()).await.unwrap();
        let detail = store.job_detail(entry.job.id).await.unwrap().unwrap();
        assert_eq!(
            (detail.job.status, detail.job.frames_done),
            (JobStatus::Queued, 0)
        );
        for task in detail.tasks {
            assert_eq!((task.status, task.attempt), (TaskStatus::Queued, 5));
            assert_eq!(task.failed_on, [host_id(1)]);
            assert_eq!(
                (task.host, task.gpu_index, task.started_at),
                (None, None, None)
            );
            assert!(
                tokio::fs::read(files.log_path(task.id))
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(hub.shutdown().await);
    }

    #[tokio::test]
    async fn snapshot_lists_recent_jobs_and_only_the_submitter_can_cancel() {
        let store = Store::open("sqlite::memory:").await.unwrap();
        let temp = tempfile::tempdir().unwrap();
        let hub = Hub::start(store.clone(), Files::new(temp.path().into()))
            .await
            .unwrap();
        let now = now_ms();
        for created_at in [now - JOB_HISTORY_MS - 60_000, now - 10, now] {
            hub.create_job(crate::registry::job_tests::entry("1", vec![], created_at))
                .await
                .unwrap();
        }
        let (BrowserEvent::Snapshot { jobs, .. }, _) = hub.subscribe().await else {
            panic!("expected a snapshot");
        };
        assert_eq!(
            jobs.iter().map(|job| job.created_at).collect::<Vec<_>>(),
            [now, now - 10]
        );
        let job = &jobs[0];
        assert!(matches!(
            hub.cancel_job(job.id, bob()).await.unwrap(),
            CancelResult::NotSubmitter
        ));
        assert!(matches!(
            hub.cancel_job(job.id, alice()).await.unwrap(),
            CancelResult::Cancelled
        ));
        assert!(matches!(
            hub.cancel_job(job.id, alice()).await.unwrap(),
            CancelResult::Ended
        ));
        assert_eq!(
            store.job_detail(job.id).await.unwrap().unwrap().job.status,
            protocol::JobStatus::Cancelled
        );
        assert!(hub.shutdown().await);
    }

    #[tokio::test]
    async fn hello_for_a_host_stored_under_another_owner_is_refused() {
        let (hub, _) = start("stored-owner").await;
        let bobs = Host {
            id: host_id(1),
            owner: bob(),
            spec: spec("bobs-box"),
            status: HostStatus::Idle,
            last_seen: 1,
        };
        hub.store.apply(&Write::Host(bobs)).await.unwrap();

        let (_, mut agent, result) = hello(&hub, alice(), host_id(1)).await;

        assert!(result.is_err());
        assert_eq!(agent.recv().await, None, "no Welcome, socket dropped");
        assert!(hub.hosts().await.is_empty());
        let stored = hub.store.hosts().await.unwrap();
        assert_eq!(
            (stored[0].owner.clone(), stored[0].spec.hostname.as_str()),
            (bob(), "bobs-box")
        );
    }

    #[tokio::test]
    async fn hello_that_cannot_be_stored_is_refused_before_anyone_hears_of_it() {
        let (hub, url) = start("store-fails").await;
        let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
        sqlx::query("ALTER TABLE hosts RENAME TO hosts_gone")
            .execute(&pool)
            .await
            .unwrap();
        let (_, mut browser) = hub.subscribe().await;

        let (_, mut agent, result) = hello(&hub, alice(), host_id(1)).await;

        assert!(result.is_err());
        assert_eq!(agent.recv().await, None, "no Welcome, socket dropped");
        assert!(hub.hosts().await.is_empty());
        assert!(browser.try_recv().is_err(), "no browser event");
    }

    #[tokio::test]
    async fn first_hello_is_stored_before_the_agent_is_welcomed() {
        let (hub, _) = start("stored-first").await;

        let (_, mut agent, result) = hello(&hub, alice(), host_id(1)).await;

        assert_eq!(result, Ok(()));
        assert_eq!(
            agent.recv().await,
            Some(CoordinatorMessage::Welcome { owner: alice() })
        );
        let stored = hub.store.hosts().await.unwrap();
        assert_eq!(
            (stored[0].id, stored[0].owner.clone()),
            (host_id(1), alice())
        );
    }

    #[tokio::test]
    async fn reconnecting_within_a_minute_keeps_the_whole_minute_of_history() {
        let (hub, _) = start("same-minute").await;
        // A recent minute, so the startup prune of old rollups leaves it alone.
        let minute = crate::rollup::minute_of(now_ms());
        let samples = [(80.0, 100), (50.0, 40), (20.0, 10)];
        for (n, (cpu, ram)) in samples.into_iter().enumerate() {
            let (conn, _agent, result) = hello(&hub, alice(), host_id(1)).await;
            result.unwrap();
            let at = minute + 1_000 * n as i64;
            hub.telemetry(conn, sample(at, cpu, ram, vec![])).await;
            hub.disconnected(conn).await;
        }
        hub.hosts().await;

        let history = hub.store.history(host_id(1), 0).await.unwrap();
        assert_eq!(
            history
                .iter()
                .map(|r| (r.minute, r.cpu_util_avg, r.ram_used_max))
                .collect::<Vec<_>>(),
            vec![(minute, 50.0, 100)]
        );
    }

    #[tokio::test]
    async fn shutdown_writes_the_open_minute_and_last_seen() {
        let (hub, url) = start("shutdown").await;
        let (conn, mut agent, result) = hello(&hub, alice(), host_id(1)).await;
        result.unwrap();
        let welcomed_at = hub.store.hosts().await.unwrap()[0].last_seen;
        tokio::time::sleep(Duration::from_millis(20)).await;
        let minute = crate::rollup::minute_of(now_ms());
        hub.telemetry(conn, sample(minute, 42.0, 7, vec![])).await;

        assert!(hub.shutdown().await);

        let reopened = Store::open(&url).await.unwrap();
        assert!(reopened.hosts().await.unwrap()[0].last_seen > welcomed_at);
        let history = reopened.history(host_id(1), 0).await.unwrap();
        assert_eq!(
            history
                .iter()
                .map(|r| (r.minute, r.cpu_util_avg))
                .collect::<Vec<_>>(),
            vec![(minute, 42.0)]
        );
        agent.recv().await;
        assert_eq!(agent.recv().await, None, "agent socket closed");
    }
}
