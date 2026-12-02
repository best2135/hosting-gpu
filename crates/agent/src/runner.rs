//! Runs one task attempt: stages blobs, spawns Blender, streams logs and
//! progress, uploads outputs, and cleans up the work directory.

use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::Context;
use protocol::{
    AgentMessage, BlobHash, CyclesDevice, InputFile, OutputFile, TaskAssignment, TaskId,
    TaskOutcome, TaskPayload,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, watch},
    time::{Instant, MissedTickBehavior},
};
use tracing::{info, warn};

use crate::{
    blobs::{BlobStore, hash_file},
    state::StateDir,
};

const LOG_FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);
const KILL_GRACE_PERIOD: Duration = Duration::from_secs(5);
const FAILURE_TAIL_LINES: usize = 50;
/// Keep `TaskLog` frames comfortably below `protocol::MAX_MESSAGE_BYTES` (256 KiB).
const LOG_BATCH_MAX_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// Coordinator sent `CancelTask` or the host was paused.
    ReportCancelled,
    /// Coordinator connection dropped; stop the engine without sending a final frame.
    Disconnect,
}

#[derive(Debug)]
pub enum TaskEvent {
    Message(AgentMessage),
    Done {
        gpu_index: u32,
        task_id: TaskId,
        attempt: u32,
        outcome: Option<TaskOutcome>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlenderEvent {
    Saved,
    Sample { done: u32, total: u32 },
    FrameTime,
}

/// Runs `assignment` to completion, emitting `TaskEvent`s to the session.
pub async fn run_task(
    assignment: TaskAssignment,
    blender_path: Option<PathBuf>,
    blobs: BlobStore,
    state: StateDir,
    events: mpsc::UnboundedSender<TaskEvent>,
    mut cancel_rx: watch::Receiver<Option<CancelReason>>,
) {
    let task_id = assignment.task_id;
    let attempt = assignment.attempt;
    let gpu_index = assignment.gpu_index;

    let outcome = run_attempt(
        &assignment,
        blender_path.as_deref(),
        &blobs,
        &state,
        &events,
        &mut cancel_rx,
    )
    .await;

    let _ = events.send(TaskEvent::Done {
        gpu_index,
        task_id,
        attempt,
        outcome,
    });
}

async fn run_attempt(
    assignment: &TaskAssignment,
    blender_path: Option<&Path>,
    blobs: &BlobStore,
    state: &StateDir,
    events: &mpsc::UnboundedSender<TaskEvent>,
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
) -> Option<TaskOutcome> {
    if let Some(reason) = *cancel_rx.borrow() {
        return outcome_for_cancel(reason);
    }

    let TaskPayload::Blender {
        blend_file,
        scene,
        frames,
        format,
        device,
    } = &assignment.payload;

    let Some(blender_path) = blender_path else {
        return Some(TaskOutcome::Failed {
            error: "blender engine is not installed on this host".into(),
        });
    };

    if frames.is_empty() {
        return Some(TaskOutcome::Failed {
            error: "task payload has no frames to render".into(),
        });
    }

    let blend_rel = match validate_rel_path(blend_file) {
        Ok(p) => p,
        Err(e) => {
            return Some(TaskOutcome::Failed {
                error: format!("invalid blend_file path: {e:#}"),
            });
        }
    };

    let work = match WorkDirGuard::create(state.work_dir(assignment.task_id, assignment.attempt))
        .await
    {
        Ok(w) => w,
        Err(e) => {
            return Some(TaskOutcome::Failed {
                error: format!("creating work directory: {e:#}"),
            });
        }
    };

    if let Err(outcome) = stage_inputs(&assignment.inputs, blobs, work.path(), cancel_rx).await {
        work.remove().await;
        return outcome;
    }

    let args = blender_args(
        work.path(),
        &blend_rel,
        scene.as_deref(),
        format,
        *device,
        frames,
    );

    let mut cmd = Command::new(blender_path);
    cmd.args(&args)
        .env("CUDA_VISIBLE_DEVICES", assignment.gpu_index.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            work.remove().await;
            return Some(TaskOutcome::Failed {
                error: format!("spawning blender ({}): {e}", blender_path.display()),
            });
        }
    };

    info!(
        task = %assignment.task_id.0,
        attempt = assignment.attempt,
        gpu = assignment.gpu_index,
        pid = child.id(),
        "blender started"
    );

    let _ = events.send(TaskEvent::Message(AgentMessage::TaskStarted {
        task_id: assignment.task_id,
        attempt: assignment.attempt,
    }));

    let run_result = monitor_blender(
        &mut child,
        assignment.task_id,
        assignment.attempt,
        events,
        cancel_rx,
    )
    .await;

    let outcome = match run_result {
        MonitorResult::Cancelled(reason) => outcome_for_cancel(reason),
        MonitorResult::Exited { status, tail } => {
            if status.success() {
                match collect_and_upload_outputs(&work.out_dir(), blobs, cancel_rx).await {
                    UploadResult::Uploaded(outputs) => Some(TaskOutcome::Succeeded { outputs }),
                    UploadResult::Cancelled(reason) => outcome_for_cancel(reason),
                    UploadResult::Failed(e) => Some(TaskOutcome::Failed {
                        error: format!("uploading outputs: {e:#}"),
                    }),
                }
            } else {
                Some(TaskOutcome::Failed {
                    error: format_failure(status, &tail),
                })
            }
        }
        MonitorResult::Error(e) => Some(TaskOutcome::Failed {
            error: format!("monitoring blender: {e:#}"),
        }),
    };

    work.remove().await;
    outcome
}

fn outcome_for_cancel(reason: CancelReason) -> Option<TaskOutcome> {
    match reason {
        CancelReason::ReportCancelled => Some(TaskOutcome::Cancelled),
        CancelReason::Disconnect => None,
    }
}

async fn stage_inputs(
    inputs: &[InputFile],
    blobs: &BlobStore,
    work_dir: &Path,
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
) -> Result<(), Option<TaskOutcome>> {
    for input in inputs {
        let rel = validate_rel_path(&input.rel_path).map_err(|e| {
            Some(TaskOutcome::Failed {
                error: format!("invalid input path {:?}: {e:#}", input.rel_path),
            })
        })?;

        let cached = tokio::select! {
            biased;
            reason = wait_cancel(cancel_rx) => return Err(outcome_for_cancel(reason)),
            res = blobs.ensure_blob(&input.hash) => res.map_err(|e| {
                Some(TaskOutcome::Failed {
                    error: format!("downloading input {}: {e:#}", input.rel_path),
                })
            })?,
        };

        let dest = work_dir.join(&rel);
        stage_file(&cached, &dest).await.map_err(|e| {
            Some(TaskOutcome::Failed {
                error: format!("staging input {}: {e:#}", input.rel_path),
            })
        })?;
    }
    Ok(())
}

async fn stage_file(src: &Path, dest: &Path) -> anyhow::Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    if tokio::fs::hard_link(src, dest).await.is_ok() {
        return Ok(());
    }
    tokio::fs::copy(src, dest)
        .await
        .with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
    Ok(())
}

