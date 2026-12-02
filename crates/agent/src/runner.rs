//! Runs one task attempt across all Phase 3 workload types (Blender, Command,
//! Container, Unreal, Unity): stages blobs, spawns the workload, streams logs
//! and progress, uploads outputs, and cleans up the work directory and any
//! running container on exit or cancellation.

use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::Context;
use protocol::{
    AgentMessage, BlobHash, CyclesDevice, Engine, EngineInstall, EnvVar, InputFile, JobId,
    OutputFile, TaskAssignment, TaskId, TaskOutcome, TaskPayload,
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
const DOCKER_RM_TIMEOUT: Duration = Duration::from_secs(5);
const FAILURE_TAIL_LINES: usize = 50;
/// Keep `TaskLog` frames comfortably below `protocol::MAX_MESSAGE_BYTES` (256 KiB).
const LOG_BATCH_MAX_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone)]
pub struct RunnerEnv {
    pub engines: Vec<EngineInstall>,
    pub gpu_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// Coordinator sent `CancelTask` or the host was paused.
    ReportCancelled,
    /// Coordinator connection dropped; stop the engine without sending a final frame.
    Disconnect,
}

#[derive(Debug)]
pub enum TaskEvent {
    Message(Box<AgentMessage>),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgressMode {
    Blender,
    Generic,
}

#[derive(Debug)]
struct PreparedRun {
    label: &'static str,
    program: PathBuf,
    args: Vec<OsString>,
    envs: Vec<(OsString, OsString)>,
    current_dir: Option<PathBuf>,
    ensure_dirs: Vec<PathBuf>,
    progress_mode: ProgressMode,
    parse_frame_numbers: bool,
    container_name: Option<String>,
}

/// Runs `assignment` to completion, emitting `TaskEvent`s to the session.
pub async fn run_task(
    assignment: TaskAssignment,
    env: RunnerEnv,
    blobs: BlobStore,
    state: StateDir,
    events: mpsc::UnboundedSender<TaskEvent>,
    mut cancel_rx: watch::Receiver<Option<CancelReason>>,
) {
    let task_id = assignment.task_id;
    let attempt = assignment.attempt;
    let gpu_index = assignment.gpu_index;

    let outcome = run_attempt(&assignment, &env, &blobs, &state, &events, &mut cancel_rx).await;

    let _ = events.send(TaskEvent::Done {
        gpu_index,
        task_id,
        attempt,
        outcome,
    });
}

async fn run_attempt(
    assignment: &TaskAssignment,
    env: &RunnerEnv,
    blobs: &BlobStore,
    state: &StateDir,
    events: &mpsc::UnboundedSender<TaskEvent>,
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
) -> Option<TaskOutcome> {
    if let Some(reason) = *cancel_rx.borrow() {
        return outcome_for_cancel(reason);
    }

    let work_path = state.work_dir(assignment.task_id, assignment.attempt);
    let prepared = match prepare_run(assignment, env, &work_path, blobs.cache_dir()) {
        Ok(p) => p,
        Err(error) => return Some(TaskOutcome::Failed { error }),
    };

    let work = match WorkDirGuard::create(work_path).await {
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

    for dir in &prepared.ensure_dirs {
        if let Err(e) = tokio::fs::create_dir_all(dir).await {
            work.remove().await;
            return Some(TaskOutcome::Failed {
                error: format!("creating cache directory {}: {e:#}", dir.display()),
            });
        }
    }

    let mut cmd = Command::new(&prepared.program);
    cmd.args(&prepared.args)
        .envs(prepared.envs.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = &prepared.current_dir {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            work.remove().await;
            return Some(TaskOutcome::Failed {
                error: format!(
                    "spawning {} ({}): {e}",
                    prepared.label,
                    prepared.program.display()
                ),
            });
        }
    };

    info!(
        task = %assignment.task_id.0,
        attempt = assignment.attempt,
        gpu = assignment.gpu_index,
        workload = prepared.label,
        pid = child.id(),
        "workload started"
    );

    let _ = events.send(TaskEvent::Message(Box::new(AgentMessage::TaskStarted {
        task_id: assignment.task_id,
        attempt: assignment.attempt,
    })));

    let run_result = monitor_process(
        &mut child,
        &prepared,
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
                match collect_and_upload_outputs(
                    &work.out_dir(),
                    prepared.parse_frame_numbers,
                    blobs,
                    cancel_rx,
                )
                .await
                {
                    UploadResult::Uploaded(outputs) => Some(TaskOutcome::Succeeded { outputs }),
                    UploadResult::Cancelled(reason) => outcome_for_cancel(reason),
                    UploadResult::Failed(e) => Some(TaskOutcome::Failed {
                        error: format!("uploading outputs: {e:#}"),
                    }),
                }
            } else {
                Some(TaskOutcome::Failed {
                    error: format_failure(prepared.label, status, &tail),
                })
            }
        }
        MonitorResult::Error(e) => Some(TaskOutcome::Failed {
            error: format!("monitoring {}: {e:#}", prepared.label),
        }),
    };

    work.remove().await;
    outcome
}

