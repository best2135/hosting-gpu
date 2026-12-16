//! The one task that owns the `Registry`. Handlers reach it through `Hub`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use protocol::{
    AgentBuild, BrowserEvent, ChatMessage, EngineInstall, HostId, HostWithRecent, Job, JobId,
    JobSpec, JobStatus, OpenSandbox, Sandbox, SandboxId, SandboxList, SandboxOp, SandboxReply,
    Service, ServiceId, ServiceReport, TaskId, TaskOutcome, Telemetry, UnixMs, UserLogin,
};
use tokio::{
    sync::{broadcast, mpsc, oneshot},
    time::Instant,
};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{
    files::Files,
    jobs::{JOB_HISTORY_MS, RenderJob, TaskUpdate},
    registry::{
        AgentTx, ConnId, Effects, EngineChange, EngineResult, Hello, HelloError, HostRequestError,
        InboxResult, LogsResult, MonoMs, Now, Registry, SandboxResult, SessionUpstream, Write,
    },
    rollup::MINUTE_MS,
    sandboxes::{self, SandboxError},
    services::{ServiceChange, ServiceError, ServiceRecord},
    store::Store,
};

const ROLLUP_RETENTION_MS: UnixMs = 7 * 24 * 60 * MINUTE_MS;
/// Blender can take seconds to answer `--version` on the host. An agent that
/// predates engine changes never answers.
const ENGINE_CHANGE_TIMEOUT: Duration = Duration::from_secs(15);
/// `docker logs` answers quickly. An agent that predates services never does.
const SERVICE_LOGS_TIMEOUT: Duration = Duration::from_secs(10);
/// Starting a T3 Code thread can take minutes. An agent that predates the
/// inbox never answers.
const INBOX_TIMEOUT: Duration = Duration::from_secs(330);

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
    EnginesChanged {
        conn: ConnId,
        engines: Vec<EngineInstall>,
    },
    EngineResult {
        conn: ConnId,
        request_id: Uuid,
        result: EngineResult,
    },
    Disconnected {
        conn: ConnId,
    },
    AgentBuilds {
        builds: Vec<AgentBuild>,
    },
    AgentUpdating {
        conn: ConnId,
        sha256: String,
    },
    Hosts {
        reply: oneshot::Sender<Vec<HostWithRecent>>,
    },
    Pause {
        host_id: HostId,
        caller: UserLogin,
        paused: bool,
        reply: oneshot::Sender<Result<(), HostRequestError>>,
    },
    ChangeEngines {
        host_id: HostId,
        caller: UserLogin,
        change: EngineChange,
        reply: oneshot::Sender<Result<oneshot::Receiver<EngineResult>, HostRequestError>>,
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
    SessionUpstream {
        id: TaskId,
        reply: oneshot::Sender<Option<SessionUpstream>>,
    },
    SwarmUpstreams {
        job: JobId,
        reply: oneshot::Sender<Vec<(TaskId, SessionUpstream)>>,
    },
    Subscribe {
        reply: oneshot::Sender<(BrowserEvent, broadcast::Receiver<BrowserEvent>)>,
    },
    Services {
        reply: oneshot::Sender<Vec<Service>>,
    },
    ChangeService {
        caller: UserLogin,
        change: ServiceChange,
        reply: oneshot::Sender<Result<Option<Service>, ServiceError>>,
    },
    ServiceReports {
        conn: ConnId,
        reports: Vec<ServiceReport>,
    },
    ServiceLogs {
        id: ServiceId,
        tail: u32,
        reply: oneshot::Sender<Result<oneshot::Receiver<LogsResult>, HostRequestError>>,
    },
    ServiceLogsResult {
        conn: ConnId,
        request_id: Uuid,
        result: LogsResult,
    },
    Sandboxes {
        caller: UserLogin,
        reply: oneshot::Sender<SandboxList>,
    },
    OpenSandbox {
        caller: UserLogin,
        request: OpenSandbox,
        reply: oneshot::Sender<Result<(Sandbox, SandboxAnswer), SandboxError>>,
    },
    SandboxOp {
        caller: UserLogin,
        id: SandboxId,
        op: SandboxOp,
        reply: oneshot::Sender<Result<SandboxAnswer, SandboxError>>,
    },
    CloseSandbox {
        caller: Option<UserLogin>,
        id: SandboxId,
        reply: oneshot::Sender<Result<Option<SandboxAnswer>, SandboxError>>,
    },
    SetSandboxesEnabled {
        caller: UserLogin,
        host: HostId,
        enabled: bool,
        reply: oneshot::Sender<Result<(), SandboxError>>,
    },
    SandboxResult {
        conn: ConnId,
        request_id: Uuid,
        result: SandboxResult,
    },
    DeliverInbox {
        recipient: UserLogin,
        messages: Vec<ChatMessage>,
        tried: Vec<HostId>,
        reply: oneshot::Sender<Result<(HostId, oneshot::Receiver<InboxResult>), HostRequestError>>,
    },
    InboxResult {
        conn: ConnId,
        request_id: Uuid,
        result: InboxResult,
    },
    Shutdown {
        reply: oneshot::Sender<bool>,
    },
}

