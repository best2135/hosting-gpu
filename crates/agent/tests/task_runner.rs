//! End-to-end integration tests for `hosting-gpu-agent` against a fake
//! coordinator serving `/api/agent` and the three `/api/blobs` routes on
//! ephemeral loopback ports, using real Blender renders.

use std::{
    collections::{HashMap, hash_map::Entry},
    path::{Path, PathBuf},
    process::{Command as StdCommand, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        Path as AxumPath, State,
        ws::{Message as WsMessage, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
};
use protocol::{
    AgentMessage, BlobHash, BlobList, CoordinatorMessage, CyclesDevice, Engine, EnvVar, InputFile,
    JobId, OutputFile, TaskAssignment, TaskId, TaskOutcome, TaskPayload, UserLogin,
};
use sha2::{Digest, Sha256};
use tokio::{
    process::{Child, Command},
    sync::{Mutex, OnceCell, mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;

/// Serialize tests that run real Blender on GPU 0 so they do not contend for VRAM.
static GPU_LOCK: Mutex<()> = Mutex::const_new(());

/// Cached test scenes generated once with `blender -b --python-expr`.
static FAST_SCENE: OnceCell<Vec<u8>> = OnceCell::const_new();
static SLOW_SCENE: OnceCell<Vec<u8>> = OnceCell::const_new();

fn sha256_hex(bytes: &[u8]) -> BlobHash {
    BlobHash(hex::encode(Sha256::digest(bytes)))
}

async fn fast_scene_bytes() -> &'static [u8] {
    FAST_SCENE
        .get_or_init(|| async { generate_scene(32, true, 4) })
        .await
}

async fn slow_scene_bytes() -> &'static [u8] {
    SLOW_SCENE
        .get_or_init(|| async { generate_scene(512, false, 20) })
        .await
}

fn generate_scene(samples: u32, adaptive: bool, frame_end: u32) -> Vec<u8> {
    let tmp = std::env::temp_dir().join(format!("hosting-gpu-scene-{}.blend", Uuid::new_v4()));
    let adaptive_py = if adaptive { "True" } else { "False" };
    let script = format!(
        "import bpy\n\
         scene = bpy.context.scene\n\
         scene.render.engine = 'CYCLES'\n\
         scene.cycles.samples = {samples}\n\
         scene.cycles.use_adaptive_sampling = {adaptive_py}\n\
         scene.render.resolution_x = 640\n\
         scene.render.resolution_y = 360\n\
         scene.render.resolution_percentage = 100\n\
         scene.frame_start = 1\n\
         scene.frame_end = {frame_end}\n\
         cube = bpy.data.objects.get('Cube')\n\
         cube.location = (0.0, 0.0, 0.0)\n\
         cube.keyframe_insert(data_path='location', frame=1)\n\
         cube.location = (2.0, 1.0, 0.5)\n\
         cube.keyframe_insert(data_path='location', frame={frame_end})\n\
         bpy.ops.wm.save_as_mainfile(filepath={:?})\n",
        tmp.display().to_string()
    );
    let output = StdCommand::new("blender")
        .args(["-b", "--factory-startup", "--python-expr", &script])
        .output()
        .expect("running blender to generate test scene");
    assert!(
        output.status.success(),
        "blender scene generation failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = std::fs::read(&tmp).expect("reading generated .blend");
    let _ = std::fs::remove_file(&tmp);
    bytes
}

struct FakeState {
    blobs: Mutex<HashMap<String, Vec<u8>>>,
    from_agent: mpsc::UnboundedSender<(Instant, AgentMessage)>,
    to_agent: Mutex<Option<mpsc::UnboundedReceiver<CoordinatorMessage>>>,
    close_socket: Mutex<Option<oneshot::Receiver<()>>>,
}

struct FakeCoordinator {
    ws_url: String,
    state: Arc<FakeState>,
    to_agent: mpsc::UnboundedSender<CoordinatorMessage>,
    from_agent: mpsc::UnboundedReceiver<(Instant, AgentMessage)>,
    close_socket: Option<oneshot::Sender<()>>,
    server_handle: tokio::task::JoinHandle<()>,
}

impl FakeCoordinator {
    async fn start() -> Self {
        let (from_agent_tx, from_agent_rx) = mpsc::unbounded_channel();
        let (to_agent_tx, to_agent_rx) = mpsc::unbounded_channel();
        let (close_tx, close_rx) = oneshot::channel();
        let state = Arc::new(FakeState {
            blobs: Mutex::new(HashMap::new()),
            from_agent: from_agent_tx,
            to_agent: Mutex::new(Some(to_agent_rx)),
            close_socket: Mutex::new(Some(close_rx)),
        });

        let app = Router::new()
            .route("/api/agent", get(agent_ws))
            .route("/api/blobs/missing", post(blobs_missing))
            .route("/api/blobs/{hash}", get(blob_get).put(blob_put))
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Self {
            ws_url: format!("ws://{addr}/api/agent"),
            state,
            to_agent: to_agent_tx,
            from_agent: from_agent_rx,
            close_socket: Some(close_tx),
            server_handle,
        }
    }

    async fn put_blob(&self, bytes: Vec<u8>) -> (BlobHash, u64) {
        let hash = sha256_hex(&bytes);
        let len = bytes.len() as u64;
        self.state.blobs.lock().await.insert(hash.0.clone(), bytes);
        (hash, len)
    }

    async fn get_blob(&self, hash: &BlobHash) -> Option<Vec<u8>> {
        self.state.blobs.lock().await.get(&hash.0).cloned()
    }

    fn send(&self, msg: CoordinatorMessage) {
        self.to_agent.send(msg).expect("sending coordinator message");
    }

    fn force_disconnect(&mut self) {
        if let Some(tx) = self.close_socket.take() {
            let _ = tx.send(());
        }
    }

    async fn recv(&mut self, limit: Duration) -> (Instant, AgentMessage) {
        timeout(limit, self.from_agent.recv())
            .await
            .expect("timed out waiting for agent message")
            .expect("agent message channel closed")
    }
}

impl Drop for FakeCoordinator {
    fn drop(&mut self) {
        self.server_handle.abort();
    }
}

async fn agent_ws(ws: WebSocketUpgrade, State(state): State<Arc<FakeState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_agent_socket(socket, state))
}

async fn handle_agent_socket(mut socket: WebSocket, state: Arc<FakeState>) {
    // Expect Hello first, then reply with Welcome.
    loop {
        match socket.recv().await {
            Some(Ok(WsMessage::Text(text))) => {
                let msg: AgentMessage =
                    serde_json::from_str(&text).expect("valid AgentMessage JSON");
                let is_hello = matches!(msg, AgentMessage::Hello { .. });
                let _ = state.from_agent.send((Instant::now(), msg));
                if is_hello {
                    let welcome = CoordinatorMessage::Welcome {
                        owner: UserLogin("test@local".into()),
                    };
                    let json = serde_json::to_string(&welcome).unwrap();
                    if socket.send(WsMessage::Text(json.into())).await.is_err() {
                        return;
                    }
                    break;
                }
            }
            Some(Ok(WsMessage::Ping(payload))) => {
                let _ = socket.send(WsMessage::Pong(payload)).await;
            }
            Some(Ok(_)) => {}
            _ => return,
        }
    }

    let Some(mut to_agent) = state.to_agent.lock().await.take() else {
        return;
    };
    let mut close_rx = state.close_socket.lock().await.take();

    loop {
        tokio::select! {
            _ = async {
                if let Some(ref mut rx) = close_rx {
                    let _ = rx.await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                let _ = socket.send(WsMessage::Close(None)).await;
                return;
            }
            outgoing = to_agent.recv() => {
                let Some(msg) = outgoing else { return };
                let json = serde_json::to_string(&msg).unwrap();
                if socket.send(WsMessage::Text(json.into())).await.is_err() {
                    return;
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(WsMessage::Text(text))) => {
                        if let Ok(msg) = serde_json::from_str::<AgentMessage>(&text) {
                            let _ = state.from_agent.send((Instant::now(), msg));
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        let _ = socket.send(WsMessage::Pong(payload)).await;
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => return,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

async fn blobs_missing(
    State(state): State<Arc<FakeState>>,
    Json(list): Json<BlobList>,
) -> Json<BlobList> {
    let blobs = state.blobs.lock().await;
    let missing = list
        .hashes
        .into_iter()
        .filter(|h| !blobs.contains_key(&h.0))
        .collect();
    Json(BlobList { hashes: missing })
}

async fn blob_get(
    State(state): State<Arc<FakeState>>,
    AxumPath(hash): AxumPath<String>,
) -> impl IntoResponse {
    let blobs = state.blobs.lock().await;
    match blobs.get(&hash) {
        Some(bytes) => (StatusCode::OK, bytes.clone()),
        None => (StatusCode::NOT_FOUND, Vec::new()),
    }
}

async fn blob_put(
    State(state): State<Arc<FakeState>>,
    AxumPath(hash): AxumPath<String>,
    body: Bytes,
) -> StatusCode {
    if sha256_hex(&body).0 != hash {
        return StatusCode::BAD_REQUEST;
    }
    let mut blobs = state.blobs.lock().await;
    if let Entry::Vacant(entry) = blobs.entry(hash) {
        entry.insert(body.to_vec());
        StatusCode::CREATED
    } else {
        StatusCode::OK
    }
}

struct AgentProc {
    child: Child,
    base_dir: PathBuf,
    state_dir: PathBuf,
    cache_dir: PathBuf,
}

impl AgentProc {
    fn spawn(ws_url: &str, label: &str) -> Self {
        Self::spawn_with(ws_url, label, |_, _| {})
    }

    fn spawn_with(ws_url: &str, label: &str, configure: impl FnOnce(&mut Command, &Path)) -> Self {
        let base_dir = std::env::temp_dir().join(format!(
            "hosting-gpu-it-{label}-{}",
            Uuid::new_v4()
        ));
        let state_dir = base_dir.join("state");
        let cache_dir = base_dir.join("cache");
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::create_dir_all(&cache_dir).unwrap();

        let mut command = Command::new(env!("CARGO_BIN_EXE_hosting-gpu-agent"));
        configure(&mut command, &base_dir);
        let child = command
            .args([
                "--state-dir",
                state_dir.to_str().unwrap(),
                "--cache-dir",
                cache_dir.to_str().unwrap(),
                "run",
                "--coordinator",
                ws_url,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawning hosting-gpu-agent");

        Self {
            child,
            base_dir,
            state_dir,
            cache_dir,
        }
    }

    async fn stop(mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
        if timeout(Duration::from_secs(6), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
        let _ = std::fs::remove_dir_all(&self.base_dir);
    }
}

impl Drop for AgentProc {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        let _ = std::fs::remove_dir_all(&self.base_dir);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn reconnects_reuse_detected_and_saved_engine_probes() {
    use std::os::unix::fs::PermissionsExt;

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let agent = AgentProc::spawn_with(&format!("ws://{addr}/api/agent"), "probe-cache", |cmd, base| {
        for name in ["blender", "saved-blender", "python3"] {
            let path = base.join(name);
            std::fs::write(
                &path,
                format!("#!/bin/sh\nprintf '%s\\n' '{name}' >> \"$HOSTING_GPU_PROBE_LOG\"\nprintf 'Blender 5.3.0\\n'\n"),
            ).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let saved = serde_json::json!([{"engine": "blender", "path": base.join("saved-blender")}]);
        std::fs::write(base.join("state").join("engines.json"), saved.to_string()).unwrap();
        cmd.env("PATH", base)
            .env("HOSTING_GPU_PROBE_LOG", base.join("probes.log"));
    });
    let probe_log = agent.base_dir.join("probes.log");
    for _ in 0..3 {
        let (socket, _) = timeout(Duration::from_secs(5), listener.accept())
            .await
            .expect("waiting for connection attempt")
            .unwrap();
        drop(socket);
        assert_eq!(
            std::fs::read_to_string(&probe_log).unwrap(),
            "blender\nsaved-blender\npython3\n"
        );
    }
    agent.stop().await;
}

/// Checks `pgrep -af blender` for any blender process referencing `work_root`.
fn stray_blender_processes(work_root: &Path) -> Vec<String> {
    let needle = work_root.to_string_lossy();
    let out = StdCommand::new("pgrep")
        .args(["-af", "blender"])
        .output()
        .expect("running pgrep -af blender");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|line| line.contains(needle.as_ref()))
        .map(ToString::to_string)
        .collect()
}

/// Verifies `bytes` is a valid PNG with expected `(width, height)` in IHDR and an IEND chunk.
fn assert_valid_png(bytes: &[u8], expected_width: u32, expected_height: u32) {
    assert!(bytes.len() > 33, "PNG too small: {} bytes", bytes.len());
    assert_eq!(
        &bytes[..8],
        b"\x89PNG\r\n\x1a\n",
        "invalid PNG magic signature"
    );
    assert_eq!(&bytes[12..16], b"IHDR", "missing IHDR chunk");
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    assert_eq!((width, height), (expected_width, expected_height));
    assert!(
        bytes.windows(4).any(|w| w == b"IDAT"),
        "missing PNG IDAT chunk"
    );
    assert!(
        bytes.windows(4).any(|w| w == b"IEND"),
        "missing PNG IEND chunk"
    );
}

fn make_assignment(
    blend_file: &str,
    inputs: Vec<InputFile>,
    frames: Vec<i32>,
) -> TaskAssignment {
    TaskAssignment {
        tasks_per_gpu: 1,
        task_id: TaskId(Uuid::new_v4()),
        job_id: JobId(Uuid::new_v4()),
        attempt: 1,
        gpu_index: 0,
        inputs,
        payload: TaskPayload::Blender {
            blend_file: blend_file.into(),
            scene: None,
            frames,
            format: "PNG".into(),
            device: CyclesDevice::Auto,
            render_engine: None,
            samples: None,
            resolution: None,
            python_script: None,
        },
    }
}

#[tokio::test]
async fn renders_four_frames_on_gpu_and_uploads_verified_pngs() {
    let _gpu = GPU_LOCK.lock().await;
    let mut coord = FakeCoordinator::start().await;
    let (blend_hash, blend_size) = coord.put_blob(fast_scene_bytes().await.to_vec()).await;

    let agent = AgentProc::spawn(&coord.ws_url, "render4");

    // Wait for Hello and confirm Blender was detected.
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    match hello {
        AgentMessage::Hello { spec, paused, .. } => {
            assert!(!paused);
            assert!(
                spec.engines.iter().any(|e| e.engine == Engine::Blender),
                "expected detected Blender in Hello spec: {:?}",
                spec.engines
            );
        }
        other => panic!("expected Hello first, got {other:?}"),
    }

    let assignment = make_assignment(
        "scene.blend",
        vec![InputFile {
            rel_path: "scene.blend".into(),
            hash: blend_hash.clone(),
            size_bytes: blend_size,
        }],
        vec![1, 2, 3, 4],
    );
    let task_id = assignment.task_id;
    coord.send(CoordinatorMessage::AssignTask { assignment });

    let mut saw_started = false;
    let mut progress_events: Vec<(u32, Option<f32>)> = Vec::new();
    let mut log_batches = 0usize;
    let mut all_logs = Vec::new();
    let outputs: Vec<OutputFile>;

    loop {
        let (_, msg) = coord.recv(Duration::from_secs(60)).await;
        match msg {
            AgentMessage::TaskStarted {
                task_id: id,
                attempt,
            } => {
                assert_eq!(id, task_id);
                assert_eq!(attempt, 1);
                saw_started = true;
            }
            AgentMessage::TaskProgress {
                task_id: id,
                attempt,
                frames_done,
                frame_progress,
            } => {
                assert_eq!(id, task_id);
                assert_eq!(attempt, 1);
                progress_events.push((frames_done, frame_progress));
            }
            AgentMessage::TaskLog {
                task_id: id,
                attempt,
                lines,
            } => {
                assert_eq!(id, task_id);
                assert_eq!(attempt, 1);
                assert!(!lines.is_empty());
                log_batches += 1;
                all_logs.extend(lines);
            }
            AgentMessage::TaskFinished {
                task_id: id,
                attempt,
                outcome,
            } => {
                assert_eq!(id, task_id);
                assert_eq!(attempt, 1);
                match outcome {
                    TaskOutcome::Succeeded { outputs: files } => {
                        outputs = files;
                        break;
                    }
                    other => panic!("expected Succeeded, got {other:?}"),
                }
            }
            AgentMessage::Telemetry { .. } => {}
            other => panic!("unexpected agent message: {other:?}"),
        }
    }

    assert!(saw_started, "missing TaskStarted");
    assert!(log_batches >= 1, "expected at least one TaskLog batch");
    assert!(
        progress_events.iter().any(|(done, _)| *done == 4),
        "expected progress reaching 4 frames done, got {progress_events:?}"
    );
    assert!(
        all_logs.iter().any(|l| l.contains("OptiX") || l.contains("Cycles")),
        "expected Cycles/OptiX output in logs"
    );

    assert_eq!(outputs.len(), 4, "expected 4 output frames: {outputs:?}");
    for (idx, out) in outputs.iter().enumerate() {
        let frame = (idx + 1) as i32;
        assert_eq!(out.frame, Some(frame));
        assert_eq!(out.rel_path, format!("frame_{frame:05}.png"));
        let blob = coord
            .get_blob(&out.hash)
            .await
            .unwrap_or_else(|| panic!("output blob {} not uploaded", out.hash.0));
        assert_eq!(blob.len() as u64, out.size_bytes);
        assert_eq!(sha256_hex(&blob), out.hash);
        assert_valid_png(&blob, 640, 360);
    }

    // Verify input blob was cached and work dir was cleaned up.
    let cached_blend = agent
        .cache_dir
        .join("blobs")
        .join(&blend_hash.0[..2])
        .join(&blend_hash.0[2..]);
    assert!(cached_blend.is_file(), "input blob not cached at expected path");
    let work_dir = agent.state_dir.join("work").join(format!("{}-1", task_id.0));
    assert!(!work_dir.exists(), "work dir was not cleaned up");

    eprintln!(
        "[verify 1] 4-frame GPU render succeeded: logs={log_batches} batches ({} lines), progress={progress_events:?}, outputs={:?}",
        all_logs.len(),
        outputs
            .iter()
            .map(|o| format!("{} ({} B, {})", o.rel_path, o.size_bytes, &o.hash.0[..12]))
            .collect::<Vec<_>>()
    );

    agent.stop().await;
}

#[tokio::test]
async fn cancel_task_mid_render_kills_blender_within_5s_and_refuses_busy_gpu() {
    let _gpu = GPU_LOCK.lock().await;
    let mut coord = FakeCoordinator::start().await;
    let (blend_hash, blend_size) = coord.put_blob(slow_scene_bytes().await.to_vec()).await;

    let agent = AgentProc::spawn(&coord.ws_url, "cancel");
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    assert!(matches!(hello, AgentMessage::Hello { .. }));

    let assignment = make_assignment(
        "slow.blend",
        vec![InputFile {
            rel_path: "slow.blend".into(),
            hash: blend_hash.clone(),
            size_bytes: blend_size,
        }],
        (1..=20).collect(),
    );
    let task_id = assignment.task_id;
    coord.send(CoordinatorMessage::AssignTask { assignment });

    // Wait until Blender has started AND is actively rendering on the GPU.
    let mut saw_started = false;
    loop {
        let (_, msg) = coord.recv(Duration::from_secs(15)).await;
        match msg {
            AgentMessage::TaskStarted { task_id: id, attempt: 1 } if id == task_id => {
                saw_started = true;
            }
            AgentMessage::TaskProgress { task_id: id, attempt: 1, .. } if id == task_id && saw_started => {
                break;
            }
            _ => {}
        }
    }

    // A second task assigned to the same busy GPU must be refused immediately.
    let second = make_assignment("other.blend", vec![], vec![1]);
    let second_id = second.task_id;
    coord.send(CoordinatorMessage::AssignTask { assignment: second });

    loop {
        let (_, msg) = coord.recv(Duration::from_secs(5)).await;
        if let AgentMessage::TaskFinished {
            task_id: id,
            attempt: 1,
            outcome,
        } = msg
            && id == second_id
        {
            assert_eq!(
                outcome,
                TaskOutcome::Failed {
                    error: "gpu busy".into()
                }
            );
            break;
        }
    }

    // Cancel the running render and verify it exits within 5 seconds.
    let cancel_sent_at = Instant::now();
    coord.send(CoordinatorMessage::CancelTask {
        task_id,
        attempt: 1,
    });

    let elapsed = loop {
        let (at, msg) = coord.recv(Duration::from_secs(6)).await;
        if let AgentMessage::TaskFinished {
            task_id: id,
            attempt: 1,
            outcome,
        } = msg
            && id == task_id
        {
            assert_eq!(outcome, TaskOutcome::Cancelled);
            break at.saturating_duration_since(cancel_sent_at);
        }
    };

    assert!(
        elapsed <= Duration::from_secs(5),
        "CancelTask took {elapsed:?} (> 5 s)"
    );

    let work_root = agent.state_dir.join("work");
    let stray = stray_blender_processes(&work_root);
    assert!(stray.is_empty(), "stray blender processes remain: {stray:?}");
    assert!(
        !work_root.join(format!("{}-1", task_id.0)).exists(),
        "work dir was not removed after cancel"
    );

    eprintln!(
        "[verify 2] CancelTask killed Blender in {:?}; busy GPU refused; stray blender processes: {}",
        elapsed,
        stray.len()
    );

    agent.stop().await;
}

#[tokio::test]
async fn cli_pause_mid_render_kills_blender_and_reports_cancelled() {
    let _gpu = GPU_LOCK.lock().await;
    let mut coord = FakeCoordinator::start().await;
    let (blend_hash, blend_size) = coord.put_blob(slow_scene_bytes().await.to_vec()).await;

    let agent = AgentProc::spawn(&coord.ws_url, "pause");
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    assert!(matches!(hello, AgentMessage::Hello { .. }));

    let assignment = make_assignment(
        "slow.blend",
        vec![InputFile {
            rel_path: "slow.blend".into(),
            hash: blend_hash,
            size_bytes: blend_size,
        }],
        (1..=20).collect(),
    );
    let task_id = assignment.task_id;
    coord.send(CoordinatorMessage::AssignTask { assignment });

    // Wait until Blender has started AND is actively rendering on the GPU.
    let mut saw_started = false;
    loop {
        let (_, msg) = coord.recv(Duration::from_secs(15)).await;
        match msg {
            AgentMessage::TaskStarted { task_id: id, attempt: 1 } if id == task_id => {
                saw_started = true;
            }
            AgentMessage::TaskProgress { task_id: id, attempt: 1, .. } if id == task_id && saw_started => {
                break;
            }
            _ => {}
        }
    }

    // Pause the agent via the real CLI subcommand.
    let pause_at = Instant::now();
    let status = StdCommand::new(env!("CARGO_BIN_EXE_hosting-gpu-agent"))
        .args(["--state-dir", agent.state_dir.to_str().unwrap(), "pause"])
        .status()
        .expect("running hosting-gpu-agent pause");
    assert!(status.success(), "pause command failed");

    let mut saw_paused = false;
    let mut cancelled_after = None;
    while !saw_paused || cancelled_after.is_none() {
        let (at, msg) = coord.recv(Duration::from_secs(7)).await;
        match msg {
            AgentMessage::PausedChanged { paused: true } => saw_paused = true,
            AgentMessage::TaskFinished {
                task_id: id,
                attempt: 1,
                outcome,
            } if id == task_id => {
                assert_eq!(outcome, TaskOutcome::Cancelled);
                cancelled_after = Some(at.saturating_duration_since(pause_at));
            }
            _ => {}
        }
    }

    let elapsed = cancelled_after.unwrap();
    // Local pause is polled at 1 Hz, then kill completes within 5 s.
    assert!(
        elapsed <= Duration::from_secs(6),
        "pause took {elapsed:?} to cancel task"
    );

    let work_root = agent.state_dir.join("work");
    let stray = stray_blender_processes(&work_root);
    assert!(stray.is_empty(), "stray blender processes remain: {stray:?}");
    assert!(
        !work_root.join(format!("{}-1", task_id.0)).exists(),
        "work dir was not removed after pause"
    );

    eprintln!(
        "[verify 3] `hosting-gpu-agent pause` reported PausedChanged + Cancelled in {:?}; stray blender processes: {}",
        elapsed,
        stray.len()
    );

    agent.stop().await;
}

#[tokio::test]
async fn broken_blend_path_reports_failed_with_log_tail() {
    let _gpu = GPU_LOCK.lock().await;
    let mut coord = FakeCoordinator::start().await;
    let agent = AgentProc::spawn(&coord.ws_url, "broken");

    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    assert!(matches!(hello, AgentMessage::Hello { .. }));

    let assignment = make_assignment("missing/nonexistent.blend", vec![], vec![1]);
    let task_id = assignment.task_id;
    coord.send(CoordinatorMessage::AssignTask { assignment });

    let mut saw_started = false;
    let error = loop {
        let (_, msg) = coord.recv(Duration::from_secs(20)).await;
        match msg {
            AgentMessage::TaskStarted {
                task_id: id,
                attempt: 1,
            } if id == task_id => saw_started = true,
            AgentMessage::TaskFinished {
                task_id: id,
                attempt: 1,
                outcome,
            } if id == task_id => match outcome {
                TaskOutcome::Failed { error } => break error,
                other => panic!("expected Failed, got {other:?}"),
            },
            _ => {}
        }
    };

    assert!(saw_started, "expected TaskStarted before Blender exited");
    assert!(
        error.contains("exited with status"),
        "expected exit status in error: {error}"
    );
    assert!(
        error.contains("Cannot read file") || error.contains("No such file"),
        "expected Blender log tail in error: {error}"
    );
    assert!(
        !agent
            .state_dir
            .join("work")
            .join(format!("{}-1", task_id.0))
            .exists(),
        "work dir was not removed after failure"
    );

    eprintln!("[verify 4] broken .blend reported Failed:\n{error}");

    agent.stop().await;
}

#[tokio::test]
async fn telemetry_keeps_arriving_at_1hz_during_a_render() {
    let _gpu = GPU_LOCK.lock().await;
    let mut coord = FakeCoordinator::start().await;
    let (blend_hash, blend_size) = coord.put_blob(slow_scene_bytes().await.to_vec()).await;

    let agent = AgentProc::spawn(&coord.ws_url, "telemetry");
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    assert!(matches!(hello, AgentMessage::Hello { .. }));

    // 15 frames of 512 samples runs for ~5 seconds on RTX 4070 Ti SUPER, denoising on the GPU.
    let assignment = make_assignment(
        "slow.blend",
        vec![InputFile {
            rel_path: "slow.blend".into(),
            hash: blend_hash,
            size_bytes: blend_size,
        }],
        (1..=15).collect(),
    );
    let task_id = assignment.task_id;
    coord.send(CoordinatorMessage::AssignTask { assignment });

    let mut started_at = None;
    let mut telemetry_times: Vec<Instant> = Vec::new();
    let finished_at = loop {
        let (at, msg) = coord.recv(Duration::from_secs(60)).await;
        match msg {
            AgentMessage::TaskStarted {
                task_id: id,
                attempt: 1,
            } if id == task_id => {
                started_at = Some(at);
            }
            AgentMessage::Telemetry { .. } => {
                if started_at.is_some() {
                    telemetry_times.push(at);
                }
            }
            AgentMessage::TaskFinished {
                task_id: id,
                attempt: 1,
                outcome: TaskOutcome::Succeeded { outputs },
            } if id == task_id => {
                assert_eq!(outputs.len(), 15);
                break at;
            }
            AgentMessage::TaskFinished { outcome, .. } => {
                panic!("expected Succeeded, got {outcome:?}");
            }
            _ => {}
        }
    };

    let render_duration = finished_at.saturating_duration_since(started_at.unwrap());
    assert!(
        telemetry_times.len() >= 3,
        "expected >= 3 telemetry samples during {:?} render, got {}",
        render_duration,
        telemetry_times.len()
    );
    let gaps: Vec<Duration> = telemetry_times
        .windows(2)
        .map(|w| w[1].saturating_duration_since(w[0]))
        .collect();
    for gap in &gaps {
        assert!(
            *gap <= Duration::from_millis(2000),
            "telemetry stalled during render: gap={gap:?}, all gaps={gaps:?}"
        );
    }

    eprintln!(
        "[verify 5] {} telemetry samples arrived during {:?} render; gaps={:?}",
        telemetry_times.len(),
        render_duration,
        gaps
    );

    agent.stop().await;
}

#[tokio::test]
async fn losing_coordinator_connection_kills_blender() {
    let _gpu = GPU_LOCK.lock().await;
    let mut coord = FakeCoordinator::start().await;
    let (blend_hash, blend_size) = coord.put_blob(slow_scene_bytes().await.to_vec()).await;

    let agent = AgentProc::spawn(&coord.ws_url, "disconnect");
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    assert!(matches!(hello, AgentMessage::Hello { .. }));

    let assignment = make_assignment(
        "slow.blend",
        vec![InputFile {
            rel_path: "slow.blend".into(),
            hash: blend_hash,
            size_bytes: blend_size,
        }],
        (1..=20).collect(),
    );
    let task_id = assignment.task_id;
    coord.send(CoordinatorMessage::AssignTask { assignment });

    // Wait until Blender has started AND is actively rendering on the GPU.
    let mut saw_started = false;
    loop {
        let (_, msg) = coord.recv(Duration::from_secs(15)).await;
        match msg {
            AgentMessage::TaskStarted { task_id: id, attempt: 1 } if id == task_id => {
                saw_started = true;
            }
            AgentMessage::TaskProgress { task_id: id, attempt: 1, .. } if id == task_id && saw_started => {
                break;
            }
            _ => {}
        }
    }

    let work_root = agent.state_dir.join("work");
    let disconnected_at = Instant::now();
    coord.force_disconnect();

    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if stray_blender_processes(&work_root).is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "blender still alive after disconnect: {:?}",
            stray_blender_processes(&work_root)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    eprintln!(
        "[verify 6] disconnect killed Blender in {:?}",
        disconnected_at.elapsed()
    );

    agent.stop().await;
}

#[cfg(windows)]
#[tokio::test]
async fn powershell_workload_runs_natively_and_uploads_output() {
    let mut coord = FakeCoordinator::start().await;
    let agent = AgentProc::spawn(&coord.ws_url, "powershell");
    let (_, hello) = coord.recv(Duration::from_secs(30)).await;
    let AgentMessage::Hello { spec, .. } = hello else {
        panic!("expected Hello, got {hello:?}");
    };
    assert!(spec.capabilities.powershell);

    let task_id = TaskId(Uuid::new_v4());
    coord.send(CoordinatorMessage::AssignTask {
        assignment: TaskAssignment {
            tasks_per_gpu: 1,
            task_id,
            job_id: JobId(Uuid::new_v4()),
            attempt: 1,
            gpu_index: 0,
            inputs: vec![],
            payload: TaskPayload::Powershell {
                script: r#"
$value = "${env:GREETING}: café"
if ((Get-Location).Path -ne $env:WORK_DIR) { exit 17 }
[IO.File]::WriteAllText((Join-Path $env:OUT_DIR 'result.txt'), $value)
Write-Output 'powershell-ok'
"#
                .into(),
                env: vec![EnvVar {
                    key: "GREETING".into(),
                    value: "hello".into(),
                }],
                task_index: 0,
                task_count: 1,
                whole_host: false,
            },
        },
    });
    let mut logs = Vec::new();
    let outputs = loop {
        let (_, msg) = coord.recv(Duration::from_secs(30)).await;
        match msg {
            AgentMessage::TaskLog {
                task_id: id, lines, ..
            } if id == task_id => logs.extend(lines),
            AgentMessage::TaskFinished {
                task_id: id, outcome, ..
            } if id == task_id => {
                match outcome {
                    TaskOutcome::Succeeded { outputs } => break outputs,
                    other => panic!("expected PowerShell to succeed, got {other:?}; logs: {logs:?}"),
                }
            }
            _ => {}
        }
    };

    assert!(logs.iter().any(|line| line.contains("powershell-ok")));
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].rel_path, "result.txt");
    assert_eq!(
        coord.get_blob(&outputs[0].hash).await.unwrap(),
        "hello: café".as_bytes()
    );
    eprintln!("Windows PowerShell output: powershell-ok; uploaded result.txt matched hello: café");
    agent.stop().await;
}

#[tokio::test]
async fn command_workload_streams_progress_logs_and_uploads_nested_outputs() {
    let mut coord = FakeCoordinator::start().await;
    let input_bytes = b"hello from staged input\n".to_vec();
    let (input_hash, input_size) = coord.put_blob(input_bytes.clone()).await;

    let agent = AgentProc::spawn(&coord.ws_url, "command");
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    match hello {
        AgentMessage::Hello { spec, .. } => {
            assert!(
                spec.capabilities.python.is_some(),
                "expected python3 capability to be detected: {:?}",
                spec.capabilities
            );
        }
        other => panic!("expected Hello first, got {other:?}"),
    }

    let script = r#"
python3 - <<'PY'
import os, pathlib, time

work = pathlib.Path(os.environ["WORK_DIR"])
out = pathlib.Path(os.environ["OUT_DIR"])
staged = (work / "data/input.txt").read_text()
assert staged == "hello from staged input\n", f"unexpected staged input: {staged!r}"
assert os.environ["TASK_INDEX"] == "2"
assert os.environ["TASK_COUNT"] == "5"
assert os.environ["CUSTOM_GREETING"] == "phase3"
assert len(os.environ["JOB_ID"]) == 36

print("PROGRESS: 25", flush=True)
time.sleep(0.05)
print("PROGRESS: 0.75", flush=True)
(out / "summary.txt").write_text(f"greeting={os.environ['CUSTOM_GREETING']} idx={os.environ['TASK_INDEX']}\n")
nested = out / "nested" / "sub"
nested.mkdir(parents=True, exist_ok=True)
(nested / "result.json").write_text('{"ok": true}\n')
print("PROGRESS: 100", flush=True)
print("command done", flush=True)
PY
"#;

    let job_id = JobId(Uuid::new_v4());
    let task_id = TaskId(Uuid::new_v4());
    let assignment = TaskAssignment {
        tasks_per_gpu: 1,
        task_id,
        job_id,
        attempt: 1,
        gpu_index: 0,
        inputs: vec![InputFile {
            rel_path: "data/input.txt".into(),
            hash: input_hash,
            size_bytes: input_size,
        }],
        payload: TaskPayload::Command {
            script: script.into(),
            env: vec![EnvVar {
                key: "CUSTOM_GREETING".into(),
                value: "phase3".into(),
            }],
            task_index: 2,
            task_count: 5,
            whole_host: false,
        },
    };
    coord.send(CoordinatorMessage::AssignTask { assignment });

    let mut saw_started = false;
    let mut progress_values: Vec<(u32, Option<f32>)> = Vec::new();
    let mut all_logs: Vec<String> = Vec::new();
    let outputs = loop {
        let (_, msg) = coord.recv(Duration::from_secs(30)).await;
        match msg {
            AgentMessage::TaskStarted {
                task_id: id,
                attempt: 1,
            } if id == task_id => saw_started = true,
            AgentMessage::TaskProgress {
                task_id: id,
                attempt: 1,
                frames_done,
                frame_progress,
            } if id == task_id => progress_values.push((frames_done, frame_progress)),
            AgentMessage::TaskLog {
                task_id: id,
                attempt: 1,
                lines,
            } if id == task_id => all_logs.extend(lines),
            AgentMessage::TaskFinished {
                task_id: id,
                attempt: 1,
                outcome,
            } if id == task_id => match outcome {
                TaskOutcome::Succeeded { outputs } => break outputs,
                other => panic!("expected Succeeded, got {other:?}"),
            },
            AgentMessage::Telemetry { .. } => {}
            other => panic!("unexpected agent message: {other:?}"),
        }
    };

    assert!(saw_started, "missing TaskStarted");
    assert!(
        all_logs.iter().any(|l| l.contains("command done")),
        "expected command log output, got {all_logs:?}"
    );
    assert!(
        !progress_values.is_empty(),
        "expected TaskProgress updates from PROGRESS: lines"
    );
    assert!(
        progress_values.iter().all(|(done, _)| *done == 0),
        "expected frames_done == 0 for Command workload: {progress_values:?}"
    );
    assert!(
        progress_values
            .iter()
            .any(|(_, p)| p.is_some_and(|v| (v - 0.25).abs() < 1e-4)),
        "expected 0.25 progress update, got {progress_values:?}"
    );
    assert!(
        progress_values
            .iter()
            .any(|(_, p)| p.is_some_and(|v| (v - 1.0).abs() < 1e-4)),
        "expected 1.0 final progress update, got {progress_values:?}"
    );

    assert_eq!(outputs.len(), 2, "expected 2 output files: {outputs:?}");
    let by_path: HashMap<&str, &OutputFile> =
        outputs.iter().map(|o| (o.rel_path.as_str(), o)).collect();

    let summary = by_path
        .get("summary.txt")
        .expect("missing summary.txt output");
    assert_eq!(summary.frame, None);
    let summary_bytes = coord
        .get_blob(&summary.hash)
        .await
        .expect("summary.txt blob not uploaded");
    assert_eq!(summary_bytes, b"greeting=phase3 idx=2\n");
    assert_eq!(sha256_hex(&summary_bytes), summary.hash);

    let nested = by_path
        .get("nested/sub/result.json")
        .expect("missing nested/sub/result.json output");
    assert_eq!(nested.frame, None);
    let nested_bytes = coord
        .get_blob(&nested.hash)
        .await
        .expect("nested result.json blob not uploaded");
    assert_eq!(nested_bytes, b"{\"ok\": true}\n");
    assert_eq!(sha256_hex(&nested_bytes), nested.hash);

    assert!(
        !agent
            .state_dir
            .join("work")
            .join(format!("{}-1", task_id.0))
            .exists(),
        "work dir was not removed after command task"
    );

    agent.stop().await;
}

#[tokio::test]
async fn blender_overrides_samples_and_resolution() {
    let _gpu = GPU_LOCK.lock().await;
    let mut coord = FakeCoordinator::start().await;
    let (blend_hash, blend_size) = coord.put_blob(fast_scene_bytes().await.to_vec()).await;

    let agent = AgentProc::spawn(&coord.ws_url, "blender-overrides");
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    assert!(matches!(hello, AgentMessage::Hello { .. }));

    let task_id = TaskId(Uuid::new_v4());
    let assignment = TaskAssignment {
        tasks_per_gpu: 1,
        task_id,
        job_id: JobId(Uuid::new_v4()),
        attempt: 1,
        gpu_index: 0,
        inputs: vec![InputFile {
            rel_path: "scene.blend".into(),
            hash: blend_hash,
            size_bytes: blend_size,
        }],
        payload: TaskPayload::Blender {
            blend_file: "scene.blend".into(),
            scene: None,
            frames: vec![1],
            format: "PNG".into(),
            device: CyclesDevice::Auto,
            render_engine: Some("CYCLES".into()),
            samples: Some(4),
            resolution: Some([320, 180]),
            python_script: None,
        },
    };
    coord.send(CoordinatorMessage::AssignTask { assignment });

    let outputs = loop {
        let (_, msg) = coord.recv(Duration::from_secs(60)).await;
        if let AgentMessage::TaskFinished {
            task_id: id,
            attempt: 1,
            outcome,
        } = msg
            && id == task_id
        {
            match outcome {
                TaskOutcome::Succeeded { outputs } => break outputs,
                other => panic!("expected Succeeded, got {other:?}"),
            }
        }
    };

    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].frame, Some(1));
    assert_eq!(outputs[0].rel_path, "frame_00001.png");
    let blob = coord
        .get_blob(&outputs[0].hash)
        .await
        .expect("output blob not uploaded");
    assert_eq!(sha256_hex(&blob), outputs[0].hash);
    assert_valid_png(&blob, 320, 180);

    agent.stop().await;
}

#[tokio::test]
async fn whole_host_task_refuses_other_gpu_slot_and_cancels_cleanly() {
    let mut coord = FakeCoordinator::start().await;
    let agent = AgentProc::spawn(&coord.ws_url, "whole-host");
    let (_, hello) = coord.recv(Duration::from_secs(10)).await;
    assert!(matches!(hello, AgentMessage::Hello { .. }));

    let whole_id = TaskId(Uuid::new_v4());
    coord.send(CoordinatorMessage::AssignTask {
        assignment: TaskAssignment {
            tasks_per_gpu: 1,
            task_id: whole_id,
            job_id: JobId(Uuid::new_v4()),
            attempt: 1,
            gpu_index: 0,
            inputs: vec![],
            payload: TaskPayload::Command {
                script: "sleep 30".into(),
                env: vec![],
                task_index: 0,
                task_count: 1,
                whole_host: true,
            },
        },
    });

    loop {
        let (_, msg) = coord.recv(Duration::from_secs(10)).await;
        if matches!(msg, AgentMessage::TaskStarted { task_id, attempt: 1 } if task_id == whole_id)
        {
            break;
        }
    }

    // Assigning another task even on a different GPU slot must be refused while whole_host runs.
    let other_id = TaskId(Uuid::new_v4());
    coord.send(CoordinatorMessage::AssignTask {
        assignment: TaskAssignment {
            tasks_per_gpu: 1,
            task_id: other_id,
            job_id: JobId(Uuid::new_v4()),
            attempt: 1,
            gpu_index: 1,
            inputs: vec![],
            payload: TaskPayload::Command {
                script: "echo should-not-run".into(),
                env: vec![],
                task_index: 0,
                task_count: 1,
                whole_host: false,
            },
        },
    });

    loop {
        let (_, msg) = coord.recv(Duration::from_secs(5)).await;
        if let AgentMessage::TaskFinished {
            task_id,
            attempt: 1,
            outcome,
        } = msg
            && task_id == other_id
        {
            match outcome {
                TaskOutcome::Failed { error } => {
                    assert!(
                        error.contains("host busy"),
                        "expected host busy error, got {error:?}"
                    );
                }
                other => panic!("expected Failed(host busy), got {other:?}"),
            }
            break;
        }
    }

    coord.send(CoordinatorMessage::CancelTask {
        task_id: whole_id,
        attempt: 1,
    });
    loop {
        let (_, msg) = coord.recv(Duration::from_secs(6)).await;
        if let AgentMessage::TaskFinished {
            task_id,
            attempt: 1,
            outcome,
        } = msg
            && task_id == whole_id
        {
            assert_eq!(outcome, TaskOutcome::Cancelled);
            break;
        }
    }

    agent.stop().await;
}