fn prepare_run(
    assignment: &TaskAssignment,
    env: &RunnerEnv,
    work_dir: &Path,
    cache_dir: &Path,
) -> Result<PreparedRun, String> {
    match &assignment.payload {
        TaskPayload::Blender {
            blend_file,
            scene,
            frames,
            format,
            device,
            render_engine,
            samples,
            resolution,
            python_script,
        } => {
            let Some(install) = find_engine(&env.engines, Engine::Blender, None) else {
                return Err("blender engine is not installed on this host".into());
            };
            if frames.is_empty() {
                return Err("task payload has no frames to render".into());
            }
            if let Some(re) = render_engine.as_deref()
                && (re.is_empty() || re.contains('\0') || re.contains('\n') || re.contains('\r'))
            {
                return Err(format!("invalid render_engine {re:?}"));
            }
            if matches!(samples, Some(0)) {
                return Err("samples must be greater than 0".into());
            }
            if matches!(resolution, Some([0, _]) | Some([_, 0])) {
                return Err("resolution dimensions must be greater than 0".into());
            }

            let blend_rel = validate_rel_path(blend_file)
                .map_err(|e| format!("invalid blend_file path: {e:#}"))?;
            let script_rel = match python_script.as_deref() {
                Some(p) => Some(
                    validate_rel_path(p)
                        .map_err(|e| format!("invalid python_script path: {e:#}"))?,
                ),
                None => None,
            };

            let args = blender_args(
                work_dir,
                &blend_rel,
                scene.as_deref(),
                format,
                *device,
                frames,
                render_engine.as_deref(),
                *samples,
                *resolution,
                script_rel.as_deref(),
            );
            let mut envs = Vec::new();
            if env.gpu_count > 0 {
                envs.push((
                    OsString::from("CUDA_VISIBLE_DEVICES"),
                    OsString::from(assignment.gpu_index.to_string()),
                ));
            }
            Ok(PreparedRun {
                label: "blender",
                program: PathBuf::from(&install.path),
                args,
                envs,
                current_dir: None,
                ensure_dirs: Vec::new(),
                progress_mode: ProgressMode::Blender,
                parse_frame_numbers: true,
                container_name: None,
            })
        }

        TaskPayload::Command {
            script,
            env: custom_env,
            task_index,
            task_count,
            whole_host,
        } => {
            if script.trim().is_empty() {
                return Err("command script is empty".into());
            }
            validate_env_vars(custom_env).map_err(|e| format!("invalid env var: {e:#}"))?;

            let envs = command_env(
                work_dir,
                assignment.job_id,
                *task_index,
                *task_count,
                custom_env,
                assignment.gpu_index,
                env.gpu_count,
                *whole_host,
            );

            Ok(PreparedRun {
                label: "command",
                program: PathBuf::from("sh"),
                args: vec![OsString::from("-c"), OsString::from(script)],
                envs,
                current_dir: Some(work_dir.to_path_buf()),
                ensure_dirs: Vec::new(),
                progress_mode: ProgressMode::Generic,
                parse_frame_numbers: false,
                container_name: None,
            })
        }

        TaskPayload::Container {
            image,
            command,
            env: custom_env,
            task_index,
            task_count,
            use_gpu,
            whole_host,
        } => {
            if image.is_empty() || image.chars().any(|c| c.is_whitespace() || c == '\0') {
                return Err(format!("invalid container image {image:?}"));
            }
            validate_env_vars(custom_env).map_err(|e| format!("invalid env var: {e:#}"))?;

            let cname = container_name(assignment.task_id, assignment.attempt);
            let hf_cache = cache_dir.join("huggingface");
            let datasets_cache = cache_dir.join("datasets");
            let args = docker_args(
                &cname,
                work_dir,
                &hf_cache,
                &datasets_cache,
                assignment.job_id,
                assignment.gpu_index,
                image,
                command,
                custom_env,
                *task_index,
                *task_count,
                *use_gpu,
                *whole_host,
            );

            Ok(PreparedRun {
                label: "container",
                program: PathBuf::from("docker"),
                args,
                envs: Vec::new(),
                current_dir: None,
                ensure_dirs: vec![hf_cache, datasets_cache],
                progress_mode: ProgressMode::Generic,
                parse_frame_numbers: false,
                container_name: Some(cname),
            })
        }

        TaskPayload::Unreal {
            project_file,
            map,
            sequence,
            config,
            engine_version,
            frames,
        } => {
            let Some(install) = find_engine(&env.engines, Engine::Unreal, engine_version.as_deref())
            else {
                return Err(match engine_version.as_deref() {
                    Some(v) => format!("unreal engine {v} is not installed on this host"),
                    None => "unreal engine is not installed on this host".into(),
                });
            };
            if project_file.is_empty() {
                return Err("unreal project_file is empty".into());
            }
            if map.is_empty() || sequence.is_empty() || config.is_empty() {
                return Err("unreal map, sequence, and config must be non-empty".into());
            }

            let project_path = resolve_unreal_project_path(
                work_dir,
                project_file,
                !assignment.inputs.is_empty(),
            )
            .map_err(|e| format!("invalid project_file path: {e:#}"))?;
            let program = resolve_unreal_executable(Path::new(&install.path));
            let args = unreal_args(&project_path, work_dir, map, sequence, config, frames);

            let mut envs = vec![
                (
                    OsString::from("OUT_DIR"),
                    work_dir.join("out").into_os_string(),
                ),
                (OsString::from("WORK_DIR"), work_dir.as_os_str().to_owned()),
                (
                    OsString::from("JOB_ID"),
                    OsString::from(assignment.job_id.0.to_string()),
                ),
            ];
            if env.gpu_count > 0 {
                envs.push((
                    OsString::from("CUDA_VISIBLE_DEVICES"),
                    OsString::from(assignment.gpu_index.to_string()),
                ));
            }

            Ok(PreparedRun {
                label: "unreal",
                program,
                args,
                envs,
                current_dir: None,
                ensure_dirs: Vec::new(),
                progress_mode: ProgressMode::Generic,
                parse_frame_numbers: true,
                container_name: None,
            })
        }

        TaskPayload::Unity {
            project_dir,
            execute_method,
            build_target,
            engine_version,
            extra_args,
            no_graphics,
        } => {
            let Some(install) = find_engine(&env.engines, Engine::Unity, engine_version.as_deref())
            else {
                return Err(match engine_version.as_deref() {
                    Some(v) => format!("unity engine {v} is not installed on this host"),
                    None => "unity engine is not installed on this host".into(),
                });
            };
            if execute_method.trim().is_empty() {
                return Err("unity execute_method is empty".into());
            }

            let project_path = resolve_unity_project_path(work_dir, project_dir)
                .map_err(|e| format!("invalid project_dir path: {e:#}"))?;
            let program = resolve_unity_executable(Path::new(&install.path));
            let args = unity_args(
                &project_path,
                execute_method,
                build_target.as_deref(),
                extra_args,
                *no_graphics,
            );

            let mut envs = vec![
                (
                    OsString::from("OUT_DIR"),
                    work_dir.join("out").into_os_string(),
                ),
                (OsString::from("WORK_DIR"), work_dir.as_os_str().to_owned()),
                (
                    OsString::from("JOB_ID"),
                    OsString::from(assignment.job_id.0.to_string()),
                ),
            ];
            if env.gpu_count > 0 {
                envs.push((
                    OsString::from("CUDA_VISIBLE_DEVICES"),
                    OsString::from(assignment.gpu_index.to_string()),
                ));
            }

            Ok(PreparedRun {
                label: "unity",
                program,
                args,
                envs,
                current_dir: None,
                ensure_dirs: Vec::new(),
                progress_mode: ProgressMode::Generic,
                parse_frame_numbers: false,
                container_name: None,
            })
        }
    }
}

