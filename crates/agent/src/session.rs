//! The connection to the coordinator: hello, telemetry every second, and task
//! dispatch with one worker task per GPU.

use std::{
    collections::HashMap,
    convert::Infallible,
    path::PathBuf,
    time::Duration,
};

use anyhow::Context;
use futures_util::stream::FuturesUnordered;
use futures_util::{SinkExt, StreamExt};
use protocol::{
    AgentMessage, CoordinatorMessage, EngineInstall, HostCapabilities, HostId, MAX_MESSAGE_BYTES,
    TaskAssignment, TaskId, TaskOutcome, TaskPayload, UserLogin,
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
    runner::{self, CancelReason, RunnerEnv, TaskEvent},
    state::StateDir,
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
    task_id: TaskId,
    attempt: u32,
    whole_host: bool,
    cancel: watch::Sender<Option<CancelReason>>,
    handle: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct ActiveTasks {
    by_gpu: HashMap<u32, ActiveTask>,
}

impl ActiveTasks {
    fn is_empty(&self) -> bool {
        self.by_gpu.is_empty()
    }

    fn len(&self) -> usize {
        self.by_gpu.len()
    }

    fn has_whole_host(&self) -> bool {
        self.by_gpu.values().any(|t| t.whole_host)
    }

    fn conflict_reason(&self, gpu_index: u32, whole_host: bool) -> Option<&'static str> {
        if self.has_whole_host() {
            return Some("host busy: whole-host task running");
        }
        if whole_host && !self.by_gpu.is_empty() {
            return Some("host busy: gpu tasks running");
        }
        if self.by_gpu.contains_key(&gpu_index) {
            return Some("gpu busy");
        }
        None
    }

    fn insert(&mut self, gpu_index: u32, task: ActiveTask) {
        self.by_gpu.insert(gpu_index, task);
    }

    fn remove_if_match(&mut self, gpu_index: u32, task_id: TaskId, attempt: u32) {
        if self
            .by_gpu
            .get(&gpu_index)
            .is_some_and(|t| t.task_id == task_id && t.attempt == attempt)
        {
            self.by_gpu.remove(&gpu_index);
        }
    }

    fn values(&self) -> impl Iterator<Item = &ActiveTask> {
        self.by_gpu.values()
    }

    fn drain(&mut self) -> impl Iterator<Item = (u32, ActiveTask)> + '_ {
        self.by_gpu.drain()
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
) -> anyhow::Result<()> {
    let host_id = state.host_id()?;
    let blobs = BlobStore::new(&url, cache_dir)?;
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
        let Err(e) = connect(
            &url,
            host_id,
            &state,
            &blobs,
            probes.as_mut().expect("host probes initialized"),
            &mut hardware,
            &mut backoff,
            &mut shutdown_rx,
        )
        .await;
        if *shutdown_rx.borrow() {
            info!("agent stopped");
            return Ok(());
        }
        warn!("connection to {url}: {e:#}");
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

/// One session, until it fails. Any running tasks are always terminated and
/// awaited before returning.
#[allow(clippy::too_many_arguments)]
async fn connect(
    url: &str,
    host_id: HostId,
    state: &StateDir,
    blobs: &BlobStore,
    probes: &mut HostProbes,
    hardware: &mut Hardware,
    backoff: &mut Duration,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> anyhow::Result<Infallible> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let (mut socket, _) = timeout(
        CONNECT_TIMEOUT,
        connect_async_with_config(url, Some(config), false),
    )
    .await
    .context("timed out connecting")??;
    let spec = hardware.spec(probes.engines.list(), probes.capabilities.clone());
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

    let mut active = ActiveTasks::default();
    let result = session_loop(
        &mut socket,
        state,
        blobs,
        runner_env,
        &mut probes.engines,
        hardware,
        &mut reported_paused,
        &mut active,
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
    mut runner_env: RunnerEnv,
    engine_set: &mut EngineSet,
    hardware: &mut Hardware,
    reported_paused: &mut bool,
    active: &mut ActiveTasks,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> anyhow::Result<Infallible> {
    let (task_events_tx, mut task_events_rx) = mpsc::unbounded_channel::<TaskEvent>();
    // Checking an added engine can take seconds, so it runs off this loop.
    let mut engine_checks = FuturesUnordered::new();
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
                timeout(SILENCE_TIMEOUT, async {
                    sync_paused(socket, state, reported_paused).await?;
                    send(socket, &AgentMessage::Telemetry { sample: hardware.sample() }).await?;
                    socket.send(Message::Ping(Default::default())).await?;
                    anyhow::Ok(())
                })
                .await
                .context("coordinator stopped reading")??;
            }
            frame = socket.next() => {
                last_heard = Instant::now();
                match parse(frame)? {
                    Some(CoordinatorMessage::SetPaused { paused }) => {
                        info!(paused, "coordinator asked to change pause");
                        state.set_paused(paused)?;
                        if paused {
                            cancel_all(active, CancelReason::PauseReclaim);
                        }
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
                    Some(CoordinatorMessage::Welcome { .. }) => warn!("ignoring a second welcome"),
                    None => {}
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
                    TaskEvent::Done { gpu_index, task_id, attempt, outcome } => {
                        active.remove_if_match(gpu_index, task_id, attempt);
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
    if let Some(reason) = active.conflict_reason(assignment.gpu_index, whole_host) {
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
    let (cancel_tx, cancel_rx) = watch::channel(None);
    let handle = tokio::spawn(runner::run_task(
        assignment,
        runner_env.clone(),
        blobs.clone(),
        state.clone(),
        task_events_tx.clone(),
        cancel_rx,
    ));
    active.insert(
        gpu_index,
        ActiveTask {
            task_id,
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
    for task in active.values() {
        if task.task_id == task_id && task.attempt == attempt {
            info!(task = %task_id.0, attempt, "cancelling running task");
            request_cancel(&task.cancel, CancelReason::ImmediateCancel);
            return;
        }
    }
    debug!(task = %task_id.0, attempt, "ignoring cancel for inactive task");
}

fn cancel_all(active: &ActiveTasks, reason: CancelReason) {
    for task in active.values() {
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
    if active.is_empty() {
        return;
    }
    info!(count = active.len(), "stopping active tasks after session end");
    cancel_all(active, CancelReason::Disconnect);
    for (_, task) in active.drain() {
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
        let session = connect(
            &url,
            HostId(Default::default()),
            &state,
            &blobs,
            &mut probes,
            &mut hardware,
            &mut backoff,
            &mut shutdown_rx,
        );
        let res = timeout(limit, session).await.ok().map(|Err(e)| e);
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

    #[tokio::test]
    async fn whole_host_task_blocks_all_gpus_and_requires_idle_host() {
        let mut active = ActiveTasks::default();
        let t1 = TaskId(Uuid::new_v4());
        let (tx1, _rx1) = watch::channel(None);
        let h1 = tokio::spawn(async {});

        // Single GPU task on GPU 0 blocks GPU 0 and blocks whole_host, but allows GPU 1.
        assert_eq!(active.conflict_reason(0, false), None);
        active.insert(
            0,
            ActiveTask {
                task_id: t1,
                attempt: 1,
                whole_host: false,
                cancel: tx1,
                handle: h1,
            },
        );
        assert_eq!(active.conflict_reason(0, false), Some("gpu busy"));
        assert_eq!(active.conflict_reason(1, false), None);
        assert!(active.conflict_reason(0, true).is_some());
        assert!(active.conflict_reason(1, true).is_some());

        active.remove_if_match(0, t1, 1);
        assert!(active.is_empty());

        // Whole-host task blocks every GPU slot and any other whole-host task.
        let t2 = TaskId(Uuid::new_v4());
        let (tx2, _rx2) = watch::channel(None);
        let h2 = tokio::spawn(async {});
        assert_eq!(active.conflict_reason(0, true), None);
        active.insert(
            0,
            ActiveTask {
                task_id: t2,
                attempt: 1,
                whole_host: true,
                cancel: tx2,
                handle: h2,
            },
        );
        assert!(active.conflict_reason(0, false).is_some());
        assert!(active.conflict_reason(1, false).is_some());
        assert!(active.conflict_reason(0, true).is_some());

        active.remove_if_match(0, t2, 1);
        assert_eq!(active.conflict_reason(0, false), None);
        assert_eq!(active.conflict_reason(1, false), None);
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
