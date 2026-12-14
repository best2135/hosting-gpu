//! Runs one task attempt for every workload type (Blender, Command, Container,
//! Unreal, Unity, interactive Session, Distributed rank): stages blobs, spawns
//! the workload, streams logs and progress, uploads outputs, and cleans up the
//! work directory and any running container on exit or cancellation.
//!
//! AI workloads (Container, Session, Distributed) get a soft-reclaim grace
//! period when the host owner pauses: `docker stop --time <grace>` instead of
//! an immediate `docker rm -f`.

use std::{
    collections::VecDeque,
    ffi::OsString,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::Context;
use protocol::{
    AgentMessage, BlobHash, CyclesDevice, Engine, EngineInstall, EnvVar, HostCapabilities, JobId,
    OutputFile, SessionRuntime, TaskAssignment, TaskId, TaskOutcome, TaskPayload,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};
use tracing::{info, warn};

use crate::{
    blobs::{BlobStore, hash_file},
    hardware::protocol_now,
    state::StateDir,
};

const LOG_FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);
const KILL_GRACE_PERIOD: Duration = Duration::from_secs(5);
const DOCKER_RM_TIMEOUT: Duration = Duration::from_secs(5);
const FAILURE_TAIL_LINES: usize = 50;
/// Keep `TaskLog` frames comfortably below `protocol::MAX_MESSAGE_BYTES` (256 KiB).
const LOG_BATCH_MAX_BYTES: usize = 128 * 1024;
/// How long an AI workload may keep running after the host owner pauses.
pub const DEFAULT_RECLAIM_GRACE: Duration = Duration::from_secs(60);
const ENDPOINT_PROBE_INTERVAL: Duration = Duration::from_millis(250);
const ENDPOINT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Distributed ranks bind NCCL to the tailnet so cross-host traffic works.
const TAILSCALE_IFNAME: &str = "tailscale0";

#[derive(Debug, Clone)]
pub struct RunnerEnv {
    pub engines: Vec<EngineInstall>,
    pub gpu_count: usize,
    pub capabilities: HostCapabilities,
    /// Soft-reclaim grace period for AI workloads on owner pause.
    pub reclaim_grace: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// The coordinator sent `CancelTask`: stop now and report `Cancelled`.
    ImmediateCancel,
    /// The host owner paused: AI workloads get `RunnerEnv::reclaim_grace` to
    /// shut down cleanly, everything else stops now. Reports `Cancelled`.
    PauseReclaim,
    /// Coordinator connection dropped; stop the engine without sending a final frame.
    Disconnect,
}

#[derive(Debug)]
pub enum TaskEvent {
    Message(Box<AgentMessage>),
    Done {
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
    /// Owner pause gets a graceful `docker stop` instead of an immediate kill.
    soft_reclaim: bool,
    /// Published session port to probe before sending `TaskEndpoint`.
    endpoint: Option<SocketAddr>,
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

    let outcome = run_attempt(&assignment, &env, &blobs, &state, &events, &mut cancel_rx).await;

    let _ = events.send(TaskEvent::Done {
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
    let prepared = match prepare_run(assignment, env, &work_path, blobs.cache_dir(), state) {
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

    if let Err(outcome) = stage_inputs(assignment, blobs, work.path(), cancel_rx).await {
        work.remove().await;
        return outcome;
    }

    for dir in &prepared.ensure_dirs {
        if let Err(e) = tokio::fs::create_dir_all(dir).await {
            work.remove().await;
            return Some(TaskOutcome::Failed {
                error: format!("creating directory {}: {e:#}", dir.display()),
            });
        }
    }

    let mut child = match spawn_workload(&prepared) {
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

    let probe = prepared.endpoint.map(|addr| {
        AbortOnDrop(tokio::spawn(probe_endpoint(
            addr,
            assignment.task_id,
            assignment.attempt,
            ENDPOINT_PROBE_INTERVAL,
            events.clone(),
        )))
    });
    let run_result = monitor_process(
        &mut child,
        &prepared,
        assignment.task_id,
        assignment.attempt,
        env.reclaim_grace,
        events,
        cancel_rx,
    )
    .await;
    drop(probe);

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

fn spawn_workload(prepared: &PreparedRun) -> std::io::Result<Child> {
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
    cmd.spawn()
}

fn prepare_run(
    assignment: &TaskAssignment,
    env: &RunnerEnv,
    work_dir: &Path,
    cache_dir: &Path,
    state: &StateDir,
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
                program: crate::engines::executable(Engine::Blender, Path::new(&install.path)),
                args,
                envs,
                current_dir: None,
                ensure_dirs: Vec::new(),
                progress_mode: ProgressMode::Blender,
                parse_frame_numbers: true,
                container_name: None,
                soft_reclaim: false,
                endpoint: None,
            })
        }

        TaskPayload::Command {
            script,
            env: custom_env,
            task_index,
            task_count,
            whole_host,
        }
        | TaskPayload::Powershell {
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

            let (program, args) = if matches!(&assignment.payload, TaskPayload::Powershell { .. }) {
                let program = crate::shell::powershell()
                    .ok_or("Windows PowerShell is unavailable on this host")?;
                (program, crate::shell::powershell_args(script))
            } else {
                let program = crate::shell::script_shell().ok_or(crate::shell::MISSING_SHELL)?;
                (program, vec![OsString::from("-c"), OsString::from(script)])
            };
            Ok(PreparedRun {
                label: "command",
                program,
                args,
                envs,
                current_dir: Some(work_dir.to_path_buf()),
                ensure_dirs: Vec::new(),
                progress_mode: ProgressMode::Generic,
                parse_frame_numbers: false,
                container_name: None,
                soft_reclaim: false,
                endpoint: None,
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
            validate_image(image)?;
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
                soft_reclaim: true,
                endpoint: None,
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
            let program = crate::engines::executable(Engine::Unreal, Path::new(&install.path));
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
                soft_reclaim: false,
                endpoint: None,
            })
        }

        TaskPayload::Unity {
            task_index,
            task_count,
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
            let program = crate::engines::executable(Engine::Unity, Path::new(&install.path));
            let args = unity_args(
                &project_path,
                execute_method,
                build_target.as_deref(),
                extra_args,
                *no_graphics,
            );

            let envs = command_env(
                work_dir,
                assignment.job_id,
                *task_index,
                *task_count,
                &[],
                assignment.gpu_index,
                env.gpu_count,
                false,
            );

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
                soft_reclaim: false,
                endpoint: None,
            })
        }

        TaskPayload::Session {
            runtime,
            image,
            command,
            env: custom_env,
            port,
            persist_workspace,
            owner,
            base_path,
            auth_token,
            use_gpu,
            whole_host,
        } => {
            require_docker(&env.capabilities, *use_gpu)?;
            validate_image(image)?;
            validate_env_vars(custom_env).map_err(|e| format!("invalid env var: {e:#}"))?;
            if *port == 0 {
                return Err("session port must be greater than 0".into());
            }

            let bind_ip = session_bind_ip(&env.capabilities);
            let host_port = allocate_port(bind_ip)
                .map_err(|e| format!("allocating a session port on {bind_ip}: {e}"))?;
            let bind = SocketAddr::new(bind_ip, host_port);
            let cname = container_name(assignment.task_id, assignment.attempt);
            let caches = CacheDirs::new(cache_dir);
            // Without persistence the workspace lives and dies with the work dir,
            // so `/workspace` (Jupyter's notebook dir) always exists.
            let workspace_dir = if *persist_workspace {
                state.workspace_dir(&owner.0)
            } else {
                work_dir.join("workspace")
            };
            let args = session_docker_args(&SessionLaunch {
                container_name: &cname,
                work_dir,
                workspace_dir: &workspace_dir,
                caches: &caches,
                job_id: assignment.job_id,
                gpu_index: assignment.gpu_index,
                bind,
                runtime: *runtime,
                image,
                command,
                env: custom_env,
                port: *port,
                base_path,
                auth_token,
                use_gpu: *use_gpu,
                whole_host: *whole_host,
            });

            let mut ensure_dirs = caches.dirs();
            ensure_dirs.push(workspace_dir);
            Ok(PreparedRun {
                label: "session",
                program: PathBuf::from("docker"),
                args,
                envs: Vec::new(),
                current_dir: None,
                ensure_dirs,
                progress_mode: ProgressMode::Generic,
                parse_frame_numbers: false,
                container_name: Some(cname),
                soft_reclaim: true,
                endpoint: Some(bind),
            })
        }

        TaskPayload::Distributed {
            image,
            command,
            env: custom_env,
            node_rank,
            world_size,
            master_addr,
            master_port,
            use_gpu,
            whole_host,
        } => {
            require_docker(&env.capabilities, *use_gpu)?;
            validate_image(image)?;
            validate_env_vars(custom_env).map_err(|e| format!("invalid env var: {e:#}"))?;
            if master_addr.is_empty() || master_addr.chars().any(|c| c.is_whitespace() || c == '\0')
            {
                return Err(format!("invalid master_addr {master_addr:?}"));
            }
            if *master_port == 0 {
                return Err("master_port must be greater than 0".into());
            }
            if *world_size == 0 || node_rank >= world_size {
                return Err(format!(
                    "node_rank {node_rank} is outside world_size {world_size}"
                ));
            }

            let cname = container_name(assignment.task_id, assignment.attempt);
            let caches = CacheDirs::new(cache_dir);
            let local_world_size = if *use_gpu && *whole_host {
                env.gpu_count.max(1) as u32
            } else {
                1
            };
            let args = distributed_docker_args(&DistributedLaunch {
                container_name: &cname,
                work_dir,
                caches: &caches,
                job_id: assignment.job_id,
                gpu_index: assignment.gpu_index,
                image,
                command,
                env: custom_env,
                node_rank: *node_rank,
                world_size: *world_size,
                master_addr,
                master_port: *master_port,
                local_world_size,
                on_tailnet: env.capabilities.tailscale_ip.is_some(),
                use_gpu: *use_gpu,
                whole_host: *whole_host,
            });

            Ok(PreparedRun {
                label: "distributed",
                program: PathBuf::from("docker"),
                args,
                envs: Vec::new(),
                current_dir: None,
                ensure_dirs: caches.dirs(),
                progress_mode: ProgressMode::Generic,
                parse_frame_numbers: false,
                container_name: Some(cname),
                soft_reclaim: true,
                endpoint: None,
            })
        }
    }
}