enum MonitorResult {
    Exited {
        status: std::process::ExitStatus,
        tail: Vec<String>,
    },
    Cancelled(CancelReason),
    Error(anyhow::Error),
}

async fn monitor_blender(
    child: &mut Child,
    task_id: TaskId,
    attempt: u32,
    events: &mpsc::UnboundedSender<TaskEvent>,
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
) -> MonitorResult {
    let mut stdout = child.stdout.take().map(BufReader::new);
    let mut stderr = child.stderr.take().map(BufReader::new);
    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();

    let mut pending_logs: Vec<String> = Vec::new();
    let mut pending_log_bytes: usize = 0;
    let mut tail_logs: VecDeque<String> = VecDeque::with_capacity(FAILURE_TAIL_LINES);

    let mut frames_done: u32 = 0;
    let mut frame_progress: Option<f32> = None;
    let mut progress_dirty = false;
    let mut last_progress_sent: Option<Instant> = None;

    let mut flush_tick = tokio::time::interval_at(
        Instant::now() + LOG_FLUSH_INTERVAL,
        LOG_FLUSH_INTERVAL,
    );
    flush_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

    while stdout.is_some() || stderr.is_some() {
        tokio::select! {
            reason = wait_cancel(cancel_rx) => {
                terminate_child(child).await;
                if reason == CancelReason::ReportCancelled {
                    flush_logs(events, task_id, attempt, &mut pending_logs, &mut pending_log_bytes);
                }
                return MonitorResult::Cancelled(reason);
            }
            _ = flush_tick.tick() => {
                flush_logs(events, task_id, attempt, &mut pending_logs, &mut pending_log_bytes);
                if progress_dirty
                    && last_progress_sent.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL)
                {
                    send_progress(events, task_id, attempt, frames_done, frame_progress);
                    progress_dirty = false;
                    last_progress_sent = Some(Instant::now());
                }
            }
            line = read_optional_line(&mut stdout, &mut stdout_buf), if stdout.is_some() => {
                match line {
                    Ok(Some(text)) => handle_line(
                        text,
                        task_id,
                        attempt,
                        events,
                        &mut pending_logs,
                        &mut pending_log_bytes,
                        &mut tail_logs,
                        &mut frames_done,
                        &mut frame_progress,
                        &mut progress_dirty,
                        &mut last_progress_sent,
                    ),
                    Ok(None) => stdout = None,
                    Err(e) => {
                        warn!("reading blender stdout: {e}");
                        stdout = None;
                    }
                }
            }
            line = read_optional_line(&mut stderr, &mut stderr_buf), if stderr.is_some() => {
                match line {
                    Ok(Some(text)) => handle_line(
                        text,
                        task_id,
                        attempt,
                        events,
                        &mut pending_logs,
                        &mut pending_log_bytes,
                        &mut tail_logs,
                        &mut frames_done,
                        &mut frame_progress,
                        &mut progress_dirty,
                        &mut last_progress_sent,
                    ),
                    Ok(None) => stderr = None,
                    Err(e) => {
                        warn!("reading blender stderr: {e}");
                        stderr = None;
                    }
                }
            }
        }
    }

    let status = tokio::select! {
        reason = wait_cancel(cancel_rx) => {
            terminate_child(child).await;
            if reason == CancelReason::ReportCancelled {
                flush_logs(events, task_id, attempt, &mut pending_logs, &mut pending_log_bytes);
            }
            return MonitorResult::Cancelled(reason);
        }
        status = child.wait() => match status {
            Ok(s) => s,
            Err(e) => return MonitorResult::Error(e.into()),
        },
    };

    flush_logs(
        events,
        task_id,
        attempt,
        &mut pending_logs,
        &mut pending_log_bytes,
    );

    MonitorResult::Exited {
        status,
        tail: tail_logs.into_iter().collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_line(
    line: String,
    task_id: TaskId,
    attempt: u32,
    events: &mpsc::UnboundedSender<TaskEvent>,
    pending_logs: &mut Vec<String>,
    pending_log_bytes: &mut usize,
    tail_logs: &mut VecDeque<String>,
    frames_done: &mut u32,
    frame_progress: &mut Option<f32>,
    progress_dirty: &mut bool,
    last_progress_sent: &mut Option<Instant>,
) {
    if tail_logs.len() == FAILURE_TAIL_LINES {
        tail_logs.pop_front();
    }
    tail_logs.push_back(line.clone());

    if !pending_logs.is_empty() && *pending_log_bytes + line.len() > LOG_BATCH_MAX_BYTES {
        flush_logs(events, task_id, attempt, pending_logs, pending_log_bytes);
    }

    match parse_blender_line(&line) {
        Some(BlenderEvent::Saved) => {
            *frames_done += 1;
            *frame_progress = None;
            *progress_dirty = false;
            *last_progress_sent = Some(Instant::now());
            send_progress(events, task_id, attempt, *frames_done, None);
        }
        Some(BlenderEvent::Sample { done, total }) => {
            *frame_progress = Some((done as f32 / total as f32).clamp(0.0, 1.0));
            if last_progress_sent.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) {
                send_progress(events, task_id, attempt, *frames_done, *frame_progress);
                *progress_dirty = false;
                *last_progress_sent = Some(Instant::now());
            } else {
                *progress_dirty = true;
            }
        }
        Some(BlenderEvent::FrameTime) => {
            *frame_progress = None;
        }
        None => {}
    }

    *pending_log_bytes += line.len() + 4;
    pending_logs.push(line);
}

