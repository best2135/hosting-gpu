//! `hosting-gpu` CLI and stdio MCP server for GPU offload across the tailnet.
#![recursion_limit = "256"]

mod client;
mod mcp;
mod mcp_http;
mod sandbox;
mod update;

use std::{path::PathBuf, str::FromStr, time::Duration};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use protocol::{CyclesDevice, EnvVar, HostId, HostStatus, JobId, JobSpec, SessionRuntime, TaskId};
use uuid::Uuid;

use crate::client::{
    CoordinatorClient, SubmitOutcome, WaitOptions, parse_env_var, resolve_coordinator_url,
    session_defaults, vram_gb_to_bytes,
};

#[derive(Parser)]
#[command(
    name = "hosting-gpu",
    version,
    about = "CLI & stdio MCP server for the hosting-gpu distributed GPU cluster"
)]
struct Args {
    /// Coordinator base URL (falls back to HOSTING_GPU_URL, ~/.config/hosting-gpu/coordinator-url, or http://127.0.0.1:7420).
    #[arg(long, global = true, env = "HOSTING_GPU_URL")]
    coordinator: Option<String>,
    /// Output raw JSON responses instead of formatted text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum RuntimeArg {
    Jupyter,
    #[value(alias = "comfyui")]
    ComfyUi,
    Vllm,
    Custom,
}