type SandboxAnswer = oneshot::Receiver<SandboxResult>;

/// Why a sandbox call failed: the coordinator refused it, or its agent did.
#[derive(Debug)]
pub enum SandboxCallError {
    Rejected(SandboxError),
    Agent(AgentRequestError),
}

#[derive(Debug, PartialEq)]
pub enum AgentRequestError {
    Host(HostRequestError),
    /// The agent checked the request and refused it, saying why.
    Refused(String),
    /// The host went offline before its agent answered.
    WentOffline,
    /// The agent did not answer within `ENGINE_CHANGE_TIMEOUT`.
    NoAnswer,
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
    #[cfg(test)]
    pub async fn start(store: Store, files: Files) -> anyhow::Result<Hub> {
        Self::start_with(store, files, Duration::from_secs(24 * 3600)).await
    }

    pub async fn start_with(
        store: Store,
        files: Files,
        sandbox_idle: Duration,
    ) -> anyhow::Result<Hub> {
        let mut registry = Registry::load(store.hosts().await?);
        registry.load_services(store.services().await?);
        let (sandbox_records, sandboxes_off) = store.sandboxes().await?;
        registry.load_sandboxes(sandbox_records, sandboxes_off);
        let recovery = registry.recover_jobs(store.unfinished_jobs().await?, now_ms());
        apply_jobs(&store, &files, &recovery).await?;
        let (commands, rx) = mpsc::channel(1024);
        let runner_store = store.clone();
        tokio::spawn(async move {
            if let Err(e) = run(registry, runner_store, files, sandbox_idle, rx).await {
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

    pub async fn engines_changed(&self, conn: ConnId, engines: Vec<EngineInstall>) {
        self.send(Command::EnginesChanged { conn, engines }).await
    }

    pub async fn engine_result(&self, conn: ConnId, request_id: Uuid, result: EngineResult) {
        self.send(Command::EngineResult {
            conn,
            request_id,
            result,
        })
        .await
    }

    /// Asks the agent of a host `caller` owns to change its engines, and
    /// waits for its answer.
    pub async fn change_engines(
        &self,
        host_id: HostId,
        caller: UserLogin,
        change: EngineChange,
    ) -> Result<EngineInstall, AgentRequestError> {
        let answer = self
            .ask(|reply| Command::ChangeEngines {
                host_id,
                caller,
                change,
                reply,
            })
            .await
            .map_err(AgentRequestError::Host)?;
        agent_answer(answer, ENGINE_CHANGE_TIMEOUT).await
    }

    pub async fn disconnected(&self, conn: ConnId) {
        self.send(Command::Disconnected { conn }).await
    }

    /// The agent builds `--agent-dir` serves now.
    pub async fn agent_builds(&self, builds: Vec<AgentBuild>) {
        self.send(Command::AgentBuilds { builds }).await
    }

    pub async fn agent_updating(&self, conn: ConnId, sha256: String) {
        self.send(Command::AgentUpdating { conn, sha256 }).await
    }

    pub async fn hosts(&self) -> Vec<HostWithRecent> {
        self.ask(|reply| Command::Hosts { reply }).await
    }

    pub async fn pause(
        &self,
        host_id: HostId,
        caller: UserLogin,
        paused: bool,
    ) -> Result<(), HostRequestError> {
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

    pub async fn session_upstream(&self, id: TaskId) -> Option<SessionUpstream> {
        self.ask(|reply| Command::SessionUpstream { id, reply })
            .await
    }

    pub async fn swarm_upstreams(&self, job: JobId) -> Vec<(TaskId, SessionUpstream)> {
        self.ask(|reply| Command::SwarmUpstreams { job, reply })
            .await
    }

    pub async fn services(&self) -> Vec<Service> {
        self.ask(|reply| Command::Services { reply }).await
    }

    /// Stores the change, then tells the agents it concerns. `None` after a delete.
    pub async fn change_service(
        &self,
        caller: UserLogin,
        change: ServiceChange,
    ) -> Result<Option<Service>, ServiceError> {
        self.ask(|reply| Command::ChangeService {
            caller,
            change,
            reply,
        })
        .await
    }

    pub async fn service_reports(&self, conn: ConnId, reports: Vec<ServiceReport>) {
        self.send(Command::ServiceReports { conn, reports }).await
    }

    /// The last `tail` lines of a service's output, from its host's agent.
    pub async fn service_logs(
        &self,
        id: ServiceId,
        tail: u32,
    ) -> Result<Vec<String>, AgentRequestError> {
        let answer = self
            .ask(|reply| Command::ServiceLogs { id, tail, reply })
            .await
            .map_err(AgentRequestError::Host)?;
        agent_answer(answer, SERVICE_LOGS_TIMEOUT).await
    }

    pub async fn service_logs_result(&self, conn: ConnId, request_id: Uuid, result: LogsResult) {
        self.send(Command::ServiceLogsResult {
            conn,
            request_id,
            result,
        })
        .await
    }

    pub async fn sandboxes(&self, caller: UserLogin) -> SandboxList {
        self.ask(|reply| Command::Sandboxes { caller, reply }).await
    }

    /// Stores the sandbox, then waits for its host to create the container.
    /// A sandbox whose container could not be created is closed again.
    pub async fn open_sandbox(
        &self,
        caller: UserLogin,
        request: OpenSandbox,
    ) -> Result<Sandbox, SandboxCallError> {
        let (sandbox, answer) = self
            .ask(|reply| Command::OpenSandbox {
                caller,
                request,
                reply,
            })
            .await
            .map_err(SandboxCallError::Rejected)?;
        let op = SandboxOp::Create {
            spec: sandbox.spec.clone(),
        };
        match agent_answer(answer, sandboxes::answer_timeout(&op)).await {
            Ok(_) => Ok(sandbox),
            Err(error) => {
                if let Err(e) = self.close_sandbox(None, sandbox.id).await {
                    warn!(sandbox = %sandbox.id.0, "closing a sandbox that failed to open: {e:?}");
                }
                Err(SandboxCallError::Agent(error))
            }
        }
    }

    pub async fn sandbox_op(
        &self,
        caller: UserLogin,
        id: SandboxId,
        op: SandboxOp,
    ) -> Result<SandboxReply, SandboxCallError> {
        sandboxes::check_work_op(&op)
            .map_err(|reason| SandboxCallError::Rejected(SandboxError::Invalid(reason)))?;
        let wait = sandboxes::answer_timeout(&op);
        let answer = self
            .ask(|reply| Command::SandboxOp {
                caller,
                id,
                op,
                reply,
            })
            .await
            .map_err(SandboxCallError::Rejected)?;
        agent_answer(answer, wait)
            .await
            .map_err(SandboxCallError::Agent)
    }

    /// True once the host removed the container and volume; false when it is
    /// offline and removes them on its return.
    pub async fn close_sandbox(
        &self,
        caller: Option<UserLogin>,
        id: SandboxId,
    ) -> Result<bool, SandboxCallError> {
        let answer = self
            .ask(|reply| Command::CloseSandbox { caller, id, reply })
            .await
            .map_err(SandboxCallError::Rejected)?;
        let Some(answer) = answer else {
            return Ok(false);
        };
        agent_answer(answer, sandboxes::answer_timeout(&SandboxOp::Remove))
            .await
            .map(|_| true)
            .map_err(SandboxCallError::Agent)
    }

    pub async fn set_sandboxes_enabled(
        &self,
        caller: UserLogin,
        host: HostId,
        enabled: bool,
    ) -> Result<(), SandboxError> {
        self.ask(|reply| Command::SetSandboxesEnabled {
            caller,
            host,
            enabled,
            reply,
        })
        .await
    }

    pub async fn sandbox_result(&self, conn: ConnId, request_id: Uuid, result: SandboxResult) {
        self.send(Command::SandboxResult {
            conn,
            request_id,
            result,
        })
        .await
    }

    /// Hands `messages` to the T3 Code inbox of `recipient`, trying each of
    /// their eligible online hosts in preference order until one accepts them.
    pub async fn deliver_inbox(
        &self,
        recipient: UserLogin,
        messages: Vec<ChatMessage>,
    ) -> Result<(), AgentRequestError> {
        let mut tried = Vec::new();
        let mut last_error: Option<AgentRequestError> = None;
        loop {
            let (host_id, answer) = match self
                .ask(|reply| Command::DeliverInbox {
                    recipient: recipient.clone(),
                    messages: messages.clone(),
                    tried: tried.clone(),
                    reply,
                })
                .await
            {
                Ok(pair) => pair,
                Err(HostRequestError::Offline) => {
                    return Err(last_error.unwrap_or(AgentRequestError::Host(
                        HostRequestError::Offline,
                    )));
                }
                Err(error) => return Err(AgentRequestError::Host(error)),
            };
            tried.push(host_id);
            match agent_answer(answer, INBOX_TIMEOUT).await {
                Ok(()) => return Ok(()),
                Err(error) => {
                    warn!(
                        recipient = recipient.0,
                        host = %host_id.0,
                        ?error,
                        "inbox delivery attempt failed; trying next host if any"
                    );
                    last_error = Some(error);
                }
            }
        }
    }

    pub async fn inbox_result(&self, conn: ConnId, request_id: Uuid, result: InboxResult) {
        self.send(Command::InboxResult {
            conn,
            request_id,
            result,
        })
        .await
    }

    /// A `Snapshot` and a receiver for every event after it.
    pub async fn subscribe(&self) -> (BrowserEvent, broadcast::Receiver<BrowserEvent>) {
        self.ask(|reply| Command::Subscribe { reply }).await
    }
}

async fn agent_answer<T>(
    answer: oneshot::Receiver<Result<T, String>>,
    wait: Duration,
) -> Result<T, AgentRequestError> {
    match tokio::time::timeout(wait, answer).await {
        Ok(Ok(result)) => result.map_err(AgentRequestError::Refused),
        Ok(Err(_)) => Err(AgentRequestError::WentOffline),
        Err(_) => Err(AgentRequestError::NoAnswer),
    }
}

async fn run(
    mut registry: Registry,
    store: Store,
    files: Files,
    sandbox_idle: Duration,
    mut commands: mpsc::Receiver<Command>,
) -> anyhow::Result<()> {
    let clock = Clock(Instant::now());
    let (events, _) = broadcast::channel(256);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut reconcile = tokio::time::interval(Duration::from_secs(10));
    let mut prune = tokio::time::interval(Duration::from_secs(3600));
    let mut reclaim = tokio::time::interval(Duration::from_secs(60));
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
                Some(command) => handle(&mut registry, &store, &files, &events, sandbox_idle, clock.now(), command).await?,
                None => return Ok(()),
            },
            _ = tick.tick() => registry.tick(clock.now()),
            _ = reconcile.tick() => Effects { reschedule: true, ..Effects::default() },
            _ = reclaim.tick() => {
                for id in registry.idle_sandboxes(now_ms(), sandbox_idle) {
                    info!(sandbox = %id.0, "closing a sandbox nobody used for {sandbox_idle:?}");
                    if let Err(e) = close_sandbox(&mut registry, &store, None, id).await {
                        error!(sandbox = %id.0, "reclaiming an idle sandbox: {e:?}");
                    }
                }
                Effects::default()
            }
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
        let job = change.job;
        let _ = events.send(BrowserEvent::JobUpserted { job: job.clone() });
        let video_settings = match &job.spec {
            JobSpec::Blender {
                encode_video: true,
                video_fps,
                video_crf,
                ..
            }
            | JobSpec::Unreal {
                encode_video: true,
                video_fps,
                video_crf,
                ..
            } => Some((video_fps.unwrap_or(24), video_crf.unwrap_or(18))),
            _ => None,
        };
        if job.status == JobStatus::Succeeded
            && let Some((fps, crf)) = video_settings
        {
            // Encoding can take longer than a host's heartbeat timeout.
            tokio::spawn(encode_video(
                store.clone(),
                files.clone(),
                events.clone(),
                job,
                fps,
                crf,
            ));
        }
        for task in change.tasks.into_values() {
            let _ = events.send(BrowserEvent::TaskUpserted { task });
        }
    }
    Ok(())
}

async fn encode_video(
    store: Store,
    files: Files,
    events: broadcast::Sender<BrowserEvent>,
    job: Job,
    fps: u32,
    crf: u8,
) {
    let result = async {
        let outputs = store.outputs(job.id).await?.expect("persisted job");
        let video = files.encode_video(outputs, fps, crf).await?;
        store.attach_artifact(&video).await
    }
    .await;
    match result {
        Ok(()) => {
            let _ = events.send(BrowserEvent::JobUpserted { job });
        }
        Err(error) => warn!(job_id = %job.id.0, "could not encode job video: {error:#}"),
    }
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
    let id = host.id;
    if let Err(e) = store.apply(&Write::Host(host)).await {
        error!("storing host on hello: {e:#}");
        return (Err(HelloError::NotStored), effects);
    }
    effects.events.push(registry.join(admission, conn, agent));
    effects.events.extend(registry.service_events(id));
    (Ok(()), effects)
}

async fn change_service(
    registry: &mut Registry,
    store: &Store,
    caller: UserLogin,
    change: ServiceChange,
    now: UnixMs,
) -> Result<(Option<Service>, Effects), ServiceError> {
    let existing = |registry: &Registry, id| {
        let record: ServiceRecord = registry
            .service(id)
            .cloned()
            .ok_or(ServiceError::NotFound)?;
        let host_owner = registry.host_info(record.host).map(|(owner, _)| owner);
        if record.owner == caller || host_owner == Some(&caller) {
            Ok(record)
        } else {
            Err(ServiceError::Forbidden)
        }
    };
    let next = match change {
        ServiceChange::Create(request) => {
            ServiceRecord::new(request, caller.clone(), now).map_err(ServiceError::Invalid)?
        }
        ServiceChange::Redeploy(id, request) => existing(registry, id)?
            .redeploy(request, now)
            .map_err(ServiceError::Invalid)?,
        ServiceChange::Act(id, action) => existing(registry, id)?.act(action, now),
        ServiceChange::Delete(id) => {
            existing(registry, id)?;
            store
                .delete_service(id)
                .await
                .map_err(ServiceError::Internal)?;
            return Ok((None, registry.remove_service(id)));
        }
    };
    let (_, host) = registry
        .host_info(next.host)
        .ok_or_else(|| ServiceError::Invalid("unknown host".into()))?;
    next.check_host(host).map_err(ServiceError::Invalid)?;
    store
        .put_service(&next)
        .await
        .map_err(ServiceError::Internal)?;
    let view = registry.service_view(&next);
    Ok((Some(view), registry.put_service(next)))
}

async fn close_sandbox(
    registry: &mut Registry,
    store: &Store,
    caller: Option<&UserLogin>,
    id: SandboxId,
) -> Result<Option<SandboxAnswer>, SandboxError> {
    let answer = registry.close_sandbox(caller, id)?;
    store
        .delete_sandbox(id)
        .await
        .map_err(SandboxError::Internal)?;
    Ok(answer)
}

async fn sandbox_command(
    registry: &mut Registry,
    store: &Store,
    sandbox_idle: Duration,
    now: UnixMs,
    command: Command,
) {
    match command {
        Command::Sandboxes { caller, reply } => {
            let _ = reply.send(registry.sandbox_list(&caller, sandbox_idle));
        }
        Command::OpenSandbox {
            caller,
            request,
            reply,
        } => {
            let opened = async {
                let record = registry.new_sandbox(request, caller, now)?;
                store
                    .put_sandbox(&record)
                    .await
                    .map_err(SandboxError::Internal)?;
                match registry.insert_sandbox(record.clone()) {
                    Ok(answer) => Ok((record.view(sandbox_idle), answer)),
                    Err(error) => {
                        if let Err(e) = store.delete_sandbox(record.id).await {
                            error!("forgetting a sandbox that could not be sent: {e:#}");
                        }
                        Err(error)
                    }
                }
            };
            let _ = reply.send(opened.await);
        }
        Command::SandboxOp {
            caller,
            id,
            op,
            reply,
        } => {
            let sent = registry.sandbox_op(&caller, id, op, now);
            if let Ok((_, record)) = &sent
                && let Err(e) = store.put_sandbox(record).await
            {
                warn!(sandbox = %id.0, "saving when a sandbox was last used: {e:#}");
            }
            let _ = reply.send(sent.map(|(answer, _)| answer));
        }
        Command::CloseSandbox { caller, id, reply } => {
            let _ = reply.send(close_sandbox(registry, store, caller.as_ref(), id).await);
        }
        Command::SetSandboxesEnabled {
            caller,
            host,
            enabled,
            reply,
        } => {
            let result = match registry.set_sandboxes_enabled(&caller, host, enabled) {
                Ok(()) => store
                    .set_sandboxes_enabled(host, enabled)
                    .await
                    .map_err(SandboxError::Internal),
                Err(error) => Err(error),
            };
            let _ = reply.send(result);
        }
        Command::SandboxResult {
            conn,
            request_id,
            result,
        } => registry.sandbox_result(conn, request_id, result),
        _ => unreachable!("only sandbox commands"),
    }
}

async fn handle(
    registry: &mut Registry,
    store: &Store,
    files: &Files,
    events: &broadcast::Sender<BrowserEvent>,
    sandbox_idle: Duration,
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
        Command::EnginesChanged { conn, engines } => registry.engines_changed(conn, engines),
        Command::EngineResult {
            conn,
            request_id,
            result,
        } => {
            registry.engine_result(conn, request_id, result);
            Effects::default()
        }
        Command::ChangeEngines {
            host_id,
            caller,
            change,
            reply,
        } => {
            let _ = reply.send(registry.request_engine_change(host_id, &caller, change));
            Effects::default()
        }
        Command::Disconnected { conn } => registry.disconnected(conn),
        Command::AgentBuilds { builds } => registry.set_agent_builds(builds),
        Command::AgentUpdating { conn, sha256 } => registry.agent_updating(conn, sha256),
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
        Command::SessionUpstream { id, reply } => {
            let _ = reply.send(registry.session_upstream(id));
            Effects::default()
        }
        Command::SwarmUpstreams { job, reply } => {
            let _ = reply.send(registry.swarm_upstreams(job));
            Effects::default()
        }
        Command::Subscribe { reply } => {
            let jobs = store.jobs(now.wall - JOB_HISTORY_MS).await?;
            let _ = reply.send((registry.snapshot(jobs), events.subscribe()));
            Effects::default()
        }
        Command::Services { reply } => {
            let _ = reply.send(registry.services());
            Effects::default()
        }
        Command::ChangeService {
            caller,
            change,
            reply,
        } => match change_service(registry, store, caller, change, now.wall).await {
            Ok((service, effects)) => {
                let _ = reply.send(Ok(service));
                effects
            }
            Err(error) => {
                let _ = reply.send(Err(error));
                Effects::default()
            }
        },
        Command::ServiceReports { conn, reports } => registry.service_reports(conn, reports),
        Command::ServiceLogs { id, tail, reply } => {
            let _ = reply.send(registry.request_service_logs(id, tail));
            Effects::default()
        }
        Command::ServiceLogsResult {
            conn,
            request_id,
            result,
        } => {
            registry.service_logs_result(conn, request_id, result);
            Effects::default()
        }
        command @ (Command::Sandboxes { .. }
        | Command::OpenSandbox { .. }
        | Command::SandboxOp { .. }
        | Command::CloseSandbox { .. }
        | Command::SetSandboxesEnabled { .. }
        | Command::SandboxResult { .. }) => {
            sandbox_command(registry, store, sandbox_idle, now.wall, command).await;
            Effects::default()
        }
        Command::DeliverInbox {
            recipient,
            messages,
            tried,
            reply,
        } => {
            let _ = reply.send(registry.request_inbox_delivery(&recipient, messages, &tried));
            Effects::default()
        }
        Command::InboxResult {
            conn,
            request_id,
            result,
        } => {
            registry.inbox_result(conn, request_id, result);
            Effects::default()
        }
        Command::Shutdown { .. } => unreachable!("run handles shutdown"),
    };
    Ok(effects)
}

#[cfg(test)]
pub(crate) mod tests {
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
    pub(crate) async fn start(name: &str) -> (Hub, String) {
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

    pub(crate) async fn hello(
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
            peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
        };
        let result = hub.hello(conn, hello, tx).await;
        (conn, rx, result)
    }

    #[tokio::test]
    async fn engine_changes_reach_the_owners_agent_and_wait_for_its_answer() {
        use protocol::{Engine, EngineSource};

        let (hub, _) = start("engines").await;
        let (conn, mut agent, result) = hello(&hub, alice(), host_id(1)).await;
        result.unwrap();
        assert!(matches!(
            agent.recv().await,
            Some(CoordinatorMessage::Welcome { .. })
        ));
        let add = EngineChange::Add {
            engine: Engine::Unity,
            path: "/opt/unity/6000.0.1f1".into(),
            version: Some("6000.0.1f2".into()),
        };
        let change = |caller: UserLogin, change: EngineChange| {
            let hub = hub.clone();
            tokio::spawn(async move { hub.change_engines(host_id(1), caller, change).await })
        };

        assert_eq!(
            change(bob(), add.clone()).await.unwrap(),
            Err(AgentRequestError::Host(HostRequestError::NotOwner))
        );
        assert_eq!(
            hub.change_engines(host_id(2), alice(), add.clone()).await,
            Err(AgentRequestError::Host(HostRequestError::UnknownHost))
        );

        let added = change(alice(), add.clone());
        let Some(CoordinatorMessage::AddEngine { request_id, version, .. }) = agent.recv().await else {
            panic!("expected AddEngine");
        };
        assert_eq!(version.as_deref(), Some("6000.0.1f2"));
        let install = EngineInstall {
            engine: Engine::Unity,
            version: "6000.0.1f2".into(),
            path: "/opt/unity/6000.0.1f1/Editor/Unity".into(),
            source: EngineSource::Custom,
        };
        hub.engines_changed(conn, vec![install.clone()]).await;
        hub.engine_result(conn, request_id, Ok(install.clone()))
            .await;
        assert_eq!(added.await.unwrap(), Ok(install.clone()));
        let hosts = hub.hosts().await;
        assert_eq!(hosts[0].host.spec.engines, std::slice::from_ref(&install));
        assert_eq!(
            hub.store.hosts().await.unwrap()[0].spec.engines,
            [install],
            "the new list is stored for when the host is offline"
        );

        let removed = change(
            alice(),
            EngineChange::Remove {
                path: "/usr/bin/blender".into(),
            },
        );
        let Some(CoordinatorMessage::RemoveEngine { request_id, .. }) = agent.recv().await else {
            panic!("expected RemoveEngine");
        };
        hub.engine_result(conn, request_id, Err("found automatically".into()))
            .await;
        assert_eq!(
            removed.await.unwrap(),
            Err(AgentRequestError::Refused("found automatically".into()))
        );

        let interrupted = change(alice(), add.clone());
        assert!(matches!(
            agent.recv().await,
            Some(CoordinatorMessage::AddEngine { .. })
        ));
        hub.disconnected(conn).await;
        assert_eq!(
            interrupted.await.unwrap(),
            Err(AgentRequestError::WentOffline)
        );
        assert_eq!(
            hub.change_engines(host_id(1), alice(), add).await,
            Err(AgentRequestError::Host(HostRequestError::Offline))
        );
        assert!(hub.shutdown().await);
    }

    #[tokio::test]
    async fn an_agent_that_never_answers_an_engine_change_times_out() {
        let (_unanswered, answer) = oneshot::channel::<EngineResult>();
        assert_eq!(
            agent_answer(answer, Duration::from_millis(50)).await,
            Err(AgentRequestError::NoAnswer)
        );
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
            assert_eq!((task.status, task.attempt), (TaskStatus::Queued, 4));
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

    async fn start_video_job(
        hub: &Hub,
        frames: &str,
    ) -> (ConnId, Receiver<CoordinatorMessage>, Job) {
        use protocol::{Engine, EngineInstall, GpuSpec, GpuVendor};

        let mut spec = spec("render host");
        spec.engines.push(EngineInstall {
            engine: Engine::Blender,
            version: "5.0".into(),
            path: "blender".into(),
            source: Default::default(),
        });
        spec.gpus = (0..2)
            .map(|index| GpuSpec {
                index,
                uuid: format!("gpu-{index}"),
                name: "GPU".into(),
                vendor: GpuVendor::Nvidia,
                vram_bytes: 16,
                driver_version: "1".into(),
                cuda_version: None,
                power_limit_w: None,
            })
            .collect();
        let conn = hub.new_conn();
        let (tx, mut rx) = channel(AGENT_QUEUE);
        hub.hello(
            conn,
            Hello {
                owner: alice(),
                host_id: host_id(1),
                spec,
                paused: false,
                peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
            },
            tx,
        )
        .await
        .unwrap();
        assert!(matches!(
            rx.recv().await,
            Some(CoordinatorMessage::Welcome { .. })
        ));
        let mut entry = crate::registry::job_tests::entry(frames, vec![], now_ms());
        let JobSpec::Blender {
            encode_video,
            video_fps,
            video_crf,
            ..
        } = &mut entry.job.spec
        else {
            panic!("expected Blender spec");
        };
        *encode_video = true;
        *video_fps = Some(60);
        *video_crf = Some(14);
        let job = hub.create_job(entry).await.unwrap();
        (conn, rx, job)
    }

    async fn recv_assignment(agent: &mut Receiver<CoordinatorMessage>) -> protocol::TaskAssignment {
        let message = tokio::time::timeout(Duration::from_secs(5), agent.recv())
            .await
            .unwrap();
        let Some(CoordinatorMessage::AssignTask { assignment }) = message else {
            panic!("expected an assignment, got {message:?}");
        };
        assignment
    }

    #[tokio::test]
    async fn snapshot_shows_assigned_and_running_tasks_and_no_frames_is_nonfatal() {
        use protocol::TaskStatus;

        let temp = tempfile::tempdir().unwrap();
        let store = Store::open("sqlite::memory:").await.unwrap();
        let hub = Hub::start(store.clone(), Files::new(temp.path().join("data")))
            .await
            .unwrap();
        let (conn, mut agent, job) = start_video_job(&hub, "1-3").await;
        let first = recv_assignment(&mut agent).await;
        let second = recv_assignment(&mut agent).await;
        hub.task(conn, first.task_id, first.attempt, TaskUpdate::Started)
            .await;

        let (
            BrowserEvent::Snapshot {
                hosts,
                jobs,
                active_tasks,
                ..
            },
            _,
        ) = hub.subscribe().await
        else {
            panic!("expected snapshot");
        };
        assert_eq!(hosts[0].host.status, HostStatus::Busy);
        assert_eq!(jobs[0].id, job.id);
        assert_eq!(active_tasks.len(), 2);
        assert!(
            active_tasks
                .iter()
                .any(|task| task.id == first.task_id && task.status == TaskStatus::Running)
        );
        assert!(
            active_tasks
                .iter()
                .any(|task| task.id == second.task_id && task.status == TaskStatus::Assigned)
        );

        for assignment in [first, second] {
            hub.task(
                conn,
                assignment.task_id,
                assignment.attempt,
                TaskUpdate::Finished(TaskOutcome::Succeeded { outputs: vec![] }),
            )
            .await;
        }
        let third = recv_assignment(&mut agent).await;
        hub.task(
            conn,
            third.task_id,
            third.attempt,
            TaskUpdate::Finished(TaskOutcome::Succeeded { outputs: vec![] }),
        )
        .await;

        let (
            BrowserEvent::Snapshot {
                hosts,
                jobs,
                active_tasks,
                ..
            },
            _,
        ) = hub.subscribe().await
        else {
            panic!("expected snapshot");
        };
        assert_eq!(hosts[0].host.status, HostStatus::Idle);
        assert!(active_tasks.is_empty());
        assert_eq!(
            (jobs[0].status, jobs[0].tasks_succeeded),
            (JobStatus::Succeeded, 3)
        );
        assert!(store.outputs(job.id).await.unwrap().unwrap().is_empty());
        assert!(hub.shutdown().await);
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg with libx264 and ffprobe"]
    async fn completed_blender_job_persists_a_sorted_video_artifact() {
        use axum::{
            body::Body,
            extract::{Path, State},
        };
        use protocol::{BlobHash, OutputFile, TaskPayload};
        use sha2::{Digest, Sha256};
        use tokio::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let files = Files::new(temp.path().join("data-'files"));
        let store = Store::open("sqlite::memory:").await.unwrap();
        let hub = Hub::start(store.clone(), files.clone()).await.unwrap();
        let (_, mut events) = hub.subscribe().await;
        let (conn, mut agent, job) = start_video_job(&hub, "1-2").await;
        let first = recv_assignment(&mut agent).await;
        let second = recv_assignment(&mut agent).await;

        for assignment in [second, first] {
            let TaskPayload::Blender { frames, .. } = assignment.payload else {
                panic!("expected a Blender task");
            };
            let frame = frames[0];
            let (color, name) = if frame == 1 {
                ("red", "z.png")
            } else {
                ("blue", "a.JPEG")
            };
            let path = temp.path().join(name);
            let result = Command::new("ffmpeg")
                .args([
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color={color}:s=16x16"),
                    "-frames:v",
                    "1",
                    "-threads",
                    "1",
                ])
                .arg(&path)
                .output()
                .await
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let bytes = tokio::fs::read(path).await.unwrap();
            let hash = BlobHash(hex::encode(Sha256::digest(&bytes)));
            let size_bytes = bytes.len() as u64;
            crate::files::put_blob(State(files.clone()), Path(hash.clone()), Body::from(bytes))
                .await
                .unwrap();
            let outputs = vec![OutputFile {
                rel_path: name.into(),
                frame: Some(frame),
                hash,
                size_bytes,
            }];
            hub.task(
                conn,
                assignment.task_id,
                assignment.attempt,
                TaskUpdate::Finished(TaskOutcome::Succeeded { outputs }),
            )
            .await;
        }

        tokio::time::timeout(Duration::from_secs(10), async {
            let mut succeeded_events = 0;
            while succeeded_events < 2 {
                if let BrowserEvent::JobUpserted { job: updated } = events.recv().await.unwrap()
                    && updated.id == job.id
                    && updated.status == JobStatus::Succeeded
                {
                    succeeded_events += 1;
                }
            }
        })
        .await
        .unwrap();

        let artifacts = store.outputs(job.id).await.unwrap().unwrap();
        assert_eq!(artifacts.len(), 3);
        let video = artifacts
            .iter()
            .find(|artifact| artifact.rel_path == "output.mp4")
            .unwrap();
        assert_eq!(video.frame, None);
        let path = files.blob_path(&video.hash).unwrap();
        let bytes = tokio::fs::read(&path).await.unwrap();
        assert_eq!(video.size_bytes, bytes.len() as u64);
        assert_eq!(video.hash.0, hex::encode(Sha256::digest(&bytes)));
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,pix_fmt,r_frame_rate,nb_frames",
                "-of",
                "json",
            ])
            .arg(&path)
            .output()
            .await
            .unwrap();
        assert!(probe.status.success());
        let metadata: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        assert_eq!(
            metadata["streams"][0],
            serde_json::json!({
                "codec_name": "h264", "pix_fmt": "yuv420p", "r_frame_rate": "60/1", "nb_frames": "2"
            })
        );
        let decoded = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-i"])
            .arg(path)
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-threads", "1", "-"])
            .output()
            .await
            .unwrap();
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        let frame_bytes = 16 * 16 * 3;
        assert_eq!(decoded.stdout.len(), 2 * frame_bytes);
        assert!(decoded.stdout[0] > 200);
        assert!(decoded.stdout[frame_bytes + 2] > 200);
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
            update: Default::default(),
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