fn flush_logs(
    events: &mpsc::UnboundedSender<TaskEvent>,
    task_id: TaskId,
    attempt: u32,
    pending_logs: &mut Vec<String>,
    pending_log_bytes: &mut usize,
) {
    if pending_logs.is_empty() {
        return;
    }
    let lines = std::mem::take(pending_logs);
    *pending_log_bytes = 0;
    let _ = events.send(TaskEvent::Message(AgentMessage::TaskLog {
        task_id,
        attempt,
        lines,
    }));
}

fn send_progress(
    events: &mpsc::UnboundedSender<TaskEvent>,
    task_id: TaskId,
    attempt: u32,
    frames_done: u32,
    frame_progress: Option<f32>,
) {
    let _ = events.send(TaskEvent::Message(AgentMessage::TaskProgress {
        task_id,
        attempt,
        frames_done,
        frame_progress,
    }));
}

async fn read_optional_line<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut Option<BufReader<R>>,
    buf: &mut Vec<u8>,
) -> std::io::Result<Option<String>> {
    let Some(r) = reader.as_mut() else {
        return Ok(None);
    };
    buf.clear();
    let n = r.read_until(b'\n', buf).await?;
    if n == 0 {
        return Ok(None);
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    Ok(Some(String::from_utf8_lossy(buf).into_owned()))
}

async fn wait_cancel(cancel_rx: &mut watch::Receiver<Option<CancelReason>>) -> CancelReason {
    if let Some(reason) = *cancel_rx.borrow() {
        return reason;
    }
    loop {
        if cancel_rx.changed().await.is_err() {
            return CancelReason::Disconnect;
        }
        if let Some(reason) = *cancel_rx.borrow() {
            return reason;
        }
    }
}

/// Sends SIGTERM to Blender's process group, waits up to 5 s, then SIGKILLs.
async fn terminate_child(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: signaling the process group created by `process_group(0)`.
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGTERM);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child.start_kill();
    }

    if tokio::time::timeout(KILL_GRACE_PERIOD, child.wait())
        .await
        .is_ok()
    {
        return;
    }

    warn!(pid = child.id(), "blender did not exit after SIGTERM; sending SIGKILL");
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: force-killing the process group created by `process_group(0)`.
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

