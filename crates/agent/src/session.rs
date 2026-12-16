//! The connection to the coordinator: hello, telemetry every second, and task
//! dispatch with same-job GPU sharing.

use std::{collections::HashMap, path::PathBuf, time::Duration};

use anyhow::Context;
use futures_util::stream::FuturesUnordered;
use futures_util::{SinkExt, StreamExt};
use protocol::{
    AgentMessage, CoordinatorMessage, EngineInstall, HostCapabilities, HostId, JobId,
    MAX_MESSAGE_BYTES, TaskAssignment, TaskId, TaskOutcome, TaskPayload, UserLogin,
};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{self, Message, protocol::WebSocketConfig},
};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::{
    blobs::BlobStore,
    engines::{self, EngineSet},
    hardware::{Hardware, Probe, detect_capabilities},
    inbox::Inbox,
    runner::{self, CancelReason, RunnerEnv, TaskEvent},
    sandboxes,
    services::Services,
    state::StateDir,
    update::Updater,
};

const MIN_BACKOFF: Duration = Duration::from_secs(1);
/// The coordinator refuses a second session until the old one has been silent
/// for 10 s, so retrying every 2 s lands within about 12 s of its last sample.
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const PROBE_REFRESH: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WELCOME_TIMEOUT: Duration = Duration::from_secs(5);
/// The coordinator answers the ping sent every second, so this much silence
/// means the connection is gone even if writes still succeed.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(5);

struct HostProbes {
    engines: EngineSet,
    capabilities: HostCapabilities,
    checked_at: Instant,
}

struct ActiveTask {
    gpu_index: u32,
    job_id: JobId,
    tasks_per_gpu: u32,
    attempt: u32,
    whole_host: bool,
    cancel: watch::Sender<Option<CancelReason>>,
    handle: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct ActiveTasks {
    by_id: HashMap<TaskId, ActiveTask>,
}

impl ActiveTasks {
    fn conflict_reason(&self, assignment: &TaskAssignment) -> Option<&'static str> {
        if self.by_id.values().any(|task| task.whole_host) {
            return Some("host busy: whole-host task running");
        }
        if is_whole_host(&assignment.payload) && !self.by_id.is_empty() {
            return Some("host busy: gpu tasks running");
        }
        if self.by_id.contains_key(&assignment.task_id) {
            return Some("task already running");
        }

        let mut count = 0;
        let mut limit = assignment.tasks_per_gpu;
        for task in self
            .by_id
            .values()
            .filter(|task| task.gpu_index == assignment.gpu_index)
        {
            if task.job_id != assignment.job_id {
                return Some("gpu busy");
            }
            limit = limit.min(task.tasks_per_gpu);
            count += 1;
        }
        (count >= limit).then_some("gpu busy")
    }

    fn remove_if_match(&mut self, task_id: TaskId, attempt: u32) {
        if self
            .by_id
            .get(&task_id)
            .is_some_and(|task| task.attempt == attempt)
        {
            self.by_id.remove(&task_id);
        }
    }
}

fn is_whole_host(payload: &TaskPayload) -> bool {
    matches!(
        payload,
        TaskPayload::Command { whole_host: true, .. }
            | TaskPayload::Container { whole_host: true, .. }
            | TaskPayload::Session { whole_host: true, .. }
            | TaskPayload::Distributed { whole_host: true, .. }
    )
}