fn require_docker(caps: &HostCapabilities, use_gpu: bool) -> Result<(), String> {
    if !caps.docker {
        return Err("docker is not available on this host".into());
    }
    if use_gpu && !caps.docker_gpu {
        return Err("docker on this host cannot pass through GPUs (--gpus)".into());
    }
    Ok(())
}

fn validate_image(image: &str) -> Result<(), String> {
    if image.is_empty() || image.chars().any(|c| c.is_whitespace() || c == '\0') {
        return Err(format!("invalid container image {image:?}"));
    }
    Ok(())
}

/// The tailnet address when the host has one, so the coordinator can reach
/// the session from another machine, else loopback.
pub fn session_bind_ip(caps: &HostCapabilities) -> IpAddr {
    caps.tailscale_ip
        .as_deref()
        .and_then(|ip| ip.parse().ok())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

/// A port the kernel reports free on `ip`. Docker binds it moments later.
fn allocate_port(ip: IpAddr) -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind((ip, 0))?.local_addr()?.port())
}

/// Shared model, dataset and pip caches, reused across containers on a host.
#[derive(Debug, Clone)]
pub struct CacheDirs {
    pub huggingface: PathBuf,
    pub datasets: PathBuf,
    pub pip: PathBuf,
}

impl CacheDirs {
    pub fn new(cache_dir: &Path) -> Self {
        Self {
            huggingface: cache_dir.join("huggingface"),
            datasets: cache_dir.join("datasets"),
            pip: cache_dir.join("pip"),
        }
    }

    fn dirs(&self) -> Vec<PathBuf> {
        vec![
            self.huggingface.clone(),
            self.datasets.clone(),
            self.pip.clone(),
        ]
    }

    /// `-v` mounts and the env vars that point tools at them.
    fn push_docker_args(&self, args: &mut Vec<OsString>) {
        for (host, container) in [
            (&self.huggingface, "/cache/huggingface"),
            (&self.datasets, "/datasets"),
            (&self.pip, "/cache/pip"),
        ] {
            args.push(OsString::from("-v"));
            args.push(mount_arg(host, container));
        }
        push_env(args, "HF_HOME", "/cache/huggingface");
        push_env(args, "HUGGINGFACE_HUB_CACHE", "/cache/huggingface/hub");
        push_env(args, "PIP_CACHE_DIR", "/cache/pip");
    }
}

fn push_env(args: &mut Vec<OsString>, key: &str, value: impl std::fmt::Display) {
    args.push(OsString::from("-e"));
    args.push(OsString::from(format!("{key}={value}")));
}

fn push_gpu_flags(args: &mut Vec<OsString>, use_gpu: bool, whole_host: bool, gpu_index: u32) {
    if use_gpu {
        args.push(OsString::from("--gpus"));
        if whole_host {
            args.push(OsString::from("all"));
        } else {
            args.push(OsString::from(format!("device={gpu_index}")));
        }
    }
}

/// Everything `session_docker_args` needs for one interactive session attempt.
pub struct SessionLaunch<'a> {
    pub container_name: &'a str,
    pub work_dir: &'a Path,
    pub workspace_dir: &'a Path,
    pub caches: &'a CacheDirs,
    pub job_id: JobId,
    pub gpu_index: u32,
    /// Host address docker publishes the session port on.
    pub bind: SocketAddr,
    pub runtime: SessionRuntime,
    pub image: &'a str,
    pub command: &'a [String],
    pub env: &'a [EnvVar],
    /// Port the server listens on inside the container.
    pub port: u16,
    pub base_path: &'a str,
    pub auth_token: &'a str,
    pub use_gpu: bool,
    pub whole_host: bool,
}