pub fn find_engine<'a>(
    engines: &'a [EngineInstall],
    kind: Engine,
    version_prefix: Option<&str>,
) -> Option<&'a EngineInstall> {
    let prefix = version_prefix.filter(|p| !p.is_empty());
    let Some(prefix) = prefix else {
        return engines.iter().find(|e| e.engine == kind);
    };

    // Prefer exact match, then boundary-aligned prefix (e.g. "5.4" -> "5.4.2"),
    // then any starts_with match.
    engines
        .iter()
        .find(|e| e.engine == kind && e.version == prefix)
        .or_else(|| {
            engines.iter().find(|e| {
                e.engine == kind
                    && e.version
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('-'))
            })
        })
        .or_else(|| {
            engines
                .iter()
                .find(|e| e.engine == kind && e.version.starts_with(prefix))
        })
}

pub fn container_name(task_id: TaskId, attempt: u32) -> String {
    format!("hosting-gpu-{}-{attempt}", task_id.0)
}

fn validate_env_vars(vars: &[EnvVar]) -> anyhow::Result<()> {
    for var in vars {
        if var.key.is_empty() || var.key.contains('=') || var.key.contains('\0') {
            anyhow::bail!("invalid environment variable key {:?}", var.key);
        }
        if var.value.contains('\0') {
            anyhow::bail!("environment variable {:?} contains NUL byte", var.key);
        }
    }
    Ok(())
}

fn resolve_unreal_project_path(
    work_dir: &Path,
    project_file: &str,
    has_inputs: bool,
) -> anyhow::Result<PathBuf> {
    if !has_inputs && Path::new(project_file).is_absolute() {
        if project_file.contains('\0') || project_file.contains('\\') {
            anyhow::bail!("unsafe project_file path {project_file:?}");
        }
        for comp in Path::new(project_file).components() {
            if matches!(comp, Component::ParentDir) {
                anyhow::bail!("unsafe project_file path {project_file:?}");
            }
        }
        return Ok(PathBuf::from(project_file));
    }
    Ok(work_dir.join(validate_rel_path(project_file)?))
}

fn resolve_unreal_executable(install_path: &Path) -> PathBuf {
    if install_path.is_dir() {
        let nested = install_path.join("Engine/Binaries/Linux/UnrealEditor-Cmd");
        if nested.is_file() {
            return nested;
        }
        let direct = install_path.join("UnrealEditor-Cmd");
        if direct.is_file() {
            return direct;
        }
        return nested;
    }
    install_path.to_path_buf()
}

fn resolve_unity_project_path(work_dir: &Path, project_dir: &str) -> anyhow::Result<PathBuf> {
    if project_dir == "." {
        return Ok(work_dir.to_path_buf());
    }
    Ok(work_dir.join(validate_rel_path(project_dir)?))
}