pub async fn run(
    url: String,
    state: StateDir,
    cache_dir: PathBuf,
    engines: Vec<EngineInstall>,
    mut updater: Updater,
) -> anyhow::Result<()> {
    let host_id = state.host_id()?;
    let blobs = BlobStore::new(&url, cache_dir)?;
    // Services run whether or not the coordinator is reachable.
    let services = Services::start(host_id, state.clone(), blobs.clone());
    let inbox = Inbox::new(state.clone());
    let mut hardware = Hardware::new()?;
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    spawn_signal_watcher(shutdown_tx);

    info!(host = %host_id.0, "agent starting");
    let mut backoff = MIN_BACKOFF;
    let mut probes: Option<HostProbes> = None;
    loop {
        if *shutdown_rx.borrow() {
            return Ok(());
        }
        // Probe before opening the socket, so a cold editor launch cannot use
        // up the coordinator's hello timeout.
        if probes
            .as_ref()
            .is_none_or(|p| p.checked_at.elapsed() >= PROBE_REFRESH)
        {
            let state = state.clone();
            let flags = engines.clone();
            let probe = Probe(shutdown_rx.clone());
            let worker = tokio::task::spawn_blocking(move || {
                let detected = engines::detect(&probe);
                let engines = EngineSet::load(flags, &state, detected, &probe);
                let capabilities = detect_capabilities(&probe);
                HostProbes {
                    engines,
                    capabilities,
                    checked_at: Instant::now(),
                }
            });
            tokio::select! {
                biased;
                _ = wait_shutdown(&mut shutdown_rx) => {
                    info!("agent stopped");
                    return Ok(());
                }
                result = worker => {
                    probes = Some(result.context("probing host engines and capabilities")?);
                }
            }
        }
        let result = connect(
            &url,
            host_id,
            &state,
            &blobs,
            &services,
            &inbox,
            probes.as_mut().expect("host probes initialized"),
            &mut hardware,
            &mut updater,
            &mut backoff,
            &mut shutdown_rx,
        )
        .await;
        if *shutdown_rx.borrow() {
            info!("agent stopped");
            return Ok(());
        }
        match result {
            Ok(SwitchBuild) => match updater.apply(&state) {
                // A failed restart exits, and the supervisor starts the new build.
                Ok(()) => return Err(updater.restart()),
                Err(e) => {
                    warn!("not updating the agent: {e:#}");
                    continue;
                }
            },
            Err(e) => warn!("connection to {url}: {e:#}"),
        }
        if updater.trial_expired() {
            let e = updater.roll_back(&state);
            warn!("rolling back the agent update failed: {e:#}");
        }
        info!("reconnecting in {backoff:?}");
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = wait_shutdown(&mut shutdown_rx) => {
                info!("agent stopped");
                return Ok(());
            }
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

fn spawn_signal_watcher(shutdown_tx: watch::Sender<bool>) {
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            let mut sigterm =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
        let _ = shutdown_tx.send(true);
    });
}

async fn wait_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    if *shutdown_rx.borrow() {
        return;
    }
    while shutdown_rx.changed().await.is_ok() {
        if *shutdown_rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await
}

/// What `self-test` checks before a running agent switches to this build:
/// the host's hardware can be read and the coordinator's agent socket answers.
/// It sends no hello, so the running agent's session is left alone.
pub async fn self_test(url: &str) -> anyhow::Result<()> {
    let mut hardware = Hardware::new()?;
    hardware.sample();
    let (mut socket, _) = timeout(CONNECT_TIMEOUT, connect_async_with_config(url, None, false))
        .await
        .context("timed out connecting")?
        .with_context(|| format!("connecting to {url}"))?;
    let _ = socket.close(None).await;
    info!("self-test passed");
    Ok(())
}

/// A session ended so the agent can switch to a verified new build.
struct SwitchBuild;

/// One session, until it fails or the host is idle with a new build ready.
/// Any running tasks are always terminated and awaited before returning.
#[allow(clippy::too_many_arguments)]
async fn connect(
    url: &str,
    host_id: HostId,
    state: &StateDir,
    blobs: &BlobStore,
    services: &Services,
    inbox: &Inbox,
    probes: &mut HostProbes,
    hardware: &mut Hardware,
    updater: &mut Updater,
    backoff: &mut Duration,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> anyhow::Result<SwitchBuild> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let (mut socket, _) = timeout(
        CONNECT_TIMEOUT,
        connect_async_with_config(url, Some(config), false),
    )
    .await
    .context("timed out connecting")??;
    let mut spec = hardware.spec(probes.engines.list(), probes.capabilities.clone());
    spec.build = Some(updater.running_build());
    let runner_env = RunnerEnv {
        engines: spec.engines.clone(),
        gpu_count: spec.gpus.len(),
        capabilities: spec.capabilities.clone(),
        reclaim_grace: runner::DEFAULT_RECLAIM_GRACE,
    };
    let mut reported_paused = state.is_paused();
    send(
        &mut socket,
        &AgentMessage::Hello {
            host_id,
            spec,
            paused: reported_paused,
        },
    )
    .await?;
    let owner = timeout(WELCOME_TIMEOUT, welcome(&mut socket))
        .await
        .context("timed out waiting for welcome")??;
    info!(owner = owner.0, "registered with coordinator");
    *backoff = MIN_BACKOFF;
    updater.welcomed(state);

    let mut active = ActiveTasks::default();
    let result = session_loop(
        &mut socket,
        state,
        blobs,
        services,
        inbox,
        runner_env,
        &mut probes.engines,
        hardware,
        &mut reported_paused,
        &mut active,
        updater,
        shutdown_rx,
    )
    .await;
    shutdown_tasks(&mut active).await;
    result
}