enum UploadResult {
    Uploaded(Vec<OutputFile>),
    Cancelled(CancelReason),
    Failed(anyhow::Error),
}

async fn collect_and_upload_outputs(
    out_dir: &Path,
    blobs: &BlobStore,
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
) -> UploadResult {
    let collected = match collect_outputs(out_dir).await {
        Ok(items) => items,
        Err(e) => return UploadResult::Failed(e),
    };

    let to_upload: Vec<(BlobHash, PathBuf)> = collected
        .iter()
        .map(|(out, path)| (out.hash.clone(), path.clone()))
        .collect();

    tokio::select! {
        biased;
        reason = wait_cancel(cancel_rx) => UploadResult::Cancelled(reason),
        res = blobs.upload_missing(&to_upload) => match res {
            Ok(()) => UploadResult::Uploaded(collected.into_iter().map(|(o, _)| o).collect()),
            Err(e) => UploadResult::Failed(e),
        },
    }
}

async fn collect_outputs(out_dir: &Path) -> anyhow::Result<Vec<(OutputFile, PathBuf)>> {
    let mut results = Vec::new();
    if !tokio::fs::try_exists(out_dir).await? {
        return Ok(results);
    }

    let mut stack = vec![out_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&dir)
            .await
            .with_context(|| format!("reading output dir {}", dir.display()))?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            let file_type = entry.file_type().await?;
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file() {
                let rel = path
                    .strip_prefix(out_dir)
                    .context("stripping output dir prefix")?;
                let rel_path = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                let frame = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(parse_frame_number);
                let (hash, size_bytes) = hash_file(&path).await?;
                results.push((
                    OutputFile {
                        rel_path,
                        frame,
                        hash,
                        size_bytes,
                    },
                    path,
                ));
            }
        }
    }

    results.sort_by(|(a, _), (b, _)| a.frame.cmp(&b.frame).then(a.rel_path.cmp(&b.rel_path)));
    Ok(results)
}