fn resolve_unity_executable(install_path: &Path) -> PathBuf {
    if install_path.is_dir() {
        let nested = install_path.join("Editor/Unity");
        if nested.is_file() {
            return nested;
        }
        let direct = install_path.join("Unity");
        if direct.is_file() {
            return direct;
        }
        return nested;
    }
    install_path.to_path_buf()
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

async fn monitor_process(
    child: &mut Child,
    prepared: &PreparedRun,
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
                cleanup_process(child, prepared.label, prepared.container_name.as_deref()).await;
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
                        prepared.progress_mode,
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
                        warn!(workload = prepared.label, "reading stdout: {e}");
                        stdout = None;
                    }
                }
            }
            line = read_optional_line(&mut stderr, &mut stderr_buf), if stderr.is_some() => {
                match line {
                    Ok(Some(text)) => handle_line(
                        text,
                        prepared.progress_mode,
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
                        warn!(workload = prepared.label, "reading stderr: {e}");
                        stderr = None;
                    }
                }
            }
        }
    }

    let status = tokio::select! {
        reason = wait_cancel(cancel_rx) => {
            cleanup_process(child, prepared.label, prepared.container_name.as_deref()).await;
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

    if progress_dirty {
        send_progress(events, task_id, attempt, frames_done, frame_progress);
    }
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
    progress_mode: ProgressMode,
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

    match progress_mode {
        ProgressMode::Blender => match parse_blender_line(&line) {
            Some(BlenderEvent::Saved) => {
                *frames_done += 1;
                *frame_progress = None;
                *progress_dirty = false;
                *last_progress_sent = Some(Instant::now());
                send_progress(events, task_id, attempt, *frames_done, None);
            }
            Some(BlenderEvent::Sample { done, total }) => {
                record_fraction_progress(
                    (done as f32 / total as f32).clamp(0.0, 1.0),
                    task_id,
                    attempt,
                    events,
                    *frames_done,
                    frame_progress,
                    progress_dirty,
                    last_progress_sent,
                );
            }
            Some(BlenderEvent::FrameTime) => {
                *frame_progress = None;
            }
            None => {
                if let Some(p) = parse_progress_line(&line) {
                    record_fraction_progress(
                        p,
                        task_id,
                        attempt,
                        events,
                        *frames_done,
                        frame_progress,
                        progress_dirty,
                        last_progress_sent,
                    );
                }
            }
        },
        ProgressMode::Generic => {
            if let Some(p) = parse_progress_line(&line) {
                record_fraction_progress(
                    p,
                    task_id,
                    attempt,
                    events,
                    0,
                    frame_progress,
                    progress_dirty,
                    last_progress_sent,
                );
            }
        }
    }

    *pending_log_bytes += line.len() + 4;
    pending_logs.push(line);
}

#[allow(clippy::too_many_arguments)]
fn record_fraction_progress(
    progress: f32,
    task_id: TaskId,
    attempt: u32,
    events: &mpsc::UnboundedSender<TaskEvent>,
    frames_done: u32,
    frame_progress: &mut Option<f32>,
    progress_dirty: &mut bool,
    last_progress_sent: &mut Option<Instant>,
) {
    *frame_progress = Some(progress);
    if last_progress_sent.is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL) {
        send_progress(events, task_id, attempt, frames_done, *frame_progress);
        *progress_dirty = false;
        *last_progress_sent = Some(Instant::now());
    } else {
        *progress_dirty = true;
    }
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
    let _ = events.send(TaskEvent::Message(Box::new(AgentMessage::TaskLog {
        task_id,
        attempt,
        lines,
    })));
}