impl From<RuntimeArg> for SessionRuntime {
    fn from(value: RuntimeArg) -> Self {
        match value {
            RuntimeArg::Jupyter => Self::Jupyter,
            RuntimeArg::ComfyUi => Self::ComfyUi,
            RuntimeArg::Vllm => Self::Vllm,
            RuntimeArg::Custom => Self::Custom,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum DeviceArg {
    Auto,
    Optix,
    Cuda,
    Hip,
    Metal,
    Cpu,
}

impl From<DeviceArg> for CyclesDevice {
    fn from(value: DeviceArg) -> Self {
        match value {
            DeviceArg::Auto => Self::Auto,
            DeviceArg::Optix => Self::Optix,
            DeviceArg::Cuda => Self::Cuda,
            DeviceArg::Hip => Self::Hip,
            DeviceArg::Metal => Self::Metal,
            DeviceArg::Cpu => Self::Cpu,
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Show the coordinator caller identity (`GET /api/me`).
    Whoami,
    /// List cluster hosts, GPUs, capabilities, and live utilization.
    Hosts,
    /// List recent jobs (newest first).
    Jobs {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Show detailed job status, task breakdown, artifacts, and session URL.
    Status { job_id: String },
    /// Fetch stdout/stderr logs for a task.
    Logs {
        task_id: String,
        #[arg(long, default_value_t = 200)]
        tail: usize,
    },
    /// Wait for a job to finish, optionally downloading outputs.
    Wait {
        job_id: String,
        #[arg(long, default_value_t = 600)]
        timeout_secs: u64,
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Download all artifacts produced by a job into a directory.
    Download { job_id: String, out_dir: PathBuf },
    /// Cancel a queued or running job / session.
    Cancel { job_id: String },
    /// Pause a host you own (triggers 60s soft reclaim for AI/session jobs).
    Pause { host_id: String },
    /// Resume a paused host you own.
    Resume { host_id: String },
    /// Submit a native shell/Python script job (supports N-way fanout via --tasks).
    RunScript {
        script: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(long = "env")]
        env: Vec<String>,
        #[arg(long, default_value_t = 1)]
        tasks: u32,
        /// Maximum concurrent tasks from this job per GPU or CPU slot. Whole-host jobs run one.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=8))]
        tasks_per_gpu: u32,
        #[arg(long)]
        min_vram_gb: Option<f64>,
        #[arg(long)]
        min_cuda: Option<String>,
        #[arg(long)]
        whole_host: bool,
        #[arg(long = "host")]
        target_hosts: Vec<String>,
        #[arg(long)]
        wait: bool,
        #[arg(long, default_value_t = 300)]
        timeout_secs: u64,
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Submit a GPU or CPU Docker container batch job.
    RunContainer {
        image: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(long = "env")]
        env: Vec<String>,
        #[arg(long, default_value_t = 1)]
        tasks: u32,
        /// Maximum concurrent tasks from this job per GPU or CPU slot. Whole-host jobs run one.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=8))]
        tasks_per_gpu: u32,
        #[arg(long)]
        cpu: bool,
        #[arg(long)]
        min_vram_gb: Option<f64>,
        #[arg(long)]
        min_cuda: Option<String>,
        #[arg(long)]
        whole_host: bool,
        #[arg(long = "host")]
        target_hosts: Vec<String>,
        #[arg(long)]
        wait: bool,
        #[arg(long, default_value_t = 300)]
        timeout_secs: u64,
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Launch an interactive GPU session (JupyterLab, ComfyUI, vLLM, or custom web UI).
    Session {
        runtime: RuntimeArg,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        image: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(long = "env")]
        env: Vec<String>,
        #[arg(long)]
        no_persist: bool,
        #[arg(long)]
        cpu: bool,
        #[arg(long)]
        min_vram_gb: Option<f64>,
        #[arg(long)]
        min_cuda: Option<String>,
        #[arg(long)]
        whole_host: bool,
        #[arg(long = "host")]
        target_hosts: Vec<String>,
        #[arg(long)]
        no_wait: bool,
        #[arg(long, default_value_t = 120)]
        timeout_secs: u64,
        /// Identical containers behind one swarm URL (vllm or custom only).
        #[arg(long, default_value_t = 1)]
        replicas: u32,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Launch a gang-scheduled multi-node distributed Docker job.
    Distributed {
        image: String,
        #[arg(long)]
        nodes: u32,
        #[arg(long, default_value_t = 29500)]
        master_port: u16,
        #[arg(long)]
        name: Option<String>,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(long = "env")]
        env: Vec<String>,
        #[arg(long)]
        cpu: bool,
        #[arg(long)]
        min_vram_gb: Option<f64>,
        #[arg(long)]
        min_cuda: Option<String>,
        #[arg(long)]
        no_whole_host: bool,
        #[arg(long = "host")]
        target_hosts: Vec<String>,
        #[arg(long)]
        wait: bool,
        #[arg(long, default_value_t = 600)]
        timeout_secs: u64,
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Upload and render a Blender .blend scene across GPU hosts.
    RenderBlender {
        blend_file: PathBuf,
        #[arg(long)]
        frames: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        scene: Option<String>,
        #[arg(long, default_value_t = 4)]
        chunk_size: u32,
        #[arg(long, default_value = "PNG")]
        format: String,
        #[arg(long, value_enum, default_value_t = DeviceArg::Auto)]
        device: DeviceArg,
        #[arg(long)]
        render_engine: Option<String>,
        #[arg(long)]
        samples: Option<u32>,
        #[arg(long, value_parser = parse_resolution)]
        resolution: Option<[u32; 2]>,
        #[arg(long)]
        python_script: Option<PathBuf>,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(long)]
        encode_video: bool,
        #[arg(long)]
        fps: Option<u32>,
        #[arg(long)]
        crf: Option<u8>,
        #[arg(long = "host")]
        target_hosts: Vec<String>,
        #[arg(long)]
        wait: bool,
        #[arg(long, default_value_t = 600)]
        timeout_secs: u64,
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Submit an Unreal Engine 5 Movie Render Queue job.
    RenderUnreal {
        #[arg(long)]
        project_file: String,
        #[arg(long)]
        map: String,
        #[arg(long)]
        sequence: String,
        #[arg(long)]
        config: String,
        #[arg(long)]
        frames: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 10)]
        chunk_size: u32,
        #[arg(long)]
        engine_version: Option<String>,
        #[arg(long)]
        encode_video: bool,
        #[arg(long)]
        fps: Option<u32>,
        #[arg(long)]
        crf: Option<u8>,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(long = "host")]
        target_hosts: Vec<String>,
    },
    /// Submit a Unity batchmode build or GPU render/lightmap job.
    /// With `--no-graphics` it also runs on hosts without a GPU.
    RunUnity {
        /// Number of Unity tasks. Use TASK_INDEX and TASK_COUNT to split the work.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=256))]
        task_count: u32,
        /// Maximum concurrent Unity tasks from this job per GPU.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=8))]
        tasks_per_gpu: u32,
        #[arg(long)]
        execute_method: String,
        #[arg(long, default_value = ".")]
        project_dir: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        build_target: Option<String>,
        #[arg(long)]
        engine_version: Option<String>,
        #[arg(long = "extra-arg")]
        extra_args: Vec<String>,
        #[arg(long)]
        no_graphics: bool,
        #[arg(long = "input")]
        inputs: Vec<PathBuf>,
        #[arg(long = "host")]
        target_hosts: Vec<String>,
    },
    /// Run the MCP server: newline-delimited JSON-RPC 2.0 over stdio, or streamable HTTP at
    /// `http://ADDR/mcp` with `--http` (for OpenBot and other HTTP-only MCP clients).
    Mcp {
        /// Serve MCP over HTTP at this address instead of stdio. `--http` alone binds 127.0.0.1:7421.
        #[arg(long, value_name = "ADDR", num_args = 0..=1, default_missing_value = "127.0.0.1:7421")]
        http: Option<std::net::SocketAddr>,
    },
}

fn parse_resolution(raw: &str) -> Result<[u32; 2], String> {
    let (w, h) = raw
        .split_once(['x', 'X'])
        .ok_or_else(|| "expected WxH resolution (e.g. 1920x1080)".to_string())?;
    let w: u32 = w.trim().parse().map_err(|_| "invalid width".to_string())?;
    let h: u32 = h.trim().parse().map_err(|_| "invalid height".to_string())?;
    if w == 0 || h == 0 {
        return Err("resolution dimensions must be >= 1".into());
    }
    Ok([w, h])
}

fn parse_envs(raw: &[String]) -> anyhow::Result<Vec<EnvVar>> {
    raw.iter().map(|s| parse_env_var(s)).collect()
}

fn parse_hosts(raw: &[String]) -> anyhow::Result<Vec<HostId>> {
    raw.iter()
        .map(|s| {
            Ok(HostId(
                Uuid::from_str(s.trim()).with_context(|| format!("invalid host UUID {s:?}"))?,
            ))
        })
        .collect()
}

fn parse_job_id(raw: &str) -> anyhow::Result<JobId> {
    Ok(JobId(
        Uuid::from_str(raw.trim()).with_context(|| format!("invalid job UUID {raw:?}"))?,
    ))
}

async fn serve_mcp(
    client: CoordinatorClient,
    http: Option<std::net::SocketAddr>,
) -> anyhow::Result<()> {
    match http {
        Some(addr) => mcp_http::run_mcp_http_server(client, addr).await,
        None => mcp::run_mcp_server(client).await,
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let url = resolve_coordinator_url(args.coordinator.as_deref());
    let client = CoordinatorClient::new(url)?;
    let as_json = args.json;

    // The update runs beside the command and only replaces the file on disk.
    if let Cmd::Mcp { http } = args.command {
        let updating = client.clone();
        tokio::spawn(async move { update::report(update::run(&updating).await) });
        return serve_mcp(client, http).await;
    }
    let (result, updated) = tokio::join!(
        run(args.command, client.clone(), as_json),
        update::run(&client)
    );
    update::report(updated);
    result
}

async fn run(command: Cmd, client: CoordinatorClient, as_json: bool) -> anyhow::Result<()> {
    match command {
        Cmd::Mcp { http } => serve_mcp(client, http).await,
        Cmd::Whoami => {
            let me = client.me().await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&me)?);
            } else {
                println!(
                    "{} ({}) @ {}",
                    me.display_name,
                    me.login.0,
                    client.base_url()
                );
            }
            Ok(())
        }
        Cmd::Hosts => {
            let hosts = client.hosts().await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&hosts)?);
                return Ok(());
            }
            if hosts.is_empty() {
                println!("No hosts registered with {}", client.base_url());
                return Ok(());
            }
            for entry in hosts {
                let h = &entry.host;
                let latest = entry.recent.last();
                let status = match h.status {
                    HostStatus::Idle => "idle",
                    HostStatus::Busy => "busy",
                    HostStatus::Paused => "paused",
                    HostStatus::Offline => "offline",
                };
                let gpus = if h.spec.gpus.is_empty() {
                    "CPU only".to_string()
                } else {
                    h.spec
                        .gpus
                        .iter()
                        .map(|g| {
                            let vram_gb = g.vram_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                            let tele = latest
                                .and_then(|s| s.gpus.iter().find(|gt| gt.index == g.index))
                                .map_or_else(String::new, |t| {
                                    format!(" {:.0}% {:.0}C", t.util_pct, t.temp_c)
                                });
                            format!(
                                "[{}] {} ({:.0} GiB, CUDA {}{})",
                                g.index,
                                g.name,
                                vram_gb,
                                g.cuda_version.as_deref().unwrap_or("?"),
                                tele
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let caps = &h.spec.capabilities;
                let engines = if h.spec.engines.is_empty() {
                    "none".to_string()
                } else {
                    h.spec
                        .engines
                        .iter()
                        .map(|e| format!("{:?}:{}", e.engine, e.version))
                        .collect::<Vec<_>>()
                        .join(",")
                };
                println!(
                    "{} ({})  status={status}  docker={} docker_gpu={} ffmpeg={} sh={} tailnet={}  engines=[{engines}]  gpus=[{gpus}]",
                    h.spec.hostname,
                    h.id.0,
                    caps.docker,
                    caps.docker_gpu,
                    caps.ffmpeg,
                    caps.shell,
                    caps.tailscale_ip.as_deref().unwrap_or("-"),
                );
            }
            Ok(())
        }
        Cmd::Jobs { limit } => {
            let mut jobs = client.list_jobs().await?;
            jobs.truncate(limit);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&jobs)?);
                return Ok(());
            }
            for j in jobs {
                println!(
                    "{}  status={:?}  tasks={}/{}  name={:?}  url={}",
                    j.id.0,
                    j.status,
                    j.tasks_succeeded,
                    j.tasks_total,
                    j.name,
                    client.full_url(&format!("/jobs/{}", j.id.0)),
                );
            }
            Ok(())
        }
        Cmd::Status { job_id } => {
            let id = parse_job_id(&job_id)?;
            let detail = client.get_job(id).await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&detail)?);
                return Ok(());
            }
            println!(
                "Job {} ({:?}) status={:?} tasks={}/{} frames={}/{}",
                detail.job.id.0,
                detail.job.name,
                detail.job.status,
                detail.job.tasks_succeeded,
                detail.job.tasks_total,
                detail.job.frames_done,
                detail.job.frames_total,
            );
            println!("Dashboard: {}", client.full_url(&format!("/jobs/{}", id.0)));
            if let Some(swarm) = detail.job.swarm_path() {
                println!("Swarm: {}", client.full_url(&swarm));
            }
            for task in &detail.tasks {
                println!(
                    "  task {} #{}: status={:?} host={} gpu={:?} ep={} reclaim={:?}",
                    task.id.0,
                    task.index,
                    task.status,
                    task.host
                        .map_or_else(|| "-".to_string(), |h| h.0.to_string()),
                    task.gpu_index,
                    task.endpoint_url
                        .as_deref()
                        .map_or_else(|| "-".to_string(), |u| client.full_url(u)),
                    task.reclaim_deadline_at,
                );
            }
            for art in &detail.artifacts {
                println!(
                    "  artifact {} ({} bytes) hash={}",
                    art.rel_path, art.size_bytes, art.hash.0
                );
            }
            Ok(())
        }
        Cmd::Logs { task_id, tail } => {
            let id = TaskId(Uuid::from_str(task_id.trim()).context("invalid task UUID")?);
            let logs = client.task_logs(id).await?;
            let lines: Vec<&str> = logs.lines().collect();
            let start = lines.len().saturating_sub(tail.max(1));
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "task_id": id,
                        "lines": &lines[start..],
                    }))?
                );
            } else {
                println!("{}", lines[start..].join("\n"));
            }
            Ok(())
        }
        Cmd::Wait {
            job_id,
            timeout_secs,
            out_dir,
        } => {
            let id = parse_job_id(&job_id)?;
            let detail = client
                .wait_job(
                    id,
                    Duration::from_millis(500),
                    Some(Duration::from_secs(timeout_secs)),
                )
                .await?;
            let downloaded = match out_dir.as_deref() {
                Some(dir) => client.download_outputs(&detail, dir).await?,
                None => Vec::new(),
            };
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "detail": detail,
                        "downloaded": downloaded,
                    }))?
                );
            } else {
                println!(
                    "Job {} finished with status={:?} (downloaded {} files)",
                    detail.job.id.0,
                    detail.job.status,
                    downloaded.len()
                );
            }
            Ok(())
        }
        Cmd::Download { job_id, out_dir } => {
            let id = parse_job_id(&job_id)?;
            let detail = client.get_job(id).await?;
            let files = client.download_outputs(&detail, &out_dir).await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&files)?);
            } else {
                for f in files {
                    println!(
                        "{} -> {} ({} bytes)",
                        f.rel_path,
                        f.local_path.display(),
                        f.size_bytes
                    );
                }
            }
            Ok(())
        }
        Cmd::Cancel { job_id } => {
            let id = parse_job_id(&job_id)?;
            client.cancel_job(id).await?;
            println!("Cancelled job {}", id.0);
            Ok(())
        }
        Cmd::Pause { host_id } => {
            let id = HostId(Uuid::from_str(host_id.trim()).context("invalid host UUID")?);
            client.set_host_paused(id, true).await?;
            println!("Paused host {}", id.0);
            Ok(())
        }
        Cmd::Resume { host_id } => {
            let id = HostId(Uuid::from_str(host_id.trim()).context("invalid host UUID")?);
            client.set_host_paused(id, false).await?;
            println!("Resumed host {}", id.0);
            Ok(())
        }
        Cmd::RunScript {
            script,
            name,
            inputs,
            env,
            tasks,
            tasks_per_gpu,
            min_vram_gb,
            min_cuda,
            whole_host,
            target_hosts,
            wait,
            timeout_secs,
            out_dir,
        } => {
            let spec = JobSpec::Command {
                script,
                env: parse_envs(&env)?,
                tasks,
                min_vram_bytes: vram_gb_to_bytes(min_vram_gb)?,
                min_cuda,
                whole_host,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    name.unwrap_or_else(|| "CLI Script Job".to_string()),
                    spec,
                    &inputs,
                    parse_hosts(&target_hosts)?,
                    tasks_per_gpu,
                    WaitOptions {
                        wait_completion: wait || out_dir.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(timeout_secs),
                        download_to: out_dir,
                    },
                )
                .await?;
            print_outcome(&outcome, as_json)
        }
        Cmd::RunContainer {
            image,
            name,
            inputs,
            env,
            tasks,
            tasks_per_gpu,
            cpu,
            min_vram_gb,
            min_cuda,
            whole_host,
            target_hosts,
            wait,
            timeout_secs,
            out_dir,
            command,
        } => {
            let spec = JobSpec::Container {
                image,
                command,
                env: parse_envs(&env)?,
                tasks,
                use_gpu: !cpu,
                min_vram_bytes: vram_gb_to_bytes(min_vram_gb)?,
                min_cuda,
                whole_host,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    name.unwrap_or_else(|| "CLI Container Job".to_string()),
                    spec,
                    &inputs,
                    parse_hosts(&target_hosts)?,
                    tasks_per_gpu,
                    WaitOptions {
                        wait_completion: wait || out_dir.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(timeout_secs),
                        download_to: out_dir,
                    },
                )
                .await?;
            print_outcome(&outcome, as_json)
        }
        Cmd::Session {
            runtime,
            name,
            image,
            port,
            inputs,
            env,
            no_persist,
            cpu,
            min_vram_gb,
            min_cuda,
            whole_host,
            target_hosts,
            no_wait,
            timeout_secs,
            replicas,
            command,
        } => {
            let rt: SessionRuntime = runtime.into();
            let (image, port) = session_defaults(rt, image.as_deref(), port)?;
            let spec = JobSpec::Session {
                runtime: rt,
                image,
                command,
                env: parse_envs(&env)?,
                port,
                persist_workspace: !no_persist,
                use_gpu: !cpu,
                min_vram_bytes: vram_gb_to_bytes(min_vram_gb)?,
                min_cuda,
                whole_host,
                replicas,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    name.unwrap_or_else(|| format!("{rt:?} session")),
                    spec,
                    &inputs,
                    parse_hosts(&target_hosts)?,
                    1,
                    WaitOptions {
                        wait_completion: false,
                        wait_session_ready: !no_wait,
                        timeout_secs: Some(timeout_secs),
                        download_to: None,
                    },
                )
                .await?;
            print_outcome(&outcome, as_json)
        }
        Cmd::Distributed {
            image,
            nodes,
            master_port,
            name,
            inputs,
            env,
            cpu,
            min_vram_gb,
            min_cuda,
            no_whole_host,
            target_hosts,
            wait,
            timeout_secs,
            out_dir,
            command,
        } => {
            let spec = JobSpec::Distributed {
                image,
                command,
                env: parse_envs(&env)?,
                nodes,
                master_port,
                use_gpu: !cpu,
                min_vram_bytes: vram_gb_to_bytes(min_vram_gb)?,
                min_cuda,
                whole_host: !no_whole_host,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    name.unwrap_or_else(|| format!("Distributed ({nodes} nodes)")),
                    spec,
                    &inputs,
                    parse_hosts(&target_hosts)?,
                    1,
                    WaitOptions {
                        wait_completion: wait || out_dir.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(timeout_secs),
                        download_to: out_dir,
                    },
                )
                .await?;
            print_outcome(&outcome, as_json)
        }
        Cmd::RenderBlender {
            blend_file,
            frames,
            name,
            scene,
            chunk_size,
            format,
            device,
            render_engine,
            samples,
            resolution,
            python_script,
            mut inputs,
            encode_video,
            fps,
            crf,
            target_hosts,
            wait,
            timeout_secs,
            out_dir,
        } => {
            let blend_rel = blend_file
                .file_name()
                .and_then(|s| s.to_str())
                .map(ToOwned::to_owned)
                .context("blend_file has no valid UTF-8 file name")?;
            let mut all_inputs = vec![blend_file];
            all_inputs.append(&mut inputs);
            let python_rel = if let Some(py) = python_script {
                let rel = py
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(ToOwned::to_owned)
                    .context("python_script has no valid UTF-8 file name")?;
                all_inputs.push(py);
                Some(rel)
            } else {
                None
            };
            let spec = JobSpec::Blender {
                blend_file: blend_rel.clone(),
                scene,
                frames,
                chunk_size,
                format,
                device: device.into(),
                render_engine,
                samples,
                resolution,
                python_script: python_rel,
                encode_video,
                video_fps: fps,
                video_crf: crf,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    name.unwrap_or(blend_rel),
                    spec,
                    &all_inputs,
                    parse_hosts(&target_hosts)?,
                    1,
                    WaitOptions {
                        wait_completion: wait || out_dir.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(timeout_secs),
                        download_to: out_dir,
                    },
                )
                .await?;
            print_outcome(&outcome, as_json)
        }
        Cmd::RenderUnreal {
            project_file,
            map,
            sequence,
            config,
            frames,
            name,
            chunk_size,
            engine_version,
            encode_video,
            fps,
            crf,
            inputs,
            target_hosts,
        } => {
            let spec = JobSpec::Unreal {
                project_file: project_file.clone(),
                map,
                sequence,
                config,
                engine_version,
                frames,
                chunk_size,
                encode_video,
                video_fps: fps,
                video_crf: crf,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    name.unwrap_or(project_file),
                    spec,
                    &inputs,
                    parse_hosts(&target_hosts)?,
                    1,
                    WaitOptions::default(),
                )
                .await?;
            print_outcome(&outcome, as_json)
        }
        Cmd::RunUnity {
            execute_method,
            task_count,
            tasks_per_gpu,
            project_dir,
            name,
            build_target,
            engine_version,
            extra_args,
            no_graphics,
            inputs,
            target_hosts,
        } => {
            if project_dir.trim().is_empty() {
                bail!("project_dir cannot be empty");
            }
            let spec = JobSpec::Unity {
                task_count,
                project_dir,
                execute_method: execute_method.clone(),
                build_target,
                engine_version,
                extra_args,
                no_graphics,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    name.unwrap_or(execute_method),
                    spec,
                    &inputs,
                    parse_hosts(&target_hosts)?,
                    tasks_per_gpu,
                    WaitOptions::default(),
                )
                .await?;
            print_outcome(&outcome, as_json)
        }
    }
}

fn print_outcome(outcome: &SubmitOutcome, as_json: bool) -> anyhow::Result<()> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(outcome)?);
        return Ok(());
    }
    println!(
        "Job {} ({:?}) status={:?}",
        outcome.job.id.0, outcome.job.name, outcome.job.status
    );
    println!("Dashboard: {}", outcome.dashboard_url);
    if let Some(session_url) = &outcome.session_url {
        println!("Session URL: {session_url}");
    }
    for f in &outcome.downloaded {
        println!(
            "Downloaded: {} -> {} ({} bytes)",
            f.rel_path,
            f.local_path.display(),
            f.size_bytes
        );
    }
    Ok(())
}