fn format_failure(status: std::process::ExitStatus, tail: &[String]) -> String {
    let header = match status.code() {
        Some(code) => format!("blender exited with status {code}"),
        None => format!("blender terminated ({status})"),
    };
    if tail.is_empty() {
        header
    } else {
        format!("{header}\n{}", tail.join("\n"))
    }
}

/// Validates a POSIX relative path with no `..`, `.`, leading `/` or `\`.
pub fn validate_rel_path(rel_path: &str) -> anyhow::Result<PathBuf> {
    if rel_path.is_empty() || rel_path.contains('\\') || rel_path.starts_with('/') {
        anyhow::bail!("unsafe relative path {rel_path:?}");
    }
    let mut clean = PathBuf::new();
    for component in Path::new(rel_path).components() {
        match component {
            Component::Normal(part) => clean.push(part),
            _ => anyhow::bail!("unsafe relative path {rel_path:?}"),
        }
    }
    if clean.as_os_str().is_empty() {
        anyhow::bail!("empty relative path");
    }
    Ok(clean)
}

/// Builds the exact Blender CLI argument vector for a task attempt.
pub fn blender_args(
    work_dir: &Path,
    blend_rel: &Path,
    scene: Option<&str>,
    format: &str,
    device: CyclesDevice,
    frames: &[i32],
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("-b"),
        work_dir.join(blend_rel).into_os_string(),
        OsString::from("--disable-autoexec"),
    ];
    if let Some(scene) = scene {
        args.push(OsString::from("--scene"));
        args.push(OsString::from(scene));
    }
    args.push(OsString::from("-o"));
    args.push(work_dir.join("out").join("frame_#####").into_os_string());
    args.push(OsString::from("-F"));
    args.push(OsString::from(format));
    args.push(OsString::from("--python-expr"));
    args.push(OsString::from(cycles_device_script(device)));
    args.push(OsString::from("-f"));
    args.push(OsString::from(
        frames
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(","),
    ));
    args
}

/// Python expression passed to `--python-expr` to configure Cycles device selection.
pub fn cycles_device_script(device: CyclesDevice) -> String {
    let order = match device {
        CyclesDevice::Auto => "['OPTIX', 'CUDA', 'HIP', 'METAL', 'CPU']",
        CyclesDevice::Optix => "['OPTIX']",
        CyclesDevice::Cuda => "['CUDA']",
        CyclesDevice::Hip => "['HIP']",
        CyclesDevice::Metal => "['METAL']",
        CyclesDevice::Cpu => "['CPU']",
    };
    format!(
        "import bpy, sys\n\
         prefs = bpy.context.preferences.addons['cycles'].preferences\n\
         order = {order}\n\
         chosen = None\n\
         for dev_type in order:\n\
         \x20   if dev_type == 'CPU':\n\
         \x20       prefs.compute_device_type = 'NONE'\n\
         \x20       chosen = 'CPU'\n\
         \x20       break\n\
         \x20   try:\n\
         \x20       prefs.compute_device_type = dev_type\n\
         \x20       prefs.get_devices()\n\
         \x20   except Exception:\n\
         \x20       continue\n\
         \x20   matching = [d for d in prefs.devices if d.type == dev_type]\n\
         \x20   if matching:\n\
         \x20       for d in prefs.devices:\n\
         \x20           d.use = (d.type == dev_type)\n\
         \x20       chosen = dev_type\n\
         \x20       break\n\
         if chosen is None:\n\
         \x20   sys.stderr.write(f'no cycles device available for {{order}}\\n')\n\
         \x20   sys.exit(1)\n\
         bpy.context.scene.cycles.device = 'CPU' if chosen == 'CPU' else 'GPU'\n\
         bpy.context.scene.render.use_overwrite = True\n"
    )
}