/// Builds the `docker run` CLI arguments for a `TaskPayload::Session` attempt.
pub fn session_docker_args(launch: &SessionLaunch<'_>) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("run"),
        OsString::from("--rm"),
        OsString::from("--name"),
        OsString::from(launch.container_name),
        OsString::from("-p"),
        OsString::from(format!("{}:{}", launch.bind, launch.port)),
    ];
    launch.caches.push_docker_args(&mut args);
    let mut inputs = mount_arg(launch.work_dir, "/inputs");
    inputs.push(":ro");
    args.extend([
        OsString::from("-v"),
        mount_arg(launch.workspace_dir, "/workspace"),
        OsString::from("-v"),
        inputs,
        OsString::from("-v"),
        mount_arg(&launch.work_dir.join("out"), "/outputs"),
        OsString::from("-w"),
        OsString::from("/workspace"),
    ]);
    push_env(&mut args, "OUT_DIR", "/outputs");
    push_env(&mut args, "SESSION_PORT", launch.port);
    push_env(&mut args, "SESSION_BASE_PATH", launch.base_path);
    push_env(&mut args, "SESSION_TOKEN", launch.auth_token);
    push_env(&mut args, "JOB_ID", launch.job_id.0);
    for var in launch.env {
        push_env(&mut args, &var.key, &var.value);
    }
    push_gpu_flags(
        &mut args,
        launch.use_gpu,
        launch.whole_host,
        launch.gpu_index,
    );
    args.push(OsString::from(launch.image));
    if launch.command.is_empty() && launch.runtime == SessionRuntime::Jupyter {
        args.extend(
            [
                "jupyter".to_owned(),
                "lab".to_owned(),
                "--ip=0.0.0.0".to_owned(),
                format!("--port={}", launch.port),
                "--no-browser".to_owned(),
                "--allow-root".to_owned(),
                format!("--ServerApp.base_url={}", launch.base_path),
                format!("--ServerApp.token={}", launch.auth_token),
                "--ServerApp.allow_origin=*".to_owned(),
                "--notebook-dir=/workspace".to_owned(),
            ]
            .map(OsString::from),
        );
    } else {
        args.extend(launch.command.iter().map(OsString::from));
    }
    args
}

/// Everything `distributed_docker_args` needs for one rank.
pub struct DistributedLaunch<'a> {
    pub container_name: &'a str,
    pub work_dir: &'a Path,
    pub caches: &'a CacheDirs,
    pub job_id: JobId,
    pub gpu_index: u32,
    pub image: &'a str,
    pub command: &'a [String],
    pub env: &'a [EnvVar],
    pub node_rank: u32,
    pub world_size: u32,
    pub master_addr: &'a str,
    pub master_port: u16,
    pub local_world_size: u32,
    /// The host has a Tailscale address, so NCCL should use `tailscale0`.
    pub on_tailnet: bool,
    pub use_gpu: bool,
    pub whole_host: bool,
}

/// Builds the `docker run` CLI arguments for a `TaskPayload::Distributed` rank.
pub fn distributed_docker_args(launch: &DistributedLaunch<'_>) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("run"),
        OsString::from("--rm"),
        OsString::from("--name"),
        OsString::from(launch.container_name),
        OsString::from("--network"),
        OsString::from("host"),
        OsString::from("--ipc=host"),
        OsString::from("-v"),
        mount_arg(launch.work_dir, "/work"),
        OsString::from("-v"),
        mount_arg(&launch.work_dir.join("out"), "/outputs"),
    ];
    launch.caches.push_docker_args(&mut args);
    args.extend([OsString::from("-w"), OsString::from("/work")]);
    push_env(&mut args, "OUT_DIR", "/outputs");
    push_env(&mut args, "WORK_DIR", "/work");
    push_env(&mut args, "JOB_ID", launch.job_id.0);
    push_env(&mut args, "MASTER_ADDR", launch.master_addr);
    push_env(&mut args, "MASTER_PORT", launch.master_port);
    push_env(&mut args, "WORLD_SIZE", launch.world_size);
    push_env(&mut args, "NODE_RANK", launch.node_rank);
    push_env(&mut args, "RANK", launch.node_rank);
    push_env(&mut args, "LOCAL_WORLD_SIZE", launch.local_world_size);
    if launch.on_tailnet && !launch.env.iter().any(|v| v.key == "NCCL_SOCKET_IFNAME") {
        push_env(&mut args, "NCCL_SOCKET_IFNAME", TAILSCALE_IFNAME);
    }
    for var in launch.env {
        push_env(&mut args, &var.key, &var.value);
    }
    push_gpu_flags(
        &mut args,
        launch.use_gpu,
        launch.whole_host,
        launch.gpu_index,
    );
    args.push(OsString::from(launch.image));
    args.extend(launch.command.iter().map(OsString::from));
    args
}

pub fn find_engine<'a>(
    engines: &'a [EngineInstall],
    kind: Engine,
    version_prefix: Option<&str>,
) -> Option<&'a EngineInstall> {
    let candidates = || engines.iter().filter(|e| e.engine == kind);
    if let Some(exact) = version_prefix
        .filter(|v| !v.is_empty())
        .and_then(|v| candidates().find(|e| e.version == v))
    {
        return Some(exact);
    }

    candidates()
        .filter(|e| version_prefix.is_none_or(|v| protocol::engine_version_matches(&e.version, v)))
        .min_by_key(|e| std::cmp::Reverse(engine_version_key(&e.version)))
}