#[allow(clippy::too_many_arguments)]
async fn session_loop(
    socket: &mut Socket,
    state: &StateDir,
    blobs: &BlobStore,
    services: &Services,
    inbox: &Inbox,
    mut runner_env: RunnerEnv,
    engine_set: &mut EngineSet,
    hardware: &mut Hardware,
    reported_paused: &mut bool,
    active: &mut ActiveTasks,
    updater: &mut Updater,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> anyhow::Result<SwitchBuild> {
    let (task_events_tx, mut task_events_rx) = mpsc::unbounded_channel::<TaskEvent>();
    // Checking an added engine can take seconds, so it runs off this loop.
    let mut engine_checks = FuturesUnordered::new();
    let mut log_reads = FuturesUnordered::new();
    let mut sandbox_work = FuturesUnordered::new();
    let host_id = state.host_id()?;
    // A delivery runs as its own task, so one cut short by a reconnect still
    // records what it handed over and is not sent twice.
    let mut inbox_deliveries = FuturesUnordered::new();
    // The coordinator learns what already runs here, so it never recreates it.
    let mut reports = services.reports();
    reports.mark_changed();
    // A host with no services says nothing about them until it has some.
    let mut reported_services = false;
    let mut last_heard = Instant::now();
    let mut tick = tokio::time::interval_at(
        Instant::now() + Duration::from_secs(1),
        Duration::from_secs(1),
    );
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = wait_shutdown(shutdown_rx) => {
                anyhow::bail!("agent shutting down");
            }
            _ = tick.tick() => {
                anyhow::ensure!(
                    last_heard.elapsed() < SILENCE_TIMEOUT,
                    "coordinator stopped answering"
                );
                if state.is_paused() {
                    cancel_all(active, CancelReason::PauseReclaim);
                }
                // A stalled write would otherwise hold the loop here past the
                // silence deadline, so the whole tick shares that deadline.
                let was_paused = *reported_paused;
                timeout(SILENCE_TIMEOUT, async {
                    sync_paused(socket, state, reported_paused).await?;
                    send(socket, &AgentMessage::Telemetry { sample: hardware.sample() }).await?;
                    socket.send(Message::Ping(Default::default())).await?;
                    anyhow::Ok(())
                })
                .await
                .context("coordinator stopped reading")??;
                if *reported_paused != was_paused {
                    services.nudge();
                    if *reported_paused {
                        tokio::spawn(sandboxes::stop_all(host_id));
                    }
                }
                // Sessions are tasks too, so this waits for them to end.
                if let Some(sha256) = updater.ready(active.by_id.is_empty()) {
                    let sha256 = sha256.to_owned();
                    send_with_timeout(socket, &AgentMessage::Updating { sha256 }).await?;
                    let _ = socket.close(None).await;
                    return Ok(SwitchBuild);
                }
            }
            () = updater.settle() => {}
            frame = socket.next() => {
                last_heard = Instant::now();
                match parse(frame)? {
                    Some(CoordinatorMessage::SetPaused { paused }) => {
                        info!(paused, "coordinator asked to change pause");
                        state.set_paused(paused)?;
                        if paused {
                            cancel_all(active, CancelReason::PauseReclaim);
                            tokio::spawn(sandboxes::stop_all(host_id));
                        }
                        services.nudge();
                        timeout(SILENCE_TIMEOUT, sync_paused(socket, state, reported_paused))
                            .await
                            .context("coordinator stopped reading")??;
                    }
                    Some(CoordinatorMessage::AssignTask { assignment }) => {
                        handle_assign(
                            assignment,
                            socket,
                            state,
                            blobs,
                            &runner_env,
                            reported_paused,
                            active,
                            &task_events_tx,
                        )
                        .await?;
                    }
                    Some(CoordinatorMessage::CancelTask { task_id, attempt }) => {
                        handle_cancel(task_id, attempt, active);
                    }
                    Some(CoordinatorMessage::AddEngine { request_id, engine, path, version }) => {
                        info!(?engine, path, "owner asked to add an engine");
                        let probe = Probe(shutdown_rx.clone());
                        engine_checks.push(async move {
                            let checked = tokio::task::spawn_blocking(move || engines::resolve(engine, &path, &probe))
                                .await
                                .unwrap_or_else(|e| Err(format!("checking the engine failed: {e}")));
                            (request_id, checked, version)
                        });
                    }
                    Some(CoordinatorMessage::RemoveEngine { request_id, path }) => {
                        info!(path, "owner asked to remove an engine");
                        let result = engine_set.remove(state, &path);
                        engine_changed(socket, engine_set, &mut runner_env, request_id, result).await?;
                    }
                    Some(CoordinatorMessage::SetServices { services: set }) => services.set(state, set),
                    Some(CoordinatorMessage::ServiceLogs { request_id, service_id, tail }) => {
                        let services = services.clone();
                        log_reads.push(async move {
                            (request_id, services.logs(service_id, tail).await)
                        });
                    }
                    Some(CoordinatorMessage::SetSandboxes { ids }) => {
                        tokio::spawn(async move {
                            if let Err(e) = sandboxes::keep_only(host_id, &ids).await {
                                warn!("removing closed sandboxes: {e:#}");
                            }
                        });
                    }
                    Some(CoordinatorMessage::SandboxRequest { request_id, sandbox_id, op }) => {
                        let blobs = blobs.clone();
                        let paused = state.is_paused();
                        sandbox_work.push(async move {
                            let result = sandboxes::handle(host_id, &blobs, paused, sandbox_id, op).await;
                            (request_id, result)
                        });
                    }
                    Some(CoordinatorMessage::UpdateAvailable { build }) => updater.offer(&build),
                    Some(CoordinatorMessage::DeliverInbox { request_id, messages }) => {
                        info!(count = messages.len(), "delivering messages to the T3 Code inbox");
                        let inbox = inbox.clone();
                        let delivery = tokio::spawn(async move { inbox.deliver(messages).await });
                        inbox_deliveries.push(async move { (request_id, delivery.await) });
                    }
                    Some(CoordinatorMessage::Welcome { .. }) => warn!("ignoring a second welcome"),
                    None => {}
                }
            }
            Some((request_id, delivered)) = inbox_deliveries.next() => {
                let result = delivered
                    .unwrap_or_else(|e| Err(format!("inbox delivery panicked: {e}")));
                if let Err(error) = &result {
                    warn!("inbox delivery failed: {error}");
                }
                send_with_timeout(socket, &AgentMessage::InboxDelivered { request_id, result }).await?;
            }
            Some((request_id, result)) = log_reads.next() => {
                send_with_timeout(socket, &AgentMessage::ServiceLogs { request_id, result }).await?;
            }
            Some((request_id, result)) = sandbox_work.next() => {
                send_with_timeout(socket, &AgentMessage::SandboxResult { request_id, result }).await?;
            }
            Ok(()) = reports.changed() => {
                let current = reports.borrow_and_update().clone();
                if let Some(reports) = current
                    && (reported_services || !reports.is_empty())
                {
                    reported_services = true;
                    send_with_timeout(socket, &AgentMessage::ServiceReports { reports }).await?;
                }
            }
            Some((request_id, checked, version)) = engine_checks.next() => {
                let result = checked.and_then(|install| engine_set.add(state, install, version));
                engine_changed(socket, engine_set, &mut runner_env, request_id, result).await?;
            }
            Some(event) = task_events_rx.recv() => {
                match event {
                    TaskEvent::Message(msg) => {
                        send_with_timeout(socket, &msg).await?;
                    }
                    TaskEvent::Done { task_id, attempt, outcome } => {
                        active.remove_if_match(task_id, attempt);
                        if let Some(outcome) = outcome {
                            send_with_timeout(
                                socket,
                                &AgentMessage::TaskFinished {
                                    task_id,
                                    attempt,
                                    outcome,
                                },
                            )
                            .await?;
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_assign(
    assignment: TaskAssignment,
    socket: &mut Socket,
    state: &StateDir,
    blobs: &BlobStore,
    runner_env: &RunnerEnv,
    reported_paused: &mut bool,
    active: &mut ActiveTasks,
    task_events_tx: &mpsc::UnboundedSender<TaskEvent>,
) -> anyhow::Result<()> {
    if state.is_paused() {
        timeout(SILENCE_TIMEOUT, sync_paused(socket, state, reported_paused))
            .await
            .context("coordinator stopped reading")??;
        send_with_timeout(
            socket,
            &AgentMessage::TaskFinished {
                task_id: assignment.task_id,
                attempt: assignment.attempt,
                outcome: TaskOutcome::Cancelled,
            },
        )
        .await?;
        return Ok(());
    }

    let whole_host = is_whole_host(&assignment.payload);
    if let Some(reason) = active.conflict_reason(&assignment) {
        warn!(
            task = %assignment.task_id.0,
            attempt = assignment.attempt,
            gpu = assignment.gpu_index,
            whole_host,
            reason,
            "refusing task assignment"
        );
        send_with_timeout(
            socket,
            &AgentMessage::TaskFinished {
                task_id: assignment.task_id,
                attempt: assignment.attempt,
                outcome: TaskOutcome::Failed {
                    error: reason.into(),
                },
            },
        )
        .await?;
        return Ok(());
    }

    let task_id = assignment.task_id;
    let attempt = assignment.attempt;
    let gpu_index = assignment.gpu_index;
    let job_id = assignment.job_id;
    let tasks_per_gpu = assignment.tasks_per_gpu;
    let (cancel_tx, cancel_rx) = watch::channel(None);
    let handle = tokio::spawn(runner::run_task(
        assignment,
        runner_env.clone(),
        blobs.clone(),
        state.clone(),
        task_events_tx.clone(),
        cancel_rx,
    ));
    active.by_id.insert(
        task_id,
        ActiveTask {
            gpu_index,
            job_id,
            tasks_per_gpu,
            attempt,
            whole_host,
            cancel: cancel_tx,
            handle,
        },
    );
    Ok(())
}

/// Reports an engine change. A success first sends the new list, so the
/// coordinator has it before the owner hears back.
async fn engine_changed(
    socket: &mut Socket,
    engine_set: &EngineSet,
    runner_env: &mut RunnerEnv,
    request_id: Uuid,
    result: Result<EngineInstall, String>,
) -> anyhow::Result<()> {
    match &result {
        Ok(install) => {
            info!(
                path = install.path,
                version = install.version,
                "engines changed"
            );
            runner_env.engines = engine_set.list();
            let engines = runner_env.engines.clone();
            send_with_timeout(socket, &AgentMessage::EnginesChanged { engines }).await?;
        }
        Err(e) => warn!("refused an engine change: {e}"),
    }
    send_with_timeout(
        socket,
        &AgentMessage::EngineChangeResult { request_id, result },
    )
    .await
}

fn handle_cancel(task_id: TaskId, attempt: u32, active: &ActiveTasks) {
    if let Some(task) = active
        .by_id
        .get(&task_id)
        .filter(|task| task.attempt == attempt)
    {
        info!(task = %task_id.0, attempt, "cancelling running task");
        request_cancel(&task.cancel, CancelReason::ImmediateCancel);
    } else {
        debug!(task = %task_id.0, attempt, "ignoring cancel for inactive task");
    }
}

fn cancel_all(active: &ActiveTasks, reason: CancelReason) {
    for task in active.by_id.values() {
        request_cancel(&task.cancel, reason);
    }
}

/// Sets the first cancel reason, and lets a user cancel or a disconnect cut
/// short an owner pause that is still inside its soft-reclaim grace period.
fn request_cancel(tx: &watch::Sender<Option<CancelReason>>, reason: CancelReason) {
    tx.send_if_modified(|current| match current {
        None => {
            *current = Some(reason);
            true
        }
        Some(CancelReason::PauseReclaim) if reason != CancelReason::PauseReclaim => {
            *current = Some(reason);
            true
        }
        Some(_) => false,
    });
}

async fn shutdown_tasks(active: &mut ActiveTasks) {
    if active.by_id.is_empty() {
        return;
    }
    info!(
        count = active.by_id.len(),
        "stopping active tasks after session end"
    );
    cancel_all(active, CancelReason::Disconnect);
    for (_, task) in active.by_id.drain() {
        let _ = task.handle.await;
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Waits for the coordinator to accept the hello.
async fn welcome(socket: &mut Socket) -> anyhow::Result<UserLogin> {
    loop {
        match parse(socket.next().await)? {
            Some(CoordinatorMessage::Welcome { owner }) => return Ok(owner),
            Some(other) => warn!("ignoring {other:?} before welcome"),
            None => {}
        }
    }
}

/// The coordinator message in `frame`, `None` for control and malformed
/// frames, or an error once the socket ends.
fn parse(
    frame: Option<Result<Message, tungstenite::Error>>,
) -> anyhow::Result<Option<CoordinatorMessage>> {
    let text = match frame {
        Some(Ok(Message::Text(text))) => text,
        Some(Ok(Message::Close(frame))) => {
            let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
            anyhow::bail!("coordinator closed the connection: {reason}");
        }
        Some(Ok(_)) => return Ok(None),
        Some(Err(e)) => return Err(e.into()),
        None => anyhow::bail!("coordinator closed the connection"),
    };
    match serde_json::from_str(&text) {
        Ok(msg) => Ok(Some(msg)),
        Err(e) => {
            warn!("malformed coordinator message: {e}");
            Ok(None)
        }
    }
}

/// Tells the coordinator when the `paused` file appeared or went away.
async fn sync_paused(
    socket: &mut Socket,
    state: &StateDir,
    reported: &mut bool,
) -> anyhow::Result<()> {
    let paused = state.is_paused();
    if paused != *reported {
        send(socket, &AgentMessage::PausedChanged { paused }).await?;
        *reported = paused;
        info!(paused, "pause state changed");
    }
    Ok(())
}

async fn send(socket: &mut Socket, msg: &AgentMessage) -> anyhow::Result<()> {
    socket
        .send(Message::Text(serde_json::to_string(msg)?.into()))
        .await?;
    Ok(())
}

async fn send_with_timeout(socket: &mut Socket, msg: &AgentMessage) -> anyhow::Result<()> {
    timeout(SILENCE_TIMEOUT, send(socket, msg))
        .await
        .context("coordinator stopped reading")?
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;
    use uuid::Uuid;

    use super::*;

    /// How a fake coordinator treats the agent after accepting its socket.
    #[derive(Clone, Copy)]
    enum Coordinator {
        /// Accepts TCP but never answers the WebSocket handshake.
        NeverUpgrades,
        /// Reads the hello and never answers it.
        NeverWelcomes,
        /// Welcomes the agent, then stops reading, so pings go unanswered.
        GoesSilent,
        /// Welcomes the agent, then sends a message over the size cap.
        SendsOversized,
    }

    /// Runs one agent session against `coordinator` and returns how it ended,
    /// or `None` if it was still connected after `limit`.
    async fn session_against(coordinator: Coordinator, limit: Duration) -> Option<anyhow::Error> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/api/agent", listener.local_addr().unwrap());
        tokio::spawn(async move {
            if let Coordinator::NeverUpgrades = coordinator {
                return std::future::pending::<()>().await;
            }
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.next().await;
            if let Coordinator::GoesSilent | Coordinator::SendsOversized = coordinator {
                let welcome = CoordinatorMessage::Welcome {
                    owner: UserLogin("alice@github".into()),
                };
                let text = serde_json::to_string(&welcome).unwrap();
                ws.send(Message::Text(text.into())).await.unwrap();
            }
            if let Coordinator::SendsOversized = coordinator {
                let oversized = "x".repeat(MAX_MESSAGE_BYTES + 1);
                ws.send(Message::Text(oversized.into())).await.unwrap();
            }
            std::future::pending::<()>().await;
        });
        let base = std::env::temp_dir().join(format!("hosting-gpu-session-{}", Uuid::new_v4()));
        let state = StateDir::new(base.join("state")).unwrap();
        let blobs = BlobStore::new(&url, base.join("cache")).unwrap();
        let mut hardware = Hardware::new().unwrap();
        let mut backoff = MIN_BACKOFF;
        let (_shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let mut probes = HostProbes {
            engines: EngineSet::load(vec![], &state, vec![], &Probe::default()),
            capabilities: HostCapabilities::default(),
            checked_at: Instant::now(),
        };
        let services = Services::start(HostId(Default::default()), state.clone(), blobs.clone());
        let inbox = Inbox::new(state.clone());
        let install = selfupdate::Install::new(base.join("agent"), selfupdate::Platform::CURRENT);
        let mut updater = Updater::new(install, "test".into(), false, vec![], &url).unwrap();
        let session = connect(
            &url,
            HostId(Default::default()),
            &state,
            &blobs,
            &services,
            &inbox,
            &mut probes,
            &mut hardware,
            &mut updater,
            &mut backoff,
            &mut shutdown_rx,
        );
        let res = timeout(limit, session).await.ok().map(|ended| match ended {
            Ok(SwitchBuild) => panic!("no update was offered"),
            Err(e) => e,
        });
        let _ = std::fs::remove_dir_all(&base);
        res
    }

    #[tokio::test]
    async fn a_coordinator_that_never_completes_the_handshake_is_given_up_on() {
        let ended = session_against(Coordinator::NeverUpgrades, Duration::from_secs(8)).await;
        assert!(ended.is_some(), "still connecting after 8 s");
    }

    #[tokio::test]
    async fn a_coordinator_that_never_welcomes_is_given_up_on() {
        let ended = session_against(Coordinator::NeverWelcomes, Duration::from_secs(8)).await;
        assert!(ended.is_some(), "still waiting for welcome after 8 s");
    }

    #[tokio::test]
    async fn a_coordinator_that_stops_answering_pings_is_given_up_on() {
        let ended = session_against(Coordinator::GoesSilent, Duration::from_secs(9)).await;
        let error = ended.expect("still connected after 9 s");
        assert_eq!(error.to_string(), "coordinator stopped answering");
    }

    #[tokio::test]
    async fn a_message_over_the_cap_ends_the_session() {
        let ended = session_against(Coordinator::SendsOversized, Duration::from_secs(3)).await;
        assert!(
            ended.is_some(),
            "still connected after an oversized message"
        );
    }

    fn command_assignment(job_id: JobId, gpu_index: u32, whole_host: bool) -> TaskAssignment {
        TaskAssignment {
            tasks_per_gpu: 1,
            task_id: TaskId(Uuid::new_v4()),
            job_id,
            attempt: 1,
            gpu_index,
            inputs: vec![],
            payload: TaskPayload::Command {
                script: "echo ok".into(),
                env: vec![],
                task_index: 0,
                task_count: 1,
                whole_host,
            },
        }
    }

    fn track(
        active: &mut ActiveTasks,
        assignment: &TaskAssignment,
    ) -> watch::Receiver<Option<CancelReason>> {
        let (cancel, rx) = watch::channel(None);
        active.by_id.insert(
            assignment.task_id,
            ActiveTask {
                gpu_index: assignment.gpu_index,
                job_id: assignment.job_id,
                tasks_per_gpu: assignment.tasks_per_gpu,
                attempt: assignment.attempt,
                whole_host: is_whole_host(&assignment.payload),
                cancel,
                handle: tokio::spawn(async {}),
            },
        );
        rx
    }

    #[tokio::test]
    async fn whole_host_task_blocks_all_gpus_and_requires_idle_host() {
        let mut active = ActiveTasks::default();
        let job = JobId(Uuid::new_v4());
        let gpu_task = command_assignment(job, 0, false);
        let same_gpu = command_assignment(job, 0, false);
        let other_gpu = command_assignment(job, 1, false);
        let whole_host = command_assignment(job, 0, true);

        assert_eq!(active.conflict_reason(&gpu_task), None);
        track(&mut active, &gpu_task);
        assert_eq!(active.conflict_reason(&same_gpu), Some("gpu busy"));
        assert_eq!(active.conflict_reason(&other_gpu), None);
        assert!(active.conflict_reason(&whole_host).is_some());

        active.remove_if_match(gpu_task.task_id, 1);
        assert_eq!(active.conflict_reason(&whole_host), None);
        track(&mut active, &whole_host);
        assert!(active.conflict_reason(&same_gpu).is_some());
        assert!(active.conflict_reason(&other_gpu).is_some());

        active.remove_if_match(whole_host.task_id, 1);
        assert_eq!(active.conflict_reason(&same_gpu), None);
        assert_eq!(active.conflict_reason(&other_gpu), None);
    }

    #[tokio::test]
    async fn shared_gpu_tracks_and_cancels_attempts_individually() {
        let mut active = ActiveTasks::default();
        let job = JobId(Uuid::new_v4());
        let tasks: Vec<_> = (0..4)
            .map(|_| TaskAssignment {
                tasks_per_gpu: 3,
                ..command_assignment(job, 0, false)
            })
            .collect();
        let receivers: Vec<_> = tasks[..3]
            .iter()
            .map(|task| {
                assert_eq!(active.conflict_reason(task), None);
                track(&mut active, task)
            })
            .collect();

        let other_job = command_assignment(JobId(Uuid::new_v4()), 0, false);
        assert_eq!(active.conflict_reason(&tasks[3]), Some("gpu busy"));
        handle_cancel(tasks[1].task_id, 1, &active);
        assert_eq!(*receivers[0].borrow(), None);
        assert_eq!(*receivers[1].borrow(), Some(CancelReason::ImmediateCancel));
        assert_eq!(*receivers[2].borrow(), None);
        active.remove_if_match(tasks[1].task_id, 2);
        assert_eq!(active.conflict_reason(&tasks[3]), Some("gpu busy"));
        active.remove_if_match(tasks[1].task_id, 1);
        assert_eq!(active.conflict_reason(&tasks[3]), None);
        assert_eq!(active.conflict_reason(&other_job), Some("gpu busy"));
    }

    #[test]
    fn a_cancel_or_disconnect_escalates_a_pause_reclaim_but_nothing_downgrades() {
        let (tx, rx) = watch::channel(None);
        request_cancel(&tx, CancelReason::PauseReclaim);
        assert_eq!(*rx.borrow(), Some(CancelReason::PauseReclaim));
        request_cancel(&tx, CancelReason::PauseReclaim);
        assert_eq!(*rx.borrow(), Some(CancelReason::PauseReclaim));
        request_cancel(&tx, CancelReason::ImmediateCancel);
        assert_eq!(*rx.borrow(), Some(CancelReason::ImmediateCancel));
        request_cancel(&tx, CancelReason::PauseReclaim);
        request_cancel(&tx, CancelReason::Disconnect);
        assert_eq!(*rx.borrow(), Some(CancelReason::ImmediateCancel));

        let (tx, rx) = watch::channel(None);
        request_cancel(&tx, CancelReason::PauseReclaim);
        request_cancel(&tx, CancelReason::Disconnect);
        assert_eq!(*rx.borrow(), Some(CancelReason::Disconnect));
    }

    #[test]
    fn session_and_distributed_whole_host_payloads_claim_the_whole_host() {
        let dist = TaskPayload::Distributed {
            image: "img".into(),
            command: vec![],
            env: vec![],
            node_rank: 0,
            world_size: 2,
            master_addr: "100.64.0.1".into(),
            master_port: 29500,
            use_gpu: true,
            whole_host: true,
        };
        assert!(is_whole_host(&dist));
        let session = TaskPayload::Session {
            runtime: protocol::SessionRuntime::Jupyter,
            image: "img".into(),
            command: vec![],
            env: vec![],
            port: 8888,
            persist_workspace: true,
            owner: UserLogin("alice".into()),
            base_path: "/sessions/x".into(),
            auth_token: "t".into(),
            use_gpu: true,
            whole_host: false,
        };
        assert!(!is_whole_host(&session));
    }
}