/// Parses a single Blender stdout/stderr line for frame/sample progress.
/// Accepts both Blender 5 `render | ` prefixed lines and bare lines.
pub fn parse_blender_line(line: &str) -> Option<BlenderEvent> {
    let content = strip_render_prefix(line);

    if content
        .trim()
        .strip_prefix("Saved: '")
        .is_some_and(|rest| rest.ends_with('\''))
    {
        return Some(BlenderEvent::Saved);
    }

    if let Some((done, total)) = parse_sample(content) {
        return Some(BlenderEvent::Sample { done, total });
    }

    if content.starts_with("Time:") {
        return Some(BlenderEvent::FrameTime);
    }

    None
}

fn strip_render_prefix(line: &str) -> &str {
    if let Some((head, tail)) = line.split_once('|') {
        let head = head.trim();
        if head == "render"
            || head
                .strip_suffix("render")
                .is_some_and(|prefix| prefix.ends_with(char::is_whitespace))
        {
            return tail.trim_start();
        }
    }
    line.trim_start()
}

fn parse_sample(s: &str) -> Option<(u32, u32)> {
    let mut rest = s;
    while let Some(idx) = rest.find("Sample ") {
        let boundary_ok = idx == 0
            || matches!(
                rest.as_bytes()[idx - 1],
                b' ' | b'\t' | b'|'
            );
        let after = &rest[idx + "Sample ".len()..];
        if boundary_ok {
            let token = after
                .split(|c: char| c.is_whitespace() || c == '|')
                .next()
                .unwrap_or("");
            if let Some((a, b)) = token.split_once('/')
                && let (Ok(done), Ok(total)) = (a.parse::<u32>(), b.parse::<u32>())
                && total > 0
            {
                return Some((done, total));
            }
        }
        rest = after;
    }
    None
}

/// Parses a frame number from an output filename such as `frame_00001.png`.
pub fn parse_frame_number(file_name: &str) -> Option<i32> {
    let stem = Path::new(file_name).file_stem()?.to_str()?;
    let num = stem.strip_prefix("frame_")?;
    num.parse::<i32>().ok()
}

struct WorkDirGuard {
    path: Option<PathBuf>,
}

impl WorkDirGuard {
    async fn create(dir: PathBuf) -> anyhow::Result<Self> {
        if tokio::fs::try_exists(&dir).await? {
            tokio::fs::remove_dir_all(&dir)
                .await
                .with_context(|| format!("clearing stale work dir {}", dir.display()))?;
        }
        tokio::fs::create_dir_all(dir.join("out"))
            .await
            .with_context(|| format!("creating work dir {}", dir.display()))?;
        Ok(Self { path: Some(dir) })
    }

    fn path(&self) -> &Path {
        self.path.as_deref().expect("work dir already removed")
    }

    fn out_dir(&self) -> PathBuf {
        self.path().join("out")
    }

    async fn remove(mut self) {
        if let Some(path) = self.path.take()
            && let Err(e) = tokio::fs::remove_dir_all(&path).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            warn!(dir = %path.display(), "removing work dir: {e}");
        }
    }
}