fn engine_version_key(version: &str) -> (Vec<u64>, Option<(char, u64)>) {
    let end = version
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(version.len());
    let (numeric, suffix) = version.split_at(end);
    let parts = numeric
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .unwrap_or_default();
    let release = suffix
        .chars()
        .next()
        .filter(|c| matches!(c, 'a' | 'b' | 'f' | 'p'));
    let revision = suffix.get(1..).and_then(|s| {
        let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        s[..end].parse().ok()
    });
    (parts, release.zip(revision))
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

fn resolve_unity_project_path(work_dir: &Path, project_dir: &str) -> anyhow::Result<PathBuf> {
    if project_dir == "." {
        return Ok(work_dir.to_path_buf());
    }
    Ok(work_dir.join(validate_rel_path(project_dir)?))
}

fn outcome_for_cancel(reason: CancelReason) -> Option<TaskOutcome> {
    match reason {
        CancelReason::ImmediateCancel | CancelReason::PauseReclaim => Some(TaskOutcome::Cancelled),
        CancelReason::Disconnect => None,
    }
}

async fn stage_inputs(
    assignment: &TaskAssignment,
    blobs: &BlobStore,
    work_dir: &Path,
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
) -> Result<(), Option<TaskOutcome>> {
    // Unity may rewrite project files on import. Keep the staged inputs private to the attempt.
    let allow_hard_links = !matches!(assignment.payload, TaskPayload::Unity { .. });
    for input in &assignment.inputs {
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
        stage_file(&cached, &dest, allow_hard_links)
            .await
            .map_err(|e| {
                Some(TaskOutcome::Failed {
                    error: format!("staging input {}: {e:#}", input.rel_path),
                })
            })?;
    }
    Ok(())
}

pub(crate) async fn stage_file(src: &Path, dest: &Path, allow_hard_links: bool) -> anyhow::Result<()> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    if allow_hard_links && tokio::fs::hard_link(src, dest).await.is_ok() {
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
    reclaim_grace: Duration,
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

    // Set once an owner pause starts a soft reclaim. Logs keep streaming until
    // the workload exits on its own or the deadline passes.
    let mut reclaim: Option<Reclaim> = None;

    let status = loop {
        let deadline = reclaim.as_ref().map(|r| r.deadline);
        tokio::select! {
            reason = wait_cancel_beyond_reclaim(cancel_rx, reclaim.is_some()) => {
                if reason == CancelReason::PauseReclaim && prepared.soft_reclaim {
                    reclaim = Some(begin_reclaim(
                        prepared,
                        task_id,
                        attempt,
                        reclaim_grace,
                        events,
                    ));
                } else {
                    cleanup_process(child, prepared.label, prepared.container_name.as_deref())
                        .await;
                    if reason != CancelReason::Disconnect {
                        flush_logs(events, task_id, attempt, &mut pending_logs, &mut pending_log_bytes);
                    }
                    return MonitorResult::Cancelled(reason);
                }
            }
            _ = sleep_until_opt(deadline) => {
                warn!(
                    workload = prepared.label,
                    "soft-reclaim grace expired; force removing workload"
                );
                cleanup_process(child, prepared.label, prepared.container_name.as_deref()).await;
                flush_logs(events, task_id, attempt, &mut pending_logs, &mut pending_log_bytes);
                return MonitorResult::Cancelled(CancelReason::PauseReclaim);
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
            status = child.wait(), if stdout.is_none() && stderr.is_none() => break status,
        }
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

    match status {
        Err(e) => MonitorResult::Error(e.into()),
        // A workload that shut down inside its grace period was still reclaimed.
        Ok(_) if reclaim.is_some() => MonitorResult::Cancelled(CancelReason::PauseReclaim),
        Ok(status) => MonitorResult::Exited {
            status,
            tail: tail_logs.into_iter().collect(),
        },
    }
}

/// A soft reclaim in progress: `docker stop` is running and the workload
/// is force removed at `deadline` if it has not exited by then.
struct Reclaim {
    deadline: Instant,
    _stop: Option<AbortOnDrop>,
}

fn begin_reclaim(
    prepared: &PreparedRun,
    task_id: TaskId,
    attempt: u32,
    grace: Duration,
    events: &mpsc::UnboundedSender<TaskEvent>,
) -> Reclaim {
    let deadline_at = protocol_now() + i64::try_from(grace.as_millis()).unwrap_or(i64::MAX);
    info!(
        task = %task_id.0,
        attempt,
        workload = prepared.label,
        grace_ms = grace.as_millis() as u64,
        "host paused; soft-reclaiming workload"
    );
    let _ = events.send(TaskEvent::Message(Box::new(AgentMessage::TaskReclaiming {
        task_id,
        attempt,
        deadline_at,
    })));
    let stop = prepared
        .container_name
        .clone()
        .map(|name| AbortOnDrop(tokio::spawn(docker_stop(name, grace))));
    Reclaim {
        deadline: Instant::now() + grace,
        _stop: stop,
    }
}

/// `docker stop` sends SIGTERM, then SIGKILL after `grace` (rounded up to whole seconds).
async fn docker_stop(container_name: String, grace: Duration) {
    let grace_secs = grace.as_millis().div_ceil(1000).to_string();
    let mut cmd = Command::new("docker");
    cmd.args(["stop", "--time", &grace_secs, &container_name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match cmd.status().await {
        Ok(status) if !status.success() => {
            warn!(container = container_name, %status, "docker stop failed");
        }
        Ok(_) => {}
        Err(e) => warn!(container = container_name, "spawning docker stop: {e}"),
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Aborts the task when dropped, so helpers never outlive the attempt.
struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Polls `addr` until the session answers, then sends `TaskEndpoint` once.
async fn probe_endpoint(
    addr: SocketAddr,
    task_id: TaskId,
    attempt: u32,
    interval: Duration,
    events: mpsc::UnboundedSender<TaskEvent>,
) {
    while !endpoint_ready(addr).await {
        tokio::time::sleep(interval).await;
    }
    info!(task = %task_id.0, attempt, %addr, "session endpoint is ready");
    let _ = events.send(TaskEvent::Message(Box::new(AgentMessage::TaskEndpoint {
        task_id,
        attempt,
        upstream_url: format!("http://{addr}"),
    })));
}

/// Docker's userland proxy accepts connections on a published port before
/// the server inside the container listens, then hangs up. So the port only
/// counts as ready once a request on it gets at least one byte back.
async fn endpoint_ready(addr: SocketAddr) -> bool {
    let probe = async {
        let mut stream = TcpStream::connect(addr).await?;
        stream
            .write_all(
                format!("GET / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
            )
            .await?;
        let mut byte = [0u8; 1];
        Ok::<_, std::io::Error>(stream.read(&mut byte).await? > 0)
    };
    matches!(
        tokio::time::timeout(ENDPOINT_PROBE_TIMEOUT, probe).await,
        Ok(Ok(true))
    )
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
    wait_cancel_beyond_reclaim(cancel_rx, false).await
}

/// The cancel reason, ignoring `PauseReclaim` while `reclaiming` so only an
/// escalation to a user cancel or a disconnect ends the grace period early.
async fn wait_cancel_beyond_reclaim(
    cancel_rx: &mut watch::Receiver<Option<CancelReason>>,
    reclaiming: bool,
) -> CancelReason {
    loop {
        match *cancel_rx.borrow_and_update() {
            Some(CancelReason::PauseReclaim) if reclaiming => {}
            Some(reason) => return reason,
            None => {}
        }
        if cancel_rx.changed().await.is_err() {
            return CancelReason::Disconnect;
        }
    }
}

/// Terminates the workload process group and, for container workloads, forcefully
/// removes the Docker container so no orphan container lingers after cancel or disconnect.
async fn cleanup_process(child: &mut Child, label: &str, container_name: Option<&str>) {
    signal_terminate(child).await;
    if let Some(name) = container_name {
        docker_rm_force(name, DOCKER_RM_TIMEOUT).await;
    }
    let forced_kill = finish_terminate(child, label).await;
    if forced_kill && let Some(name) = container_name {
        docker_rm_force(name, Duration::from_secs(2)).await;
    }
}

async fn signal_terminate(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: signaling the process group created by `process_group(0)`.
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGTERM);
        }
    }
    // Windows has no SIGTERM, so the whole tree ends at once.
    #[cfg(windows)]
    {
        if let Some(pid) = child.id() {
            let mut taskkill = Command::new("taskkill");
            taskkill
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            if tokio::time::timeout(Duration::from_secs(2), taskkill.status())
                .await
                .is_err()
            {
                warn!(pid, "taskkill timed out");
            }
        }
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

const MAX_GPU_DENOISE_PIXELS: u64 = 8192 * 8192;

/// Python expression passed to `--python-expr` to configure Cycles device selection
/// and optional Phase 3 render overrides. On a GPU it also denoises there and keeps the
/// scene loaded between frames, since Blender's defaults do both on the CPU while the GPU waits.
/// Frames above `MAX_GPU_DENOISE_PIXELS` keep Blender's own denoise device.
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
    // GPU denoising breaks very large frames (Blender issue #120686), so it runs only up to
    // MAX_GPU_DENOISE_PIXELS, measured after the resolution override above.
    script.push_str(&format!(
        "if scene.render.engine == 'CYCLES' and scene.cycles.device == 'GPU':\n\
         \x20   scale = scene.render.resolution_percentage / 100\n\
         \x20   pixels = scene.render.resolution_x * scale * scene.render.resolution_y * scale\n\
         \x20   if pixels <= {MAX_GPU_DENOISE_PIXELS} and hasattr(scene.cycles, 'denoising_use_gpu'):\n\
         \x20       scene.cycles.denoising_use_gpu = True\n\
         \x20   scene.render.use_persistent_data = True\n"
    ));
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
        push_env(&mut args, &var.key, &var.value);
    }
    push_gpu_flags(&mut args, use_gpu, whole_host, gpu_index);
    args.push(OsString::from(image));
    for arg in command {
        args.push(OsString::from(arg));
    }
    args
}

pub(crate) fn mount_arg(host_path: &Path, container_path: &str) -> OsString {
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
        assert!(strings[10].contains("scene.cycles.denoising_use_gpu = True"));
        assert!(strings[10].contains("scene.render.use_persistent_data = True"));
        assert_eq!(strings[11], "--python");
        assert_eq!(strings[12], "/work/t1-1/scripts/setup.py");
        assert_eq!(strings[13], "-f");
        assert_eq!(strings[14], "1,2,3,4");
    }

    #[test]
    fn gpu_denoise_is_bounded_by_final_frame_size_after_resolution_override() {
        let script = blender_setup_script(CyclesDevice::Auto, None, None, Some([15000, 10800]));
        let resolution = script.find("scene.render.resolution_percentage = 100").unwrap();
        let guard = script
            .find("pixels <= 67108864 and hasattr(scene.cycles, 'denoising_use_gpu')")
            .unwrap();
        assert!(resolution < guard, "{script}");
        assert!(script.contains("scene.render.use_persistent_data = True"));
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
    fn selects_newest_matching_engine_and_prefers_exact_versions() {
        let installs = |engine, versions: &[&str]| -> Vec<_> {
            versions
                .iter()
                .map(|version| EngineInstall {
                    engine,
                    version: (*version).into(),
                    path: String::new(),
                    source: Default::default(),
                })
                .collect()
        };
        let blender = installs(Engine::Blender, &["unknown", "4.2", "3.6", "4.10"]);
        assert_eq!(
            find_engine(&blender, Engine::Blender, None)
                .unwrap()
                .version,
            "4.10"
        );

        let unity = installs(
            Engine::Unity,
            &["6000.0.42f2", "6000.0.41p1", "6000.0.42b99", "6000.0.42f10"],
        );
        assert_eq!(
            find_engine(&unity, Engine::Unity, None).unwrap().version,
            "6000.0.42f10"
        );
        assert_eq!(
            find_engine(&unity, Engine::Unity, Some("6000.0.42"))
                .unwrap()
                .version,
            "6000.0.42f10"
        );
        assert!(find_engine(&unity, Engine::Unity, Some("6000.0.42f1")).is_none());

        let unreal = installs(Engine::Unreal, &["5.10", "5.4.3", "5.4"]);
        assert!(find_engine(&unreal, Engine::Unreal, Some("5.1")).is_none());
        assert_eq!(
            find_engine(&unreal, Engine::Unreal, Some("5.4"))
                .unwrap()
                .version,
            "5.4"
        );
    }

    #[test]
    fn builds_unreal_and_unity_args_and_matches_engine_versions() {
        let engines = vec![
            EngineInstall {
                engine: Engine::Unreal,
                version: "5.4.2".into(),
                path: "/opt/ue54/Engine/Binaries/Linux/UnrealEditor-Cmd".into(),
                source: Default::default(),
            },
            EngineInstall {
                engine: Engine::Unreal,
                version: "5.5.0".into(),
                path: "/opt/ue55/Engine/Binaries/Linux/UnrealEditor-Cmd".into(),
                source: Default::default(),
            },
            EngineInstall {
                engine: Engine::Unity,
                version: "6000.0.1f1".into(),
                path: "/opt/unity6/Editor/Unity".into(),
                source: Default::default(),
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

    fn caches() -> CacheDirs {
        CacheDirs::new(Path::new("/cache"))
    }

    fn env_var(key: &str, value: &str) -> EnvVar {
        EnvVar {
            key: key.into(),
            value: value.into(),
        }
    }

    fn session_launch<'a>(
        caches: &'a CacheDirs,
        runtime: SessionRuntime,
        command: &'a [String],
        env: &'a [EnvVar],
    ) -> SessionLaunch<'a> {
        SessionLaunch {
            container_name: "hosting-gpu-t-1",
            work_dir: Path::new("/state/work/t-1"),
            workspace_dir: Path::new("/state/workspaces/alice_github"),
            caches,
            job_id: JobId(Uuid::nil()),
            gpu_index: 1,
            bind: "100.64.0.12:41234".parse().unwrap(),
            runtime,
            image: "jupyter/pytorch:latest",
            command,
            env,
            port: 8888,
            base_path: "/sessions/abc",
            auth_token: "deadbeef",
            use_gpu: true,
            whole_host: false,
        }
    }

    fn gpu_flag(args: &[String]) -> Option<&str> {
        let pos = args.iter().position(|a| a == "--gpus")?;
        Some(args[pos + 1].as_str())
    }

    #[test]
    fn session_jupyter_defaults_to_jupyter_lab_with_mounts_env_and_gpu() {
        let caches = caches();
        let env = [env_var("SEED", "7")];
        let args = to_strings(&session_docker_args(&session_launch(
            &caches,
            SessionRuntime::Jupyter,
            &[],
            &env,
        )));

        assert_eq!(args[0..4], ["run", "--rm", "--name", "hosting-gpu-t-1"]);
        let p = args.iter().position(|a| a == "-p").unwrap();
        assert_eq!(args[p + 1], "100.64.0.12:41234:8888");
        for mount in [
            "/cache/huggingface:/cache/huggingface",
            "/cache/datasets:/datasets",
            "/cache/pip:/cache/pip",
            "/state/workspaces/alice_github:/workspace",
            "/state/work/t-1:/inputs:ro",
            "/state/work/t-1/out:/outputs",
        ] {
            let pos = args.iter().position(|a| a == mount).unwrap_or_else(|| {
                panic!("missing mount {mount} in {args:?}");
            });
            assert_eq!(args[pos - 1], "-v");
        }
        for var in [
            "HF_HOME=/cache/huggingface",
            "HUGGINGFACE_HUB_CACHE=/cache/huggingface/hub",
            "PIP_CACHE_DIR=/cache/pip",
            "OUT_DIR=/outputs",
            "SESSION_PORT=8888",
            "SESSION_BASE_PATH=/sessions/abc",
            "SESSION_TOKEN=deadbeef",
            &format!("JOB_ID={}", Uuid::nil()),
            "SEED=7",
        ] {
            let pos = args.iter().position(|a| a == var).unwrap_or_else(|| {
                panic!("missing env {var} in {args:?}");
            });
            assert_eq!(args[pos - 1], "-e");
        }
        assert_eq!(gpu_flag(&args), Some("device=1"));

        let image = args
            .iter()
            .position(|a| a == "jupyter/pytorch:latest")
            .unwrap();
        assert_eq!(
            args[image + 1..],
            [
                "jupyter",
                "lab",
                "--ip=0.0.0.0",
                "--port=8888",
                "--no-browser",
                "--allow-root",
                "--ServerApp.base_url=/sessions/abc",
                "--ServerApp.token=deadbeef",
                "--ServerApp.allow_origin=*",
                "--notebook-dir=/workspace",
            ]
        );
    }

    #[test]
    fn session_custom_command_and_image_entrypoint_runtimes() {
        let caches = caches();
        let cmd = vec![
            "python".to_string(),
            "main.py".to_string(),
            "--listen".to_string(),
        ];
        let jupyter_custom = to_strings(&session_docker_args(&session_launch(
            &caches,
            SessionRuntime::Jupyter,
            &cmd,
            &[],
        )));
        assert_eq!(
            jupyter_custom[jupyter_custom.len() - 4..],
            ["jupyter/pytorch:latest", "python", "main.py", "--listen"]
        );
        assert!(!jupyter_custom.iter().any(|a| a == "lab"));

        for runtime in [
            SessionRuntime::ComfyUi,
            SessionRuntime::Vllm,
            SessionRuntime::Custom,
        ] {
            let args = to_strings(&session_docker_args(&session_launch(
                &caches,
                runtime,
                &[],
                &[],
            )));
            assert_eq!(
                args.last().unwrap(),
                "jupyter/pytorch:latest",
                "{runtime:?}"
            );
        }
    }

    #[test]
    fn session_gpu_flags_follow_use_gpu_and_whole_host() {
        let caches = caches();
        let mut launch = session_launch(&caches, SessionRuntime::Vllm, &[], &[]);
        launch.whole_host = true;
        assert_eq!(
            gpu_flag(&to_strings(&session_docker_args(&launch))),
            Some("all")
        );
        launch.use_gpu = false;
        assert_eq!(gpu_flag(&to_strings(&session_docker_args(&launch))), None);
    }

    #[test]
    fn session_binds_the_tailnet_address_when_present_else_loopback() {
        let mut caps = HostCapabilities::default();
        assert_eq!(session_bind_ip(&caps), IpAddr::V4(Ipv4Addr::LOCALHOST));
        caps.tailscale_ip = Some("100.64.0.12".into());
        assert_eq!(
            session_bind_ip(&caps),
            "100.64.0.12".parse::<IpAddr>().unwrap()
        );
        caps.tailscale_ip = Some("not an ip".into());
        assert_eq!(session_bind_ip(&caps), IpAddr::V4(Ipv4Addr::LOCALHOST));
    }

    fn temp_state() -> (PathBuf, StateDir) {
        let base = std::env::temp_dir().join(format!("hosting-gpu-runner-{}", Uuid::new_v4()));
        let state = StateDir::new(base.join("state")).unwrap();
        (base, state)
    }

    fn docker_env(docker: bool, docker_gpu: bool) -> RunnerEnv {
        RunnerEnv {
            engines: vec![],
            gpu_count: 4,
            capabilities: HostCapabilities {
                docker,
                docker_gpu,
                ..Default::default()
            },
            reclaim_grace: DEFAULT_RECLAIM_GRACE,
        }
    }

    fn assignment(payload: TaskPayload) -> TaskAssignment {
        TaskAssignment {
            tasks_per_gpu: 1,
            task_id: TaskId(Uuid::new_v4()),
            job_id: JobId(Uuid::nil()),
            attempt: 3,
            gpu_index: 2,
            inputs: vec![],
            payload,
        }
    }

    #[test]
    fn unity_receives_the_same_shard_environment_as_a_script() {
        let (base, state) = temp_state();
        let a = assignment(TaskPayload::Unity {
            task_index: 2,
            task_count: 4,
            project_dir: ".".into(),
            execute_method: "ScreenshotCapture.Run".into(),
            build_target: None,
            engine_version: Some("6000.0".into()),
            extra_args: vec![],
            no_graphics: false,
        });
        let work = state.work_dir(a.task_id, a.attempt);
        let mut env = docker_env(false, false);
        env.engines.push(EngineInstall {
            engine: Engine::Unity,
            path: "/opt/6000.0.42f1/Editor/Unity".into(),
            version: "6000.0.42f1".into(),
            source: Default::default(),
        });
        let prepared = prepare_run(&a, &env, &work, &base.join("cache"), &state).unwrap();
        assert!(prepared.envs.contains(&("TASK_INDEX".into(), "2".into())));
        assert!(prepared.envs.contains(&("TASK_COUNT".into(), "4".into())));
        assert!(!prepared.args.contains(&"-nographics".into()));
    }

    fn session_payload(persist_workspace: bool, use_gpu: bool) -> TaskPayload {
        TaskPayload::Session {
            runtime: SessionRuntime::Jupyter,
            image: "jupyter/pytorch:latest".into(),
            command: vec![],
            env: vec![],
            port: 8888,
            persist_workspace,
            owner: protocol::UserLogin("../alice@github".into()),
            base_path: "/sessions/abc".into(),
            auth_token: "tok".into(),
            use_gpu,
            whole_host: false,
        }
    }

    #[test]
    fn prepares_a_session_on_loopback_with_a_sanitized_per_user_workspace() {
        let (base, state) = temp_state();
        let a = assignment(session_payload(true, true));
        let work = state.work_dir(a.task_id, a.attempt);
        let prepared = prepare_run(
            &a,
            &docker_env(true, true),
            &work,
            &base.join("cache"),
            &state,
        )
        .unwrap();

        let bind = prepared.endpoint.expect("session has an endpoint");
        assert_eq!(bind.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_ne!(bind.port(), 0);
        assert_eq!(prepared.container_name, Some(container_name(a.task_id, 3)));
        assert!(prepared.soft_reclaim);

        let args = to_strings(&prepared.args);
        assert!(args.contains(&format!("127.0.0.1:{}:8888", bind.port())));
        let workspace = state.workspace_dir("../alice@github");
        assert!(workspace.ends_with("workspaces/.._alice_github"));
        assert!(args.contains(&format!("{}:/workspace", workspace.display())));
        assert!(prepared.ensure_dirs.contains(&workspace));
        assert!(prepared.ensure_dirs.contains(&base.join("cache/pip")));

        let ephemeral = assignment(session_payload(false, true));
        let work = state.work_dir(ephemeral.task_id, ephemeral.attempt);
        let prepared = prepare_run(
            &ephemeral,
            &docker_env(true, true),
            &work,
            &base.join("cache"),
            &state,
        )
        .unwrap();
        let args = to_strings(&prepared.args);
        assert!(args.contains(&format!("{}:/workspace", work.join("workspace").display())));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn session_and_distributed_require_docker_and_docker_gpu() {
        let (base, state) = temp_state();
        let cache = base.join("cache");
        let distributed = |use_gpu| TaskPayload::Distributed {
            image: "img".into(),
            command: vec![],
            env: vec![],
            node_rank: 0,
            world_size: 2,
            master_addr: "100.64.0.1".into(),
            master_port: 29500,
            use_gpu,
            whole_host: true,
        };
        for payload in [session_payload(true, true), distributed(true)] {
            let a = assignment(payload);
            let work = state.work_dir(a.task_id, a.attempt);
            let err =
                prepare_run(&a, &docker_env(false, false), &work, &cache, &state).unwrap_err();
            assert!(err.contains("docker is not available"), "{err}");
            let err = prepare_run(&a, &docker_env(true, false), &work, &cache, &state).unwrap_err();
            assert!(err.contains("GPUs"), "{err}");
            assert!(prepare_run(&a, &docker_env(true, true), &work, &cache, &state).is_ok());
        }
        for payload in [session_payload(true, false), distributed(false)] {
            let a = assignment(payload);
            let work = state.work_dir(a.task_id, a.attempt);
            assert!(prepare_run(&a, &docker_env(true, false), &work, &cache, &state).is_ok());
        }

        let unassigned = assignment(TaskPayload::Distributed {
            image: "img".into(),
            command: vec![],
            env: vec![],
            node_rank: 2,
            world_size: 2,
            master_addr: "".into(),
            master_port: 29500,
            use_gpu: false,
            whole_host: false,
        });
        let work = state.work_dir(unassigned.task_id, 3);
        let err =
            prepare_run(&unassigned, &docker_env(true, true), &work, &cache, &state).unwrap_err();
        assert!(err.contains("master_addr"), "{err}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn only_ai_workloads_get_a_soft_reclaim() {
        let (base, state) = temp_state();
        let cache = base.join("cache");
        let command = assignment(TaskPayload::Command {
            script: "true".into(),
            env: vec![],
            task_index: 0,
            task_count: 1,
            whole_host: false,
        });
        let container = assignment(TaskPayload::Container {
            image: "img".into(),
            command: vec![],
            env: vec![],
            task_index: 0,
            task_count: 1,
            use_gpu: false,
            whole_host: false,
        });
        let env = docker_env(true, true);
        let work = state.work_dir(command.task_id, 3);
        assert!(
            !prepare_run(&command, &env, &work, &cache, &state)
                .unwrap()
                .soft_reclaim
        );
        assert!(
            prepare_run(&container, &env, &work, &cache, &state)
                .unwrap()
                .soft_reclaim
        );
        let _ = std::fs::remove_dir_all(base);
    }

    fn distributed_launch<'a>(caches: &'a CacheDirs, env: &'a [EnvVar]) -> DistributedLaunch<'a> {
        DistributedLaunch {
            container_name: "hosting-gpu-t-1",
            work_dir: Path::new("/state/work/t-1"),
            caches,
            job_id: JobId(Uuid::nil()),
            gpu_index: 0,
            image: "pytorch/pytorch:latest",
            command: &[],
            env,
            node_rank: 1,
            world_size: 3,
            master_addr: "100.64.0.1",
            master_port: 29500,
            local_world_size: 4,
            on_tailnet: true,
            use_gpu: true,
            whole_host: true,
        }
    }

    #[test]
    fn distributed_rank_uses_host_networking_and_torch_rendezvous_env() {
        let caches = caches();
        let cmd = vec!["torchrun".to_string(), "train.py".to_string()];
        let mut launch = distributed_launch(&caches, &[]);
        launch.command = &cmd;
        let args = to_strings(&distributed_docker_args(&launch));

        assert_eq!(args[0..4], ["run", "--rm", "--name", "hosting-gpu-t-1"]);
        let net = args.iter().position(|a| a == "--network").unwrap();
        assert_eq!(args[net + 1], "host");
        assert!(args.contains(&"--ipc=host".to_string()));
        for mount in [
            "/state/work/t-1:/work",
            "/state/work/t-1/out:/outputs",
            "/cache/huggingface:/cache/huggingface",
            "/cache/datasets:/datasets",
            "/cache/pip:/cache/pip",
        ] {
            assert!(args.contains(&mount.to_string()), "missing {mount}");
        }
        for var in [
            "MASTER_ADDR=100.64.0.1",
            "MASTER_PORT=29500",
            "WORLD_SIZE=3",
            "NODE_RANK=1",
            "RANK=1",
            "LOCAL_WORLD_SIZE=4",
            "NCCL_SOCKET_IFNAME=tailscale0",
            "OUT_DIR=/outputs",
            "WORK_DIR=/work",
            "HF_HOME=/cache/huggingface",
            &format!("JOB_ID={}", Uuid::nil()),
        ] {
            let pos = args.iter().position(|a| a == var).unwrap_or_else(|| {
                panic!("missing env {var} in {args:?}");
            });
            assert_eq!(args[pos - 1], "-e");
        }
        assert_eq!(gpu_flag(&args), Some("all"));
        assert_eq!(
            args[args.len() - 3..],
            ["pytorch/pytorch:latest", "torchrun", "train.py"]
        );
    }

    #[test]
    fn distributed_nccl_interface_respects_user_env_and_tailnet() {
        let caches = caches();
        let user = [
            env_var("NCCL_SOCKET_IFNAME", "eth0"),
            env_var("MASTER_PORT", "1"),
        ];
        let args = to_strings(&distributed_docker_args(&distributed_launch(
            &caches, &user,
        )));
        assert!(!args.contains(&"NCCL_SOCKET_IFNAME=tailscale0".to_string()));
        assert!(args.contains(&"NCCL_SOCKET_IFNAME=eth0".to_string()));
        // User env comes after ours so docker keeps the user's value.
        let ours = args.iter().position(|a| a == "MASTER_PORT=29500").unwrap();
        let theirs = args.iter().position(|a| a == "MASTER_PORT=1").unwrap();
        assert!(theirs > ours);

        let mut off_tailnet = distributed_launch(&caches, &[]);
        off_tailnet.on_tailnet = false;
        off_tailnet.use_gpu = false;
        let args = to_strings(&distributed_docker_args(&off_tailnet));
        assert!(!args.iter().any(|a| a.starts_with("NCCL_SOCKET_IFNAME=")));
        assert_eq!(gpu_flag(&args), None);
    }

    fn drain(rx: &mut mpsc::UnboundedReceiver<TaskEvent>) -> Vec<AgentMessage> {
        let mut out = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let TaskEvent::Message(msg) = event {
                out.push(*msg);
            }
        }
        out
    }

    #[tokio::test]
    async fn probe_sends_task_endpoint_once_the_server_answers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            // Like docker-proxy before the app listens: accept, then hang up.
            for _ in 0..2 {
                let (sock, _) = listener.accept().await.unwrap();
                drop(sock);
            }
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 256];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                    .await;
            }
        });

        let (tx, mut rx) = mpsc::unbounded_channel();
        let task_id = TaskId(Uuid::new_v4());
        tokio::time::timeout(
            Duration::from_secs(5),
            probe_endpoint(addr, task_id, 2, Duration::from_millis(20), tx),
        )
        .await
        .expect("probe never saw the server answer");
        let msgs = drain(&mut rx);
        assert_eq!(
            msgs,
            vec![AgentMessage::TaskEndpoint {
                task_id,
                attempt: 2,
                upstream_url: format!("http://127.0.0.1:{}", addr.port()),
            }]
        );
    }

    #[tokio::test]
    async fn probe_waits_while_nothing_listens_or_the_proxy_hangs_up() {
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        assert!(!endpoint_ready(closed).await);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (sock, _) = listener.accept().await.unwrap();
                drop(sock);
            }
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let probe = probe_endpoint(addr, TaskId(Uuid::nil()), 1, Duration::from_millis(20), tx);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), probe)
                .await
                .is_err(),
            "probe reported ready against a server that only hangs up"
        );
        assert!(drain(&mut rx).is_empty());
    }

    fn shell_run(script: &str, soft_reclaim: bool) -> PreparedRun {
        PreparedRun {
            label: "test",
            program: PathBuf::from("sh"),
            args: vec![OsString::from("-c"), OsString::from(script)],
            envs: Vec::new(),
            current_dir: None,
            ensure_dirs: Vec::new(),
            progress_mode: ProgressMode::Generic,
            parse_frame_numbers: false,
            // Never exists, so `docker stop` / `docker rm -f` are no-ops.
            container_name: Some(format!("hosting-gpu-test-{}", Uuid::new_v4())),
            soft_reclaim,
            endpoint: None,
        }
    }

    struct Run {
        result: MonitorResult,
        elapsed: Duration,
        messages: Vec<AgentMessage>,
        started_ms: i64,
    }

    /// Runs `script`, sends each `(delay, reason)` cancel in turn, and waits
    /// for `monitor_process` to return.
    async fn run_with_cancels(
        script: &str,
        soft_reclaim: bool,
        grace: Duration,
        cancels: Vec<(Duration, CancelReason)>,
    ) -> Run {
        let prepared = shell_run(script, soft_reclaim);
        let mut child = spawn_workload(&prepared).unwrap();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let (cancel_tx, mut cancel_rx) = watch::channel(None);
        tokio::spawn(async move {
            for (delay, reason) in cancels {
                tokio::time::sleep(delay).await;
                cancel_tx.send_replace(Some(reason));
            }
            std::future::pending::<()>().await;
        });
        let started_ms = protocol_now();
        let started = Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            monitor_process(
                &mut child,
                &prepared,
                TaskId(Uuid::nil()),
                1,
                grace,
                &events_tx,
                &mut cancel_rx,
            ),
        )
        .await
        .expect("monitor_process hung");
        Run {
            result,
            elapsed: started.elapsed(),
            messages: drain(&mut events_rx),
            started_ms,
        }
    }

    fn reclaim_deadlines(messages: &[AgentMessage]) -> Vec<i64> {
        messages
            .iter()
            .filter_map(|m| match m {
                AgentMessage::TaskReclaiming { deadline_at, .. } => Some(*deadline_at),
                _ => None,
            })
            .collect()
    }

    fn log_lines(messages: &[AgentMessage]) -> Vec<String> {
        messages
            .iter()
            .filter_map(|m| match m {
                AgentMessage::TaskLog { lines, .. } => Some(lines.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// Runs until signalled. Nothing signals it during the grace period
    /// because the fake container name makes `docker stop` a no-op.
    const RUNS_UNTIL_SIGNALLED: &str = "trap 'exit 0' TERM; while :; do sleep 0.05; done";

    #[tokio::test]
    async fn owner_pause_soft_reclaims_an_ai_workload_until_the_grace_deadline() {
        let grace = Duration::from_millis(600);
        let run = run_with_cancels(
            RUNS_UNTIL_SIGNALLED,
            true,
            grace,
            vec![(Duration::from_millis(100), CancelReason::PauseReclaim)],
        )
        .await;

        assert!(matches!(
            run.result,
            MonitorResult::Cancelled(CancelReason::PauseReclaim)
        ));
        assert_eq!(
            outcome_for_cancel(CancelReason::PauseReclaim),
            Some(TaskOutcome::Cancelled)
        );
        let deadlines = reclaim_deadlines(&run.messages);
        assert_eq!(deadlines.len(), 1, "{:?}", run.messages);
        let expected = run.started_ms + 100 + grace.as_millis() as i64;
        assert!(
            (deadlines[0] - expected).abs() < 300,
            "deadline {} not near {expected}",
            deadlines[0]
        );
        assert!(
            run.elapsed >= Duration::from_millis(100) + grace,
            "stopped after {:?}, before the grace period ended",
            run.elapsed
        );
        assert!(
            run.elapsed < Duration::from_secs(8),
            "took {:?}",
            run.elapsed
        );
    }

    #[tokio::test]
    async fn a_workload_that_exits_during_the_grace_period_is_still_cancelled() {
        let run = run_with_cancels(
            "sleep 0.3; echo saved-to-workspace",
            true,
            Duration::from_secs(30),
            vec![(Duration::ZERO, CancelReason::PauseReclaim)],
        )
        .await;
        assert!(matches!(
            run.result,
            MonitorResult::Cancelled(CancelReason::PauseReclaim)
        ));
        assert_eq!(reclaim_deadlines(&run.messages).len(), 1);
        assert!(
            run.elapsed < Duration::from_secs(5),
            "took {:?}",
            run.elapsed
        );
        assert!(
            log_lines(&run.messages).contains(&"saved-to-workspace".to_string()),
            "shutdown logs keep streaming during the grace period"
        );
    }

    #[tokio::test]
    async fn user_cancel_and_non_ai_pause_stop_immediately() {
        for (soft_reclaim, reason) in [
            (true, CancelReason::ImmediateCancel),
            (false, CancelReason::PauseReclaim),
        ] {
            let run = run_with_cancels(
                "sleep 30",
                soft_reclaim,
                Duration::from_secs(30),
                vec![(Duration::from_millis(100), reason)],
            )
            .await;
            assert!(
                matches!(run.result, MonitorResult::Cancelled(r) if r == reason),
                "{soft_reclaim} {reason:?}"
            );
            assert!(reclaim_deadlines(&run.messages).is_empty());
            assert!(
                run.elapsed < Duration::from_secs(8),
                "took {:?}",
                run.elapsed
            );
        }
    }

    #[tokio::test]
    async fn a_user_cancel_during_the_grace_period_stops_at_once() {
        let run = run_with_cancels(
            "sleep 30",
            true,
            Duration::from_secs(30),
            vec![
                (Duration::from_millis(50), CancelReason::PauseReclaim),
                (Duration::from_millis(200), CancelReason::ImmediateCancel),
            ],
        )
        .await;
        assert!(matches!(
            run.result,
            MonitorResult::Cancelled(CancelReason::ImmediateCancel)
        ));
        assert_eq!(reclaim_deadlines(&run.messages).len(), 1);
        assert!(
            run.elapsed >= Duration::from_millis(200),
            "pause stopped it early"
        );
        assert!(
            run.elapsed < Duration::from_secs(8),
            "took {:?}",
            run.elapsed
        );
    }
}