fn send_progress(
    events: &mpsc::UnboundedSender<TaskEvent>,
    task_id: TaskId,
    attempt: u32,
    frames_done: u32,
    frame_progress: Option<f32>,
) {
    let _ = events.send(TaskEvent::Message(Box::new(AgentMessage::TaskProgress {
        task_id,
        attempt,
        frames_done,
        frame_progress,
    })));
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

/// Terminates the workload process group and, for container workloads, forcefully
/// removes the Docker container so no orphan container lingers after cancel or disconnect.
async fn cleanup_process(child: &mut Child, label: &str, container_name: Option<&str>) {
    signal_terminate(child);
    if let Some(name) = container_name {
        docker_rm_force(name, DOCKER_RM_TIMEOUT).await;
    }
    let forced_kill = finish_terminate(child, label).await;
    if forced_kill && let Some(name) = container_name {
        docker_rm_force(name, Duration::from_secs(2)).await;
    }
}

fn signal_terminate(child: &mut Child) {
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
}

/// Waits up to `KILL_GRACE_PERIOD` after SIGTERM, then SIGKILLs the process group.
/// Returns `true` if SIGKILL was required.
async fn finish_terminate(child: &mut Child, label: &str) -> bool {
    if tokio::time::timeout(KILL_GRACE_PERIOD, child.wait())
        .await
        .is_ok()
    {
        return false;
    }

    warn!(
        workload = label,
        pid = child.id(),
        "workload did not exit after SIGTERM; sending SIGKILL"
    );
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: force-killing the process group created by `process_group(0)`.
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
    true
}

async fn docker_rm_force(container_name: &str, limit: Duration) {
    let mut cmd = Command::new("docker");
    cmd.args(["rm", "-f", container_name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match cmd.spawn() {
        Ok(mut child) => {
            if tokio::time::timeout(limit, child.wait()).await.is_err() {
                warn!(container = container_name, "docker rm -f timed out");
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
        Err(e) => {
            warn!(container = container_name, "spawning docker rm -f: {e}");
        }
    }
}

enum UploadResult {
    Uploaded(Vec<OutputFile>),
    Cancelled(CancelReason),
    Failed(anyhow::Error),
}

async fn collect_and_upload_outputs(
    out_dir: &Path,
    parse_frame_numbers: bool,
    blobs: &BlobStore,
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
) -> UploadResult {
    let collected = match collect_outputs(out_dir, parse_frame_numbers).await {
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

async fn collect_outputs(
    out_dir: &Path,
    parse_frame_numbers: bool,
) -> anyhow::Result<Vec<(OutputFile, PathBuf)>> {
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
                let frame = if parse_frame_numbers {
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .and_then(parse_frame_number)
                } else {
                    None
                };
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

fn format_failure(label: &str, status: std::process::ExitStatus, tail: &[String]) -> String {
    let header = match status.code() {
        Some(code) => format!("{label} exited with status {code}"),
        None => format!("{label} terminated ({status})"),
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
#[allow(clippy::too_many_arguments)]
pub fn blender_args(
    work_dir: &Path,
    blend_rel: &Path,
    scene: Option<&str>,
    format: &str,
    device: CyclesDevice,
    frames: &[i32],
    render_engine: Option<&str>,
    samples: Option<u32>,
    resolution: Option<[u32; 2]>,
    python_script_rel: Option<&Path>,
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
    args.push(OsString::from(blender_setup_script(
        device,
        render_engine,
        samples,
        resolution,
    )));
    if let Some(script_rel) = python_script_rel {
        args.push(OsString::from("--python"));
        args.push(work_dir.join(script_rel).into_os_string());
    }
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

/// Python expression passed to `--python-expr` to configure Cycles device selection
/// and optional Phase 3 render overrides.
pub fn blender_setup_script(
    device: CyclesDevice,
    render_engine: Option<&str>,
    samples: Option<u32>,
    resolution: Option<[u32; 2]>,
) -> String {
    let order = match device {
        CyclesDevice::Auto => "['OPTIX', 'CUDA', 'HIP', 'METAL', 'CPU']",
        CyclesDevice::Optix => "['OPTIX']",
        CyclesDevice::Cuda => "['CUDA']",
        CyclesDevice::Hip => "['HIP']",
        CyclesDevice::Metal => "['METAL']",
        CyclesDevice::Cpu => "['CPU']",
    };

    let mut script = String::from("import bpy, sys\nscene = bpy.context.scene\n");
    if let Some(engine) = render_engine {
        let quoted = serde_json::to_string(engine).expect("valid string");
        script.push_str(&format!("scene.render.engine = {quoted}\n"));
    }

    script.push_str(&format!(
        "if scene.render.engine == 'CYCLES':\n\
         \x20   prefs = bpy.context.preferences.addons['cycles'].preferences\n\
         \x20   order = {order}\n\
         \x20   chosen = None\n\
         \x20   for dev_type in order:\n\
         \x20       if dev_type == 'CPU':\n\
         \x20           prefs.compute_device_type = 'NONE'\n\
         \x20           chosen = 'CPU'\n\
         \x20           break\n\
         \x20       try:\n\
         \x20           prefs.compute_device_type = dev_type\n\
         \x20           prefs.get_devices()\n\
         \x20       except Exception:\n\
         \x20           continue\n\
         \x20       matching = [d for d in prefs.devices if d.type == dev_type]\n\
         \x20       if matching:\n\
         \x20           for d in prefs.devices:\n\
         \x20               d.use = (d.type == dev_type)\n\
         \x20           chosen = dev_type\n\
         \x20           break\n\
         \x20   if chosen is None:\n\
         \x20       sys.stderr.write(f'no cycles device available for {{order}}\\n')\n\
         \x20       sys.exit(1)\n\
         \x20   scene.cycles.device = 'CPU' if chosen == 'CPU' else 'GPU'\n"
    ));

    if let Some(s) = samples {
        script.push_str(&format!("scene.cycles.samples = {s}\n"));
    }
    if let Some([w, h]) = resolution {
        script.push_str(&format!(
            "scene.render.resolution_x = {w}\n\
             scene.render.resolution_y = {h}\n\
             scene.render.resolution_percentage = 100\n"
        ));
    }
    script.push_str("scene.render.use_overwrite = True\n");
    script
}

/// Builds the environment variable pairs for a `TaskPayload::Command` invocation.
#[allow(clippy::too_many_arguments)]
pub fn command_env(
    work_dir: &Path,
    job_id: JobId,
    task_index: u32,
    task_count: u32,
    custom_env: &[EnvVar],
    gpu_index: u32,
    gpu_count: usize,
    whole_host: bool,
) -> Vec<(OsString, OsString)> {
    let mut envs = vec![
        (
            OsString::from("OUT_DIR"),
            work_dir.join("out").into_os_string(),
        ),
        (OsString::from("WORK_DIR"), work_dir.as_os_str().to_owned()),
        (
            OsString::from("TASK_INDEX"),
            OsString::from(task_index.to_string()),
        ),
        (
            OsString::from("TASK_COUNT"),
            OsString::from(task_count.to_string()),
        ),
        (
            OsString::from("JOB_ID"),
            OsString::from(job_id.0.to_string()),
        ),
    ];
    for var in custom_env {
        envs.push((OsString::from(&var.key), OsString::from(&var.value)));
    }
    if !whole_host && gpu_count > 0 {
        envs.push((
            OsString::from("CUDA_VISIBLE_DEVICES"),
            OsString::from(gpu_index.to_string()),
        ));
    }
    envs
}

/// Builds the `docker run` CLI arguments for a `TaskPayload::Container` attempt.
#[allow(clippy::too_many_arguments)]
pub fn docker_args(
    container_name: &str,
    work_dir: &Path,
    hf_cache_dir: &Path,
    datasets_cache_dir: &Path,
    job_id: JobId,
    gpu_index: u32,
    image: &str,
    command: &[String],
    custom_env: &[EnvVar],
    task_index: u32,
    task_count: u32,
    use_gpu: bool,
    whole_host: bool,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("run"),
        OsString::from("--rm"),
        OsString::from("--name"),
        OsString::from(container_name),
        OsString::from("-v"),
        mount_arg(work_dir, "/work"),
        OsString::from("-v"),
        mount_arg(&work_dir.join("out"), "/outputs"),
        OsString::from("-v"),
        mount_arg(hf_cache_dir, "/cache/huggingface"),
        OsString::from("-v"),
        mount_arg(datasets_cache_dir, "/datasets"),
        OsString::from("-w"),
        OsString::from("/work"),
        OsString::from("-e"),
        OsString::from("OUT_DIR=/outputs"),
        OsString::from("-e"),
        OsString::from("WORK_DIR=/work"),
        OsString::from("-e"),
        OsString::from(format!("TASK_INDEX={task_index}")),
        OsString::from("-e"),
        OsString::from(format!("TASK_COUNT={task_count}")),
        OsString::from("-e"),
        OsString::from(format!("JOB_ID={}", job_id.0)),
        OsString::from("-e"),
        OsString::from("HF_HOME=/cache/huggingface"),
    ];
    for var in custom_env {
        args.push(OsString::from("-e"));
        args.push(OsString::from(format!("{}={}", var.key, var.value)));
    }
    if use_gpu {
        args.push(OsString::from("--gpus"));
        if whole_host {
            args.push(OsString::from("all"));
        } else {
            args.push(OsString::from(format!("device={gpu_index}")));
        }
    }
    args.push(OsString::from(image));
    for arg in command {
        args.push(OsString::from(arg));
    }
    args
}

fn mount_arg(host_path: &Path, container_path: &str) -> OsString {
    let mut v = host_path.as_os_str().to_owned();
    v.push(":");
    v.push(container_path);
    v
}

/// Builds the `UnrealEditor-Cmd` CLI arguments for a `TaskPayload::Unreal` attempt.
pub fn unreal_args(
    project_path: &Path,
    work_dir: &Path,
    map: &str,
    sequence: &str,
    config: &str,
    frames: &[i32],
) -> Vec<OsString> {
    let mut movie_folder = OsString::from("-MovieFolder=");
    movie_folder.push(work_dir.join("out").as_os_str());

    let mut args = vec![
        project_path.as_os_str().to_owned(),
        OsString::from(map),
        OsString::from("-game"),
        OsString::from(format!("-MoviePipelineConfig={config}")),
        OsString::from(format!("-LevelSequence={sequence}")),
        movie_folder,
    ];
    if let (Some(&first), Some(&last)) = (frames.iter().min(), frames.iter().max()) {
        args.push(OsString::from(format!("-MovieStartFrame={first}")));
        args.push(OsString::from(format!("-MovieEndFrame={last}")));
    }
    args.push(OsString::from("-RenderOffscreen"));
    args.push(OsString::from("-Unattended"));
    args.push(OsString::from("-stdout"));
    args
}

/// Builds the `Unity` CLI arguments for a `TaskPayload::Unity` attempt.
pub fn unity_args(
    project_path: &Path,
    execute_method: &str,
    build_target: Option<&str>,
    extra_args: &[String],
    no_graphics: bool,
) -> Vec<OsString> {
    let mut args = vec![OsString::from("-batchmode")];
    if no_graphics {
        args.push(OsString::from("-nographics"));
    }
    args.extend([
        OsString::from("-quit"),
        OsString::from("-projectPath"),
        project_path.as_os_str().to_owned(),
        OsString::from("-executeMethod"),
        OsString::from(execute_method),
    ]);
    if let Some(target) = build_target {
        args.push(OsString::from("-buildTarget"));
        args.push(OsString::from(target));
    }
    for arg in extra_args {
        args.push(OsString::from(arg));
    }
    args.push(OsString::from("-logFile"));
    args.push(OsString::from("-"));
    args
}

/// Parses a `PROGRESS: <val>` line into a `[0.0, 1.0]` fraction.
/// `0..=100` is treated as a percentage (`/ 100.0`), while values containing `.`
/// and in `0.0..=1.0` (without a `%` suffix) are treated as a fraction directly.
pub fn parse_progress_line(line: &str) -> Option<f32> {
    let rest = line.trim_start().strip_prefix("PROGRESS:")?.trim_start();
    let token = rest.split_whitespace().next()?;
    let (num_str, explicit_pct) = match token.strip_suffix('%') {
        Some(s) => (s, true),
        None => (token, false),
    };
    let val: f32 = num_str.parse().ok()?;
    if !val.is_finite() {
        return None;
    }
    let frac = if !explicit_pct && num_str.contains('.') && (0.0..=1.0).contains(&val) {
        val
    } else {
        val / 100.0
    };
    Some(frac.clamp(0.0, 1.0))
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
    use uuid::Uuid;

    use super::*;

    fn to_strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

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
    fn parses_generic_progress_lines() {
        assert_eq!(parse_progress_line("PROGRESS: 0"), Some(0.0));
        assert_eq!(parse_progress_line("PROGRESS: 1"), Some(0.01));
        assert_eq!(parse_progress_line("PROGRESS: 50"), Some(0.5));
        assert_eq!(parse_progress_line("PROGRESS: 100"), Some(1.0));
        assert_eq!(parse_progress_line("  PROGRESS: 75%"), Some(0.75));
        assert_eq!(parse_progress_line("PROGRESS: 0.0"), Some(0.0));
        assert_eq!(parse_progress_line("PROGRESS: 0.25"), Some(0.25));
        assert_eq!(parse_progress_line("PROGRESS: 1.0"), Some(1.0));
        assert_eq!(parse_progress_line("PROGRESS: 25.5 step 2"), Some(0.255));
        assert_eq!(parse_progress_line("PROGRESS: 0.5%"), Some(0.005));
        assert_eq!(parse_progress_line("PROGRESS: 150"), Some(1.0));
        assert_eq!(parse_progress_line("PROGRESS: -5"), Some(0.0));
        assert_eq!(parse_progress_line("PROGRESS: NaN"), None);
        assert_eq!(parse_progress_line("PROGRESS: nope"), None);
        assert_eq!(parse_progress_line("normal log line"), None);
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
    fn builds_upgraded_blender_cli_args_matching_api_contract() {
        let args = blender_args(
            Path::new("/work/t1-1"),
            Path::new("scenes/main.blend"),
            Some("MainScene"),
            "PNG",
            CyclesDevice::Auto,
            &[1, 2, 3, 4],
            Some("CYCLES"),
            Some(64),
            Some([1280, 720]),
            Some(Path::new("scripts/setup.py")),
        );
        let strings = to_strings(&args);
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
        assert!(strings[10].contains("scene.render.engine = \"CYCLES\""));
        assert!(strings[10].contains("['OPTIX', 'CUDA', 'HIP', 'METAL', 'CPU']"));
        assert!(strings[10].contains("scene.cycles.samples = 64"));
        assert!(strings[10].contains("scene.render.resolution_x = 1280"));
        assert!(strings[10].contains("scene.render.resolution_y = 720"));
        assert!(strings[10].contains("scene.render.resolution_percentage = 100"));
        assert_eq!(strings[11], "--python");
        assert_eq!(strings[12], "/work/t1-1/scripts/setup.py");
        assert_eq!(strings[13], "-f");
        assert_eq!(strings[14], "1,2,3,4");
    }

    #[test]
    fn builds_command_env_for_single_gpu_whole_host_and_cpu() {
        let job_id = JobId(Uuid::nil());
        let custom = vec![EnvVar {
            key: "SEED".into(),
            value: "42".into(),
        }];

        let single = command_env(
            Path::new("/work/t1"),
            job_id,
            1,
            4,
            &custom,
            2,
            4,
            false,
        );
        let single_map: Vec<(String, String)> = single
            .into_iter()
            .map(|(k, v)| (k.to_string_lossy().into(), v.to_string_lossy().into()))
            .collect();
        assert!(single_map.contains(&("OUT_DIR".into(), "/work/t1/out".into())));
        assert!(single_map.contains(&("WORK_DIR".into(), "/work/t1".into())));
        assert!(single_map.contains(&("TASK_INDEX".into(), "1".into())));
        assert!(single_map.contains(&("TASK_COUNT".into(), "4".into())));
        assert!(single_map.contains(&("JOB_ID".into(), job_id.0.to_string())));
        assert!(single_map.contains(&("SEED".into(), "42".into())));
        assert!(single_map.contains(&("CUDA_VISIBLE_DEVICES".into(), "2".into())));

        let whole = command_env(Path::new("/work/t1"), job_id, 0, 1, &[], 0, 4, true);
        assert!(!whole.iter().any(|(k, _)| k == "CUDA_VISIBLE_DEVICES"));

        let cpu = command_env(Path::new("/work/t1"), job_id, 0, 1, &[], 0, 0, false);
        assert!(!cpu.iter().any(|(k, _)| k == "CUDA_VISIBLE_DEVICES"));
    }

    #[test]
    fn builds_docker_args_for_single_gpu_whole_host_and_cpu() {
        let job_id = JobId(Uuid::nil());
        let task_id = TaskId(Uuid::nil());
        let cname = container_name(task_id, 2);
        assert_eq!(cname, format!("hosting-gpu-{}-2", task_id.0));

        let single = to_strings(&docker_args(
            &cname,
            Path::new("/work/t1"),
            Path::new("/cache/huggingface"),
            Path::new("/cache/datasets"),
            job_id,
            1,
            "pytorch/pytorch:latest",
            &["python3".into(), "train.py".into()],
            &[EnvVar {
                key: "EPOCHS".into(),
                value: "3".into(),
            }],
            0,
            2,
            true,
            false,
        ));
        assert_eq!(single[0..4], ["run", "--rm", "--name", &cname]);
        assert!(single.contains(&"/work/t1:/work".to_string()));
        assert!(single.contains(&"/work/t1/out:/outputs".to_string()));
        assert!(single.contains(&"/cache/huggingface:/cache/huggingface".to_string()));
        assert!(single.contains(&"/cache/datasets:/datasets".to_string()));
        assert!(single.contains(&"OUT_DIR=/outputs".to_string()));
        assert!(single.contains(&"WORK_DIR=/work".to_string()));
        assert!(single.contains(&"TASK_INDEX=0".to_string()));
        assert!(single.contains(&"TASK_COUNT=2".to_string()));
        assert!(single.contains(&format!("JOB_ID={}", job_id.0)));
        assert!(single.contains(&"HF_HOME=/cache/huggingface".to_string()));
        assert!(single.contains(&"EPOCHS=3".to_string()));
        let gpu_pos = single.iter().position(|a| a == "--gpus").unwrap();
        assert_eq!(single[gpu_pos + 1], "device=1");
        assert_eq!(
            single[single.len() - 3..],
            ["pytorch/pytorch:latest", "python3", "train.py"]
        );

        let whole = to_strings(&docker_args(
            &cname,
            Path::new("/work/t1"),
            Path::new("/cache/huggingface"),
            Path::new("/cache/datasets"),
            job_id,
            0,
            "img:1",
            &[],
            &[],
            0,
            1,
            true,
            true,
        ));
        let gpu_pos = whole.iter().position(|a| a == "--gpus").unwrap();
        assert_eq!(whole[gpu_pos + 1], "all");

        let cpu = to_strings(&docker_args(
            &cname,
            Path::new("/work/t1"),
            Path::new("/cache/huggingface"),
            Path::new("/cache/datasets"),
            job_id,
            0,
            "alpine:3.20",
            &["echo".into(), "hi".into()],
            &[],
            0,
            1,
            false,
            false,
        ));
        assert!(!cpu.iter().any(|a| a == "--gpus"));
    }

    #[test]
    fn builds_unreal_and_unity_args_and_matches_engine_versions() {
        let engines = vec![
            EngineInstall {
                engine: Engine::Unreal,
                version: "5.4.2".into(),
                path: "/opt/ue54/Engine/Binaries/Linux/UnrealEditor-Cmd".into(),
            },
            EngineInstall {
                engine: Engine::Unreal,
                version: "5.5.0".into(),
                path: "/opt/ue55/Engine/Binaries/Linux/UnrealEditor-Cmd".into(),
            },
            EngineInstall {
                engine: Engine::Unity,
                version: "6000.0.1f1".into(),
                path: "/opt/unity6/Editor/Unity".into(),
            },
        ];

        assert_eq!(
            find_engine(&engines, Engine::Unreal, Some("5.4"))
                .unwrap()
                .version,
            "5.4.2"
        );
        assert_eq!(
            find_engine(&engines, Engine::Unreal, Some("5.5"))
                .unwrap()
                .version,
            "5.5.0"
        );
        assert!(find_engine(&engines, Engine::Unreal, Some("5.6")).is_none());
        assert_eq!(
            find_engine(&engines, Engine::Unity, Some("6000.0"))
                .unwrap()
                .path,
            "/opt/unity6/Editor/Unity"
        );

        let ue_args = to_strings(&unreal_args(
            Path::new("/work/t1/Game.uproject"),
            Path::new("/work/t1"),
            "/Game/Maps/Main",
            "/Game/Seq/Shot01",
            "/Game/MRQ/Config",
            &[10, 11, 12],
        ));
        assert_eq!(
            ue_args,
            vec![
                "/work/t1/Game.uproject",
                "/Game/Maps/Main",
                "-game",
                "-MoviePipelineConfig=/Game/MRQ/Config",
                "-LevelSequence=/Game/Seq/Shot01",
                "-MovieFolder=/work/t1/out",
                "-MovieStartFrame=10",
                "-MovieEndFrame=12",
                "-RenderOffscreen",
                "-Unattended",
                "-stdout",
            ]
        );

        let unity_gpu = to_strings(&unity_args(
            Path::new("/work/t1/Proj"),
            "BuildTool.Run",
            Some("Linux64"),
            &["-release".into(), "-custom".into()],
            false,
        ));
        assert_eq!(
            unity_gpu,
            vec![
                "-batchmode",
                "-quit",
                "-projectPath",
                "/work/t1/Proj",
                "-executeMethod",
                "BuildTool.Run",
                "-buildTarget",
                "Linux64",
                "-release",
                "-custom",
                "-logFile",
                "-",
            ]
        );

        let unity_nographics = to_strings(&unity_args(
            Path::new("/work/t1/Proj"),
            "BuildTool.Run",
            Some("Linux64"),
            &["-release".into(), "-custom".into()],
            true,
        ));
        assert_eq!(
            unity_nographics,
            vec![
                "-batchmode",
                "-nographics",
                "-quit",
                "-projectPath",
                "/work/t1/Proj",
                "-executeMethod",
                "BuildTool.Run",
                "-buildTarget",
                "Linux64",
                "-release",
                "-custom",
                "-logFile",
                "-",
            ]
        );

        assert_eq!(
            resolve_unity_project_path(Path::new("/work/t1"), ".").unwrap(),
            PathBuf::from("/work/t1")
        );
        assert_eq!(
            resolve_unity_project_path(Path::new("/work/t1"), "Sub/Proj").unwrap(),
            PathBuf::from("/work/t1/Sub/Proj")
        );
        assert!(resolve_unity_project_path(Path::new("/work/t1"), "../escape").is_err());

        // Unreal allows host-local absolute path only when inputs is empty.
        assert_eq!(
            resolve_unreal_project_path(Path::new("/work/t1"), "/srv/ue/Game.uproject", false)
                .unwrap(),
            PathBuf::from("/srv/ue/Game.uproject")
        );
        assert!(
            resolve_unreal_project_path(Path::new("/work/t1"), "/srv/ue/Game.uproject", true)
                .is_err()
        );
    }
}