impl Drop for WorkDirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_safe_and_unsafe_relative_paths() {
        assert_eq!(
            validate_rel_path("scene.blend").unwrap(),
            PathBuf::from("scene.blend")
        );
        assert_eq!(
            validate_rel_path("textures/albedo.png").unwrap(),
            PathBuf::from("textures/albedo.png")
        );
        assert!(validate_rel_path("").is_err());
        assert!(validate_rel_path("/etc/passwd").is_err());
        assert!(validate_rel_path("../secret.blend").is_err());
        assert!(validate_rel_path("a/../b.blend").is_err());
        assert!(validate_rel_path("./scene.blend").is_err());
        assert!(validate_rel_path("a\\b.blend").is_err());
    }

    #[test]
    fn parses_blender_5_and_bare_log_lines() {
        assert_eq!(
            parse_blender_line(
                "00:01.154  render           | Saved: '/tmp/out/frame_00001.png'"
            ),
            Some(BlenderEvent::Saved)
        );
        assert_eq!(
            parse_blender_line("render | Saved: '/tmp/out/frame_00002.png'"),
            Some(BlenderEvent::Saved)
        );
        assert_eq!(
            parse_blender_line("Saved: '/tmp/out/frame_00003.png'"),
            Some(BlenderEvent::Saved)
        );
        assert_eq!(
            parse_blender_line(
                "00:00.438  render           | Fra: 1 | Remaining: 00:00.02 | Mem: 556M | Sample 16/32"
            ),
            Some(BlenderEvent::Sample {
                done: 16,
                total: 32
            })
        );
        assert_eq!(
            parse_blender_line("Fra:1 Mem:556M | Time:00:00.43 | Path Tracing Sample 4/64"),
            Some(BlenderEvent::Sample { done: 4, total: 64 })
        );
        assert_eq!(
            parse_blender_line("render | Sample 0/32"),
            Some(BlenderEvent::Sample { done: 0, total: 32 })
        );
        assert_eq!(
            parse_blender_line("00:01.154  render           | Time: 00:00.92 (Saving: 00:00.08)"),
            Some(BlenderEvent::FrameTime)
        );
        assert_eq!(
            parse_blender_line("Time: 00:01.00"),
            Some(BlenderEvent::FrameTime)
        );
        assert_eq!(
            parse_blender_line("00:00.228  cycles           | WARNING HIPEW failed"),
            None
        );
    }

    #[test]
    fn parses_frame_numbers_from_output_names() {
        assert_eq!(parse_frame_number("frame_00001.png"), Some(1));
        assert_eq!(parse_frame_number("frame_00120.exr"), Some(120));
        assert_eq!(parse_frame_number("frame_-0005.png"), Some(-5));
        assert_eq!(parse_frame_number("render.png"), None);
        assert_eq!(parse_frame_number("frame_abc.png"), None);
    }

    #[test]
    fn builds_blender_cli_args_matching_api_contract() {
        let args = blender_args(
            Path::new("/work/t1-1"),
            Path::new("scenes/main.blend"),
            Some("MainScene"),
            "PNG",
            CyclesDevice::Auto,
            &[1, 2, 3, 4],
        );
        let strings: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(strings[0], "-b");
        assert_eq!(strings[1], "/work/t1-1/scenes/main.blend");
        assert_eq!(strings[2], "--disable-autoexec");
        assert_eq!(strings[3], "--scene");
        assert_eq!(strings[4], "MainScene");
        assert_eq!(strings[5], "-o");
        assert_eq!(strings[6], "/work/t1-1/out/frame_#####");
        assert_eq!(strings[7], "-F");
        assert_eq!(strings[8], "PNG");
        assert_eq!(strings[9], "--python-expr");
        assert!(strings[10].contains("['OPTIX', 'CUDA', 'HIP', 'METAL', 'CPU']"));
        assert_eq!(strings[11], "-f");
        assert_eq!(strings[12], "1,2,3,4");
    }
}
