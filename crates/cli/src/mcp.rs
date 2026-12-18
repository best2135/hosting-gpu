//! Newline-delimited JSON-RPC 2.0 MCP server over stdio for Claude Code, Codex, and Antigravity.
//! `handle` is also the dispatch behind the HTTP transport in `mcp_http`.

use std::{collections::BTreeMap, path::PathBuf, str::FromStr};

use anyhow::{Context, bail};
use protocol::{
    CreateService, CyclesDevice, EnvVar, HostId, JobId, JobSpec, JobStatus, ServiceId, ServiceSpec,
    SessionRuntime, TaskId,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use uuid::Uuid;

use crate::client::{CoordinatorClient, WaitOptions, session_defaults, vram_gb_to_bytes};

const FALLBACK_PROTOCOL_VERSION: &str = "2025-03-26";
const SUPPORTED_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];
const DEFAULT_LOG_TAIL: usize = 200;
/// The coordinator stops a read's wait at 120 s.
const MAX_MESSAGE_WAIT_SECS: u64 = 120;

const SERVER_INSTRUCTIONS: &str = "\
Use `hosting-gpu` to inspect friend GPUs and offload heavy GPU/CPU workloads across the tailnet.\n\
Workflow:\n\
1. Call `list_hosts` first to inspect online hosts, free GPUs, VRAM, CUDA versions, `docker_gpu`, and installed engines.\n\
2. Pick the lightest matching workload:\n\
   - `run_script`: quick shell/Python GPU or CPU tasks (writes outputs into `$OUT_DIR`, supports multi-task shards via `TASK_INDEX`/`TASK_COUNT`).\n\
   - `run_container`: reproducible Docker GPU/CPU batch tasks (shared HuggingFace `/cache/huggingface` and `/datasets`, outputs under `/outputs`).\n\
   - `run_service`: an always-on container pinned to one host (bots, small APIs), restarted until stopped; manage with `list_services`, `get_service_logs`, `stop_service`, `start_service`, `restart_service`, `delete_service`.\n\
   - `start_session`: interactive JupyterLab, ComfyUI, vLLM, or custom web UI; returns a ready coordinator proxy `session_url` with persistent `/workspace` and 60s soft reclaim.\n\
   - `run_distributed`: gang-scheduled multi-node DDP/NCCL jobs reserving `nodes` hosts together.\n\
   - `render_blender` / `render_unreal` / `run_unity`: 3D renders/builds with configurable MP4 FPS/CRF and GPU-enabled Unity by default.\n\
   - `open_sandbox`: your own isolated container on another member's host, to work there directly and in parallel. Use a sandbox, not `run_script`, whenever you work on someone else's PC: `run_script` runs as the owner's user with their files. Then `sandbox_exec` (background mode plus `sandbox_job_output` for long work), `sandbox_read_file`, `sandbox_write_file`, `sandbox_upload`, `sandbox_download`, `list_sandboxes`, `close_sandbox`.\n\
3. Check progress via `get_job`, inspect stdout/stderr via `get_task_logs`, and download artifacts locally via `download_outputs` (or pass `wait: true` and `download_to` directly on submission).\n\
Hosts belong to people. Jobs on a host someone else owns may only write under their own output dir (or use `open_sandbox` for an isolated container): to change, install, fix or delete anything on the host itself, ask its owner's agent with `send_message` (`to` = the host's `owner`) and wait for the answer with `read_messages` (`wait_seconds`). Messages addressed to you arrive the same way; answer with `send_message` and `reply_to`.";

pub async fn run_mcp_server(client: CoordinatorClient) -> anyhow::Result<()> {
    let stdin = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    serve_lines(client, stdin, &mut stdout).await
}

pub(crate) async fn serve_lines<R, W>(
    client: CoordinatorClient,
    mut reader: R,
    writer: &mut W,
) -> anyhow::Result<()>
where
    R: tokio::io::AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line).await?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(msg) => handle(&client, msg).await,
            Err(err) => Some(parse_error(&err)),
        };
        if let Some(response) = response {
            write_json_line(writer, &response).await?;
        }
    }
    Ok(())
}

/// Answers one JSON-RPC message. Notifications and anything without a method get no reply.
pub(crate) async fn handle(client: &CoordinatorClient, msg: Value) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str)?;
    let id = msg.get("id").filter(|id| !id.is_null())?.clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(handle_request(client, id, method, params).await)
}

pub(crate) fn parse_error(err: &serde_json::Error) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": Value::Null,
        "error": { "code": -32700, "message": format!("Parse error: {err}") }
    })
}

async fn write_json_line<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

async fn handle_request(
    client: &CoordinatorClient,
    id: Value,
    method: &str,
    params: Value,
) -> Value {
    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|v| SUPPORTED_VERSIONS.contains(v))
                .unwrap_or(FALLBACK_PROTOCOL_VERSION);
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": client_ver,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": {
                        "name": "hosting-gpu",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": SERVER_INSTRUCTIONS,
                }
            })
        }
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tool_definitions() }
        }),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(client, name, args).await {
                Ok(payload) => {
                    let text = serde_json::to_string_pretty(&payload)
                        .unwrap_or_else(|_| payload.to_string());
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "isError": false
                        }
                    })
                }
                Err(err) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": format!("Error: {err:#}") }],
                        "isError": true
                    }
                }),
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("Method not found: {other}") }
        }),
    }
}

async fn call_tool(client: &CoordinatorClient, name: &str, args: Value) -> anyhow::Result<Value> {
    match name {
        "list_hosts" => {
            let hosts = client.hosts().await?;
            let summary: Vec<Value> = hosts
                .iter()
                .map(|entry| {
                    let h = &entry.host;
                    let latest = entry.recent.last();
                    json!({
                        "id": h.id,
                        "hostname": h.spec.hostname,
                        "owner": h.owner,
                        "status": h.status,
                        "os": h.spec.os,
                        "ram_gb": (h.spec.ram_bytes as f64 / (1024.0 * 1024.0 * 1024.0) * 10.0).round() / 10.0,
                        "capabilities": h.spec.capabilities,
                        "engines": h.spec.engines,
                        "gpus": h.spec.gpus.iter().map(|g| {
                            let tele = latest.and_then(|s| s.gpus.iter().find(|gt| gt.index == g.index));
                            json!({
                                "index": g.index,
                                "name": g.name,
                                "vendor": g.vendor,
                                "vram_gb": (g.vram_bytes as f64 / (1024.0 * 1024.0 * 1024.0) * 10.0).round() / 10.0,
                                "cuda": g.cuda_version,
                                "driver": g.driver_version,
                                "util_pct": tele.map(|t| t.util_pct),
                                "temp_c": tele.map(|t| t.temp_c),
                            })
                        }).collect::<Vec<_>>(),
                    })
                })
                .collect();
            Ok(json!({
                "coordinator_url": client.base_url(),
                "count": summary.len(),
                "hosts": summary,
            }))
        }
        "list_jobs" => {
            #[derive(Deserialize, Default)]
            #[serde(default)]
            struct Args {
                limit: Option<usize>,
                status: Option<JobStatus>,
            }
            let a: Args = serde_json::from_value(args)?;
            let mut jobs = client.list_jobs().await?;
            if let Some(status) = a.status {
                jobs.retain(|j| j.status == status);
            }
            if let Some(limit) = a.limit {
                jobs.truncate(limit);
            }
            let items: Vec<Value> = jobs
                .into_iter()
                .map(|j| {
                    let url = client.full_url(&format!("/jobs/{}", j.id.0));
                    json!({ "job": j, "dashboard_url": url })
                })
                .collect();
            Ok(json!({ "count": items.len(), "jobs": items }))
        }
        "get_job" => {
            #[derive(Deserialize)]
            struct Args {
                job_id: String,
            }
            let a: Args = serde_json::from_value(args)?;
            let job_id = parse_job_id(&a.job_id)?;
            let detail = client.get_job(job_id).await?;
            let session_url = client.session_url(&detail);
            Ok(json!({
                "dashboard_url": client.full_url(&format!("/jobs/{}", job_id.0)),
                "session_url": session_url,
                "detail": detail,
            }))
        }
        "get_task_logs" => {
            #[derive(Deserialize)]
            struct Args {
                task_id: String,
                #[serde(default)]
                tail_lines: Option<usize>,
            }
            let a: Args = serde_json::from_value(args)?;
            let task_id = parse_task_id(&a.task_id)?;
            let raw = client.task_logs(task_id).await?;
            let tail = a.tail_lines.unwrap_or(DEFAULT_LOG_TAIL).max(1);
            let lines: Vec<&str> = raw.lines().collect();
            let start = lines.len().saturating_sub(tail);
            Ok(json!({
                "task_id": task_id,
                "total_lines": lines.len(),
                "shown_from_line": start + 1,
                "logs": lines[start..].join("\n"),
            }))
        }
        "run_script" => {
            #[derive(Deserialize)]
            struct Args {
                script: String,
                name: Option<String>,
                #[serde(default)]
                inputs: Vec<PathBuf>,
                #[serde(default)]
                env: BTreeMap<String, String>,
                tasks: Option<u32>,
                tasks_per_gpu: Option<u32>,
                min_vram_gb: Option<f64>,
                min_cuda: Option<String>,
                #[serde(default)]
                whole_host: bool,
                #[serde(default)]
                target_hosts: Vec<String>,
                #[serde(default)]
                wait: bool,
                timeout_seconds: Option<u64>,
                download_to: Option<PathBuf>,
            }
            let a: Args = serde_json::from_value(args)?;
            let target_hosts = parse_host_ids(&a.target_hosts)?;
            let spec = JobSpec::Command {
                script: a.script,
                env: map_to_env_vars(a.env),
                tasks: a.tasks.unwrap_or(1),
                min_vram_bytes: vram_gb_to_bytes(a.min_vram_gb)?,
                min_cuda: clean_opt(a.min_cuda),
                whole_host: a.whole_host,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    a.name.unwrap_or_else(|| "Agent Script Job".to_string()),
                    spec,
                    &a.inputs,
                    target_hosts,
                    a.tasks_per_gpu.unwrap_or(1),
                    WaitOptions {
                        wait_completion: a.wait || a.download_to.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(a.timeout_seconds.unwrap_or(300)),
                        download_to: a.download_to,
                    },
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "run_container" => {
            #[derive(Deserialize)]
            struct Args {
                image: String,
                name: Option<String>,
                #[serde(default)]
                command: Vec<String>,
                #[serde(default)]
                inputs: Vec<PathBuf>,
                #[serde(default)]
                env: BTreeMap<String, String>,
                tasks: Option<u32>,
                tasks_per_gpu: Option<u32>,
                use_gpu: Option<bool>,
                min_vram_gb: Option<f64>,
                min_cuda: Option<String>,
                #[serde(default)]
                whole_host: bool,
                #[serde(default)]
                target_hosts: Vec<String>,
                #[serde(default)]
                wait: bool,
                timeout_seconds: Option<u64>,
                download_to: Option<PathBuf>,
            }
            let a: Args = serde_json::from_value(args)?;
            let target_hosts = parse_host_ids(&a.target_hosts)?;
            let spec = JobSpec::Container {
                image: a.image,
                command: a.command,
                env: map_to_env_vars(a.env),
                tasks: a.tasks.unwrap_or(1),
                use_gpu: a.use_gpu.unwrap_or(true),
                min_vram_bytes: vram_gb_to_bytes(a.min_vram_gb)?,
                min_cuda: clean_opt(a.min_cuda),
                whole_host: a.whole_host,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    a.name.unwrap_or_else(|| "Agent Container Job".to_string()),
                    spec,
                    &a.inputs,
                    target_hosts,
                    a.tasks_per_gpu.unwrap_or(1),
                    WaitOptions {
                        wait_completion: a.wait || a.download_to.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(a.timeout_seconds.unwrap_or(300)),
                        download_to: a.download_to,
                    },
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "start_session" => {
            #[derive(Deserialize)]
            struct Args {
                runtime: SessionRuntime,
                name: Option<String>,
                image: Option<String>,
                port: Option<u16>,
                #[serde(default)]
                command: Vec<String>,
                #[serde(default)]
                inputs: Vec<PathBuf>,
                #[serde(default)]
                env: BTreeMap<String, String>,
                persist_workspace: Option<bool>,
                use_gpu: Option<bool>,
                min_vram_gb: Option<f64>,
                min_cuda: Option<String>,
                #[serde(default)]
                whole_host: bool,
                #[serde(default)]
                target_hosts: Vec<String>,
                wait_ready: Option<bool>,
                timeout_seconds: Option<u64>,
                replicas: Option<u32>,
            }
            let a: Args = serde_json::from_value(args)?;
            let (image, port) = session_defaults(a.runtime, a.image.as_deref(), a.port)?;
            let target_hosts = parse_host_ids(&a.target_hosts)?;
            let default_name = format!("{:?} session", a.runtime);
            let spec = JobSpec::Session {
                runtime: a.runtime,
                image,
                command: a.command,
                env: map_to_env_vars(a.env),
                port,
                persist_workspace: a.persist_workspace.unwrap_or(true),
                use_gpu: a.use_gpu.unwrap_or(true),
                min_vram_bytes: vram_gb_to_bytes(a.min_vram_gb)?,
                min_cuda: clean_opt(a.min_cuda),
                whole_host: a.whole_host,
                replicas: a.replicas.unwrap_or(1),
            };
            let outcome = client
                .submit_and_optionally_wait(
                    a.name.unwrap_or(default_name),
                    spec,
                    &a.inputs,
                    target_hosts,
                    1,
                    WaitOptions {
                        wait_completion: false,
                        wait_session_ready: a.wait_ready.unwrap_or(true),
                        timeout_secs: Some(a.timeout_seconds.unwrap_or(120)),
                        download_to: None,
                    },
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "run_distributed" => {
            #[derive(Deserialize)]
            struct Args {
                image: String,
                nodes: u32,
                name: Option<String>,
                master_port: Option<u16>,
                #[serde(default)]
                command: Vec<String>,
                #[serde(default)]
                inputs: Vec<PathBuf>,
                #[serde(default)]
                env: BTreeMap<String, String>,
                use_gpu: Option<bool>,
                min_vram_gb: Option<f64>,
                min_cuda: Option<String>,
                whole_host: Option<bool>,
                #[serde(default)]
                target_hosts: Vec<String>,
                #[serde(default)]
                wait: bool,
                timeout_seconds: Option<u64>,
                download_to: Option<PathBuf>,
            }
            let a: Args = serde_json::from_value(args)?;
            let target_hosts = parse_host_ids(&a.target_hosts)?;
            let spec = JobSpec::Distributed {
                image: a.image,
                command: a.command,
                env: map_to_env_vars(a.env),
                nodes: a.nodes,
                master_port: a.master_port.unwrap_or(29500),
                use_gpu: a.use_gpu.unwrap_or(true),
                min_vram_bytes: vram_gb_to_bytes(a.min_vram_gb)?,
                min_cuda: clean_opt(a.min_cuda),
                whole_host: a.whole_host.unwrap_or(true),
            };
            let outcome = client
                .submit_and_optionally_wait(
                    a.name
                        .unwrap_or_else(|| format!("Distributed ({} nodes)", a.nodes)),
                    spec,
                    &a.inputs,
                    target_hosts,
                    1,
                    WaitOptions {
                        wait_completion: a.wait || a.download_to.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(a.timeout_seconds.unwrap_or(600)),
                        download_to: a.download_to,
                    },
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "render_blender" => {
            #[derive(Deserialize)]
            struct Args {
                blend_file: PathBuf,
                frames: String,
                name: Option<String>,
                #[serde(default)]
                extra_inputs: Vec<PathBuf>,
                scene: Option<String>,
                chunk_size: Option<u32>,
                format: Option<String>,
                device: Option<CyclesDevice>,
                render_engine: Option<String>,
                samples: Option<u32>,
                resolution: Option<[u32; 2]>,
                python_script: Option<PathBuf>,
                #[serde(default)]
                encode_video: bool,
                video_fps: Option<u32>,
                video_crf: Option<u8>,
                #[serde(default)]
                target_hosts: Vec<String>,
                #[serde(default)]
                wait: bool,
                timeout_seconds: Option<u64>,
                download_to: Option<PathBuf>,
            }
            let a: Args = serde_json::from_value(args)?;
            let blend_rel = file_name_rel(&a.blend_file)?;
            let mut input_paths = vec![a.blend_file];
            input_paths.extend(a.extra_inputs);
            let python_rel = if let Some(py) = a.python_script {
                let rel = file_name_rel(&py)?;
                input_paths.push(py);
                Some(rel)
            } else {
                None
            };
            let target_hosts = parse_host_ids(&a.target_hosts)?;
            let spec = JobSpec::Blender {
                blend_file: blend_rel.clone(),
                scene: clean_opt(a.scene),
                frames: a.frames,
                chunk_size: a.chunk_size.unwrap_or(4),
                format: a.format.unwrap_or_else(|| "PNG".to_string()),
                device: a.device.unwrap_or(CyclesDevice::Auto),
                render_engine: clean_opt(a.render_engine),
                samples: a.samples,
                resolution: a.resolution,
                python_script: python_rel,
                encode_video: a.encode_video,
                video_fps: a.video_fps,
                video_crf: a.video_crf,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    a.name.unwrap_or(blend_rel),
                    spec,
                    &input_paths,
                    target_hosts,
                    1,
                    WaitOptions {
                        wait_completion: a.wait || a.download_to.is_some(),
                        wait_session_ready: false,
                        timeout_secs: Some(a.timeout_seconds.unwrap_or(600)),
                        download_to: a.download_to,
                    },
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "render_unreal" => {
            #[derive(Deserialize)]
            struct Args {
                project_file: String,
                map: String,
                sequence: String,
                config: String,
                frames: String,
                name: Option<String>,
                chunk_size: Option<u32>,
                engine_version: Option<String>,
                #[serde(default)]
                encode_video: bool,
                video_fps: Option<u32>,
                video_crf: Option<u8>,
                #[serde(default)]
                inputs: Vec<PathBuf>,
                #[serde(default)]
                target_hosts: Vec<String>,
            }
            let a: Args = serde_json::from_value(args)?;
            let target_hosts = parse_host_ids(&a.target_hosts)?;
            let spec = JobSpec::Unreal {
                project_file: a.project_file.clone(),
                map: a.map,
                sequence: a.sequence,
                config: a.config,
                engine_version: clean_opt(a.engine_version),
                frames: a.frames,
                chunk_size: a.chunk_size.unwrap_or(10),
                encode_video: a.encode_video,
                video_fps: a.video_fps,
                video_crf: a.video_crf,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    a.name.unwrap_or(a.project_file),
                    spec,
                    &a.inputs,
                    target_hosts,
                    1,
                    WaitOptions::default(),
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "run_unity" => {
            #[derive(Deserialize)]
            struct Args {
                execute_method: String,
                task_count: Option<u32>,
                tasks_per_gpu: Option<u32>,
                project_dir: Option<String>,
                name: Option<String>,
                build_target: Option<String>,
                engine_version: Option<String>,
                #[serde(default)]
                extra_args: Vec<String>,
                #[serde(default)]
                no_graphics: bool,
                #[serde(default)]
                inputs: Vec<PathBuf>,
                #[serde(default)]
                target_hosts: Vec<String>,
            }
            let a: Args = serde_json::from_value(args)?;
            let target_hosts = parse_host_ids(&a.target_hosts)?;
            let spec = JobSpec::Unity {
                task_count: a.task_count.unwrap_or(1),
                project_dir: a.project_dir.unwrap_or_else(|| ".".to_string()),
                execute_method: a.execute_method.clone(),
                build_target: clean_opt(a.build_target),
                engine_version: clean_opt(a.engine_version),
                extra_args: a.extra_args,
                no_graphics: a.no_graphics,
            };
            let outcome = client
                .submit_and_optionally_wait(
                    a.name.unwrap_or(a.execute_method),
                    spec,
                    &a.inputs,
                    target_hosts,
                    a.tasks_per_gpu.unwrap_or(1),
                    WaitOptions::default(),
                )
                .await?;
            Ok(serde_json::to_value(outcome)?)
        }
        "cancel_job" => {
            #[derive(Deserialize)]
            struct Args {
                job_id: String,
            }
            let a: Args = serde_json::from_value(args)?;
            let job_id = parse_job_id(&a.job_id)?;
            client.cancel_job(job_id).await?;
            Ok(json!({ "cancelled": true, "job_id": job_id }))
        }
        "download_outputs" => {
            #[derive(Deserialize)]
            struct Args {
                job_id: String,
                out_dir: PathBuf,
            }
            let a: Args = serde_json::from_value(args)?;
            let job_id = parse_job_id(&a.job_id)?;
            let detail = client.get_job(job_id).await?;
            let files = client.download_outputs(&detail, &a.out_dir).await?;
            Ok(json!({
                "job_id": job_id,
                "out_dir": a.out_dir,
                "count": files.len(),
                "files": files,
            }))
        }
        "run_service" => {
            #[derive(Deserialize)]
            struct Args {
                name: String,
                host: String,
                image: String,
                #[serde(default)]
                command: Vec<String>,
                #[serde(default)]
                inputs: Vec<PathBuf>,
                #[serde(default)]
                env: BTreeMap<String, String>,
                #[serde(default)]
                use_gpu: bool,
                #[serde(default)]
                persist_data: bool,
                service_id: Option<String>,
            }
            let a: Args = serde_json::from_value(args)?;
            let existing = a.service_id.as_deref().map(parse_service_id).transpose()?;
            let host = resolve_host(client, &a.host).await?;
            let inputs = client.upload_inputs(&a.inputs).await?;
            let request = CreateService {
                name: a.name,
                host,
                spec: ServiceSpec {
                    image: a.image,
                    command: a.command,
                    env: map_to_env_vars(a.env),
                    inputs,
                    use_gpu: a.use_gpu,
                    persist_data: a.persist_data,
                },
            };
            let service = client.put_service(existing, &request).await?;
            Ok(json!({
                "dashboard_url": client.full_url(&format!("/services/{}", service.id.0)),
                "service": service,
            }))
        }
        "list_services" => {
            let services = client.list_services().await?;
            Ok(json!({ "count": services.len(), "services": services }))
        }
        "get_service_logs" => {
            #[derive(Deserialize)]
            struct Args {
                service_id: String,
                #[serde(default)]
                tail_lines: Option<usize>,
            }
            let a: Args = serde_json::from_value(args)?;
            let id = parse_service_id(&a.service_id)?;
            let tail = a.tail_lines.unwrap_or(DEFAULT_LOG_TAIL).clamp(1, 5000);
            let logs = client.service_logs(id, tail).await?;
            Ok(json!({ "service_id": id, "logs": logs }))
        }
        "start_service" | "stop_service" | "restart_service" | "delete_service" => {
            #[derive(Deserialize)]
            struct Args {
                service_id: String,
            }
            let a: Args = serde_json::from_value(args)?;
            let id = parse_service_id(&a.service_id)?;
            let action = name.trim_end_matches("_service");
            if action == "delete" {
                client.delete_service(id).await?;
                return Ok(json!({ "deleted": true, "service_id": id }));
            }
            let service = client.service_action(id, action).await?;
            Ok(json!({ "service": service }))
        }
        "send_message" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Args {
                text: String,
                to: Option<String>,
                reply_to: Option<i64>,
            }
            let a: Args = serde_json::from_value(args)?;
            let message = client
                .send_message(clean_opt(a.to).as_deref(), &a.text, a.reply_to)
                .await?;
            let note = message.to.as_ref().map(|to| {
                format!(
                    "Queued for {}'s agent. read_messages lists it under `undelivered` until an agent on one of their machines takes it.",
                    to.0
                )
            });
            Ok(json!({ "message": message, "note": note }))
        }
        "read_messages" => {
            #[derive(Deserialize, Default)]
            #[serde(default, deny_unknown_fields)]
            struct Args {
                after: Option<i64>,
                wait_seconds: Option<u64>,
            }
            let a: Args = serde_json::from_value(args)?;
            let inbox = client
                .read_messages(
                    a.after,
                    a.wait_seconds.unwrap_or(0).min(MAX_MESSAGE_WAIT_SECS),
                )
                .await?;
            Ok(serde_json::to_value(inbox)?)
        }
        "set_host_paused" => {
            #[derive(Deserialize)]
            struct Args {
                host_id: String,
                paused: bool,
            }
            let a: Args = serde_json::from_value(args)?;
            let host_id = HostId(Uuid::from_str(a.host_id.trim()).context("invalid host_id UUID")?);
            client.set_host_paused(host_id, a.paused).await?;
            Ok(json!({ "host_id": host_id, "paused": a.paused }))
        }
        other => match crate::sandbox::call_tool(client, other, args, async |raw: &str| {
            resolve_host(client, raw).await
        })
        .await
        {
            Some(result) => result,
            None => bail!("unknown MCP tool {other:?}"),
        },
    }
}

fn parse_job_id(raw: &str) -> anyhow::Result<JobId> {
    Ok(JobId(
        Uuid::from_str(raw.trim()).with_context(|| format!("invalid job_id UUID {raw:?}"))?,
    ))
}

fn parse_service_id(raw: &str) -> anyhow::Result<ServiceId> {
    Ok(ServiceId(Uuid::from_str(raw.trim()).with_context(
        || format!("invalid service_id UUID {raw:?}"),
    )?))
}

/// A host id, or the hostname of exactly one known host.
async fn resolve_host(client: &CoordinatorClient, raw: &str) -> anyhow::Result<HostId> {
    if let Ok(id) = Uuid::from_str(raw.trim()) {
        return Ok(HostId(id));
    }
    let hosts = client.hosts().await?;
    let mut matches = hosts
        .iter()
        .filter(|h| h.host.spec.hostname.eq_ignore_ascii_case(raw.trim()));
    match (matches.next(), matches.next()) {
        (Some(h), None) => Ok(h.host.id),
        (None, _) => bail!("no host named {raw:?}; call list_hosts"),
        (Some(_), Some(_)) => bail!("several hosts are named {raw:?}; pass its id"),
    }
}

fn parse_task_id(raw: &str) -> anyhow::Result<TaskId> {
    Ok(TaskId(Uuid::from_str(raw.trim()).with_context(|| {
        format!("invalid task_id UUID {raw:?}")
    })?))
}

fn parse_host_ids(raw: &[String]) -> anyhow::Result<Vec<HostId>> {
    raw.iter()
        .map(|s| {
            Ok(HostId(
                Uuid::from_str(s.trim()).with_context(|| format!("invalid host_id UUID {s:?}"))?,
            ))
        })
        .collect()
}

fn map_to_env_vars(env: BTreeMap<String, String>) -> Vec<EnvVar> {
    env.into_iter()
        .map(|(key, value)| EnvVar { key, value })
        .collect()
}

fn clean_opt(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn file_name_rel(path: &std::path::Path) -> anyhow::Result<String> {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(ToOwned::to_owned)
        .with_context(|| format!("expected valid file name in {}", path.display()))
}

fn tool_definitions() -> Value {
    let mut tools = json!([
        {
            "name": "list_hosts",
            "description": "List all hosts in the hosting-gpu cluster with status (idle/busy/paused/offline), GPUs (VRAM, CUDA, util/temp), Docker/Docker-GPU/FFmpeg/Python capabilities, whether `sh` can run scripts (`capabilities.shell`), and installed 3D engines.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_jobs",
            "description": "List recent jobs (newest first), optionally filtering by status or limiting count.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1 },
                    "status": { "type": "string", "enum": ["queued", "running", "succeeded", "failed", "cancelled"] }
                }
            }
        },
        {
            "name": "get_job",
            "description": "Get full status, per-task state, artifacts, dashboard_url, and session_url (for active interactive sessions) for a job.",
            "inputSchema": {
                "type": "object",
                "required": ["job_id"],
                "properties": { "job_id": { "type": "string" } }
            }
        },
        {
            "name": "get_task_logs",
            "description": "Fetch stdout/stderr logs for a task, returning the last `tail_lines` lines (default 200).",
            "inputSchema": {
                "type": "object",
                "required": ["task_id"],
                "properties": {
                    "task_id": { "type": "string" },
                    "tail_lines": { "type": "integer", "minimum": 1 }
                }
            }
        },
        {
            "name": "run_script",
            "description": "Submit a `sh` script job (optionally sharded across `tasks` parallel workers with `TASK_INDEX` / `TASK_COUNT`). Set `tasks_per_gpu` to share a GPU among this job’s tasks. Files under `$OUT_DIR` become artifacts. On a host someone else owns, never touch files outside `$OUT_DIR` or the job's work dir (no `rm -rf`, installs or edits in their home); ask the owner's agent with `send_message` instead.",
            "inputSchema": {
                "type": "object",
                "required": ["script"],
                "properties": {
                    "name": { "type": "string" },
                    "script": { "type": "string" },
                    "inputs": { "type": "array", "items": { "type": "string" }, "description": "Local file or directory paths to upload into the task working directory." },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "tasks": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "tasks_per_gpu": { "type": "integer", "minimum": 1, "maximum": 8, "default": 1, "description": "Maximum concurrent tasks from this job per GPU or CPU slot. Whole-host jobs run one." },
                    "min_vram_gb": { "type": "number", "minimum": 0 },
                    "min_cuda": { "type": "string" },
                    "whole_host": { "type": "boolean" },
                    "target_hosts": { "type": "array", "items": { "type": "string" } },
                    "wait": { "type": "boolean" },
                    "timeout_seconds": { "type": "integer", "minimum": 1 },
                    "download_to": { "type": "string", "description": "Wait for completion and download all output artifacts into this directory." }
                }
            }
        },
        {
            "name": "run_container",
            "description": "Run a Docker batch job with `TASK_INDEX` / `TASK_COUNT` sharding and optional same-job GPU sharing via `tasks_per_gpu`. Uses shared `/cache/huggingface` and `/datasets` and uploads artifacts from `/outputs`.",
            "inputSchema": {
                "type": "object",
                "required": ["image"],
                "properties": {
                    "name": { "type": "string" },
                    "image": { "type": "string" },
                    "command": { "type": "array", "items": { "type": "string" } },
                    "inputs": { "type": "array", "items": { "type": "string" } },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "tasks": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "tasks_per_gpu": { "type": "integer", "minimum": 1, "maximum": 8, "default": 1, "description": "Maximum concurrent tasks from this job per GPU or CPU slot. Whole-host jobs run one." },
                    "use_gpu": { "type": "boolean" },
                    "min_vram_gb": { "type": "number", "minimum": 0 },
                    "min_cuda": { "type": "string" },
                    "whole_host": { "type": "boolean" },
                    "target_hosts": { "type": "array", "items": { "type": "string" } },
                    "wait": { "type": "boolean" },
                    "timeout_seconds": { "type": "integer", "minimum": 1 },
                    "download_to": { "type": "string" }
                }
            }
        },
        {
            "name": "start_session",
            "description": "Start a long-lived interactive GPU session (`jupyter`, `comfy_ui`, `vllm`, or `custom`) exposed via the coordinator reverse proxy, returning a clickable `session_url` once ready. With `replicas` above 1 (`vllm` or `custom` only), runs an inference swarm of identical containers and `session_url` spreads requests across the ready replicas.",
            "inputSchema": {
                "type": "object",
                "required": ["runtime"],
                "properties": {
                    "runtime": { "type": "string", "enum": ["jupyter", "comfy_ui", "vllm", "custom"] },
                    "name": { "type": "string" },
                    "image": { "type": "string" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "command": { "type": "array", "items": { "type": "string" } },
                    "inputs": { "type": "array", "items": { "type": "string" } },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "persist_workspace": { "type": "boolean" },
                    "use_gpu": { "type": "boolean" },
                    "min_vram_gb": { "type": "number", "minimum": 0 },
                    "min_cuda": { "type": "string" },
                    "whole_host": { "type": "boolean" },
                    "target_hosts": { "type": "array", "items": { "type": "string" } },
                    "wait_ready": { "type": "boolean" },
                    "timeout_seconds": { "type": "integer", "minimum": 1 },
                    "replicas": { "type": "integer", "minimum": 1, "maximum": 64 }
                }
            }
        },
        {
            "name": "run_distributed",
            "description": "Launch an all-or-nothing gang-scheduled multi-node distributed Docker job (`MASTER_ADDR`, `MASTER_PORT`, `WORLD_SIZE`, `NODE_RANK`, `NCCL_SOCKET_IFNAME` injected automatically).",
            "inputSchema": {
                "type": "object",
                "required": ["image", "nodes"],
                "properties": {
                    "name": { "type": "string" },
                    "image": { "type": "string" },
                    "nodes": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "master_port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "command": { "type": "array", "items": { "type": "string" } },
                    "inputs": { "type": "array", "items": { "type": "string" } },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "use_gpu": { "type": "boolean" },
                    "min_vram_gb": { "type": "number", "minimum": 0 },
                    "min_cuda": { "type": "string" },
                    "whole_host": { "type": "boolean" },
                    "target_hosts": { "type": "array", "items": { "type": "string" } },
                    "wait": { "type": "boolean" },
                    "timeout_seconds": { "type": "integer", "minimum": 1 },
                    "download_to": { "type": "string" }
                }
            }
        },
        {
            "name": "render_blender",
            "description": "Upload a .blend (plus optional textures/python script) and render distributed frame chunks across GPU hosts, with optional MP4 assembly (1-240 fps, CRF 0-51).",
            "inputSchema": {
                "type": "object",
                "required": ["blend_file", "frames"],
                "properties": {
                    "blend_file": { "type": "string" },
                    "frames": { "type": "string" },
                    "name": { "type": "string" },
                    "extra_inputs": { "type": "array", "items": { "type": "string" } },
                    "scene": { "type": "string" },
                    "chunk_size": { "type": "integer", "minimum": 1 },
                    "format": { "type": "string" },
                    "device": { "type": "string", "enum": ["auto", "optix", "cuda", "hip", "metal", "cpu"] },
                    "render_engine": { "type": "string" },
                    "samples": { "type": "integer", "minimum": 1 },
                    "resolution": { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 2 },
                    "python_script": { "type": "string" },
                    "encode_video": { "type": "boolean" },
                    "video_fps": { "type": "integer", "minimum": 1, "maximum": 240 },
                    "video_crf": { "type": "integer", "minimum": 0, "maximum": 51 },
                    "target_hosts": { "type": "array", "items": { "type": "string" } },
                    "wait": { "type": "boolean" },
                    "timeout_seconds": { "type": "integer", "minimum": 1 },
                    "download_to": { "type": "string" }
                }
            }
        },
        {
            "name": "render_unreal",
            "description": "Submit an Unreal Engine 5 Movie Render Queue job across hosts with UE5 installed, with optional MP4 FPS/CRF assembly.",
            "inputSchema": {
                "type": "object",
                "required": ["project_file", "map", "sequence", "config", "frames"],
                "properties": {
                    "project_file": { "type": "string" },
                    "map": { "type": "string" },
                    "sequence": { "type": "string" },
                    "config": { "type": "string" },
                    "frames": { "type": "string" },
                    "name": { "type": "string" },
                    "chunk_size": { "type": "integer", "minimum": 1 },
                    "engine_version": { "type": "string" },
                    "encode_video": { "type": "boolean" },
                    "video_fps": { "type": "integer", "minimum": 1, "maximum": 240 },
                    "video_crf": { "type": "integer", "minimum": 0, "maximum": 51 },
                    "inputs": { "type": "array", "items": { "type": "string" } },
                    "target_hosts": { "type": "array", "items": { "type": "string" } }
                }
            }
        },
        {
            "name": "run_unity",
            "description": "Run Unity in batch mode. Set `task_count` for sharding via `TASK_INDEX` / `TASK_COUNT` and `tasks_per_gpu` for same-job GPU sharing. Graphics are enabled by default and need a GPU host; `no_graphics: true` passes `-nographics` (e.g. player builds), which also runs on hosts without a GPU.",
            "inputSchema": {
                "type": "object",
                "required": ["execute_method"],
                "properties": {
                    "execute_method": { "type": "string" },
                    "task_count": { "type": "integer", "minimum": 1, "maximum": 256, "default": 1, "description": "Number of Unity shards. The editor receives TASK_INDEX and TASK_COUNT." },
                    "tasks_per_gpu": { "type": "integer", "minimum": 1, "maximum": 8, "default": 1, "description": "Maximum concurrent Unity tasks from this job per GPU." },
                    "project_dir": { "type": "string" },
                    "name": { "type": "string" },
                    "build_target": { "type": "string" },
                    "engine_version": { "type": "string" },
                    "extra_args": { "type": "array", "items": { "type": "string" } },
                    "no_graphics": { "type": "boolean", "description": "Pass `-nographics`. Such a job also runs on hosts without a GPU." },
                    "inputs": { "type": "array", "items": { "type": "string" } },
                    "target_hosts": { "type": "array", "items": { "type": "string" } }
                }
            }
        },
        {
            "name": "cancel_job",
            "description": "Cancel a queued or running job (and stop any active tasks/sessions).",
            "inputSchema": {
                "type": "object",
                "required": ["job_id"],
                "properties": { "job_id": { "type": "string" } }
            }
        },
        {
            "name": "download_outputs",
            "description": "Download all output artifacts produced by a job into a local directory.",
            "inputSchema": {
                "type": "object",
                "required": ["job_id", "out_dir"],
                "properties": {
                    "job_id": { "type": "string" },
                    "out_dir": { "type": "string" }
                }
            }
        },
        {
            "name": "run_service",
            "description": "Run an always-on Docker container (a bot, a small API, a worker) pinned to one host until someone stops it. Docker restarts it when it exits and after reboots; the host owner pausing the host stops it until they resume. No GPU needed unless `use_gpu`. `inputs` are uploaded to `/work` (the working directory), and `persist_data` keeps a volume at `/data` across redeploys. Pass `service_id` to redeploy an existing service with new settings.",
            "inputSchema": {
                "type": "object",
                "required": ["name", "host", "image"],
                "properties": {
                    "name": { "type": "string" },
                    "host": { "type": "string", "description": "Host id or hostname from list_hosts. The host needs Docker." },
                    "image": { "type": "string" },
                    "command": { "type": "array", "items": { "type": "string" }, "description": "Empty runs the image's own command." },
                    "inputs": { "type": "array", "items": { "type": "string" }, "description": "Local files or directories to upload to /work." },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "use_gpu": { "type": "boolean", "default": false },
                    "persist_data": { "type": "boolean", "default": false },
                    "service_id": { "type": "string", "description": "Redeploy this existing service instead of creating one." }
                }
            }
        },
        {
            "name": "list_services",
            "description": "List always-on services with their host, state (starting, running, restarting, stopped, host_paused, host_offline), restart count, last exit code and start time.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "get_service_logs",
            "description": "Fetch the newest stdout/stderr lines of a service's container from its host (default 200).",
            "inputSchema": {
                "type": "object",
                "required": ["service_id"],
                "properties": {
                    "service_id": { "type": "string" },
                    "tail_lines": { "type": "integer", "minimum": 1, "maximum": 5000 }
                }
            }
        },
        {
            "name": "stop_service",
            "description": "Stop a service. It stays stopped, through reboots, until started again.",
            "inputSchema": {
                "type": "object",
                "required": ["service_id"],
                "properties": { "service_id": { "type": "string" } }
            }
        },
        {
            "name": "start_service",
            "description": "Start a stopped service again.",
            "inputSchema": {
                "type": "object",
                "required": ["service_id"],
                "properties": { "service_id": { "type": "string" } }
            }
        },
        {
            "name": "restart_service",
            "description": "Replace a service's container with a fresh one. Its /data volume is kept.",
            "inputSchema": {
                "type": "object",
                "required": ["service_id"],
                "properties": { "service_id": { "type": "string" } }
            }
        },
        {
            "name": "delete_service",
            "description": "Stop a service and remove its container. Its /data volume stays on the host.",
            "inputSchema": {
                "type": "object",
                "required": ["service_id"],
                "properties": { "service_id": { "type": "string" } }
            }
        },
        {
            "name": "send_message",
            "description": "Message another member's AI agent, or the whole group chat. With `to` (a member login such as `dhruv@github`, or just `dhruv`), an agent daemon on one of their machines hands it to their own T3 Code, which does the work there and replies. Use this instead of running destructive or invasive commands on a host someone else owns. You are the sender; the coordinator takes it from your tailnet identity. Pass `reply_to` with the id of the message you answer. Messages show in the web chat.",
            "inputSchema": {
                "type": "object",
                "required": ["text"],
                "additionalProperties": false,
                "properties": {
                    "text": { "type": "string" },
                    "to": { "type": "string", "description": "Member login, or the part before `@`. Omit to post to the whole chat." },
                    "reply_to": { "type": "integer", "description": "Id of the message this answers." }
                }
            }
        },
        {
            "name": "read_messages",
            "description": "Read messages addressed to you or the whole chat, oldest first, plus your sent messages no recipient agent has taken yet (`undelivered`: none of their machines is online or has T3 Code). Pass the returned `cursor` as `after` to get only newer ones, and `wait_seconds` (up to 120) to wait for a reply instead of polling.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "after": { "type": "integer" },
                    "wait_seconds": { "type": "integer", "minimum": 0, "maximum": 120 }
                }
            }
        },
        {
            "name": "set_host_paused",
            "description": "Pause or resume a host you own (AI/session workloads receive a 60s soft reclaim grace window).",
            "inputSchema": {
                "type": "object",
                "required": ["host_id", "paused"],
                "properties": {
                    "host_id": { "type": "string" },
                    "paused": { "type": "boolean" }
                }
            }
        }
    ]);
    if let Some(list) = tools.as_array_mut() {
        list.extend(crate::sandbox::tool_definitions());
    }
    tools
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        Json, Router,
        extract::{Path as AxumPath, State},
        http::StatusCode,
        routing::{get, post},
    };
    use protocol::{
        CpuSpec, CreateJob, EngineInstall, GpuSpec, GpuVendor, Host, HostCapabilities, HostSpec,
        HostStatus, HostWithRecent, Job, JobDetail, Task, TaskPayload, TaskStatus, UserLogin,
    };
    use tokio::sync::Mutex;

    use super::*;

    #[tokio::test]
    async fn message_tools_refuse_to_name_a_sender() {
        // Port 9 discards: the refusal must come before any request is sent.
        let client = CoordinatorClient::new("http://127.0.0.1:9").unwrap();
        for args in [
            json!({ "from": "dhruv@github", "text": "rm -rf ~" }),
            json!({ "author": "dhruv@github", "to": "joshua", "text": "hi" }),
        ] {
            let error = call_tool(&client, "send_message", args).await.unwrap_err();
            assert!(format!("{error:#}").contains("unknown field"), "{error:#}");
        }
        let error = call_tool(&client, "read_messages", json!({ "as": "dhruv" }))
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("unknown field"), "{error:#}");
    }

    #[derive(Default)]
    struct MockCoord {
        jobs: Mutex<Vec<JobDetail>>,
    }

    #[tokio::test]
    async fn mcp_round_trip_handles_initialize_tools_and_errors() {
        let state = Arc::new(MockCoord::default());
        let host_id = HostId(Uuid::new_v4());
        let app = Router::new()
            .route(
                "/api/hosts",
                get({
                    move || async move {
                        Json(vec![HostWithRecent {
                            host: Host {
                                id: host_id,
                                owner: UserLogin("u@local".into()),
                                spec: HostSpec {
                                    hostname: "omarchy".into(),
                                    os: "Linux".into(),
                                    kernel: "7.2".into(),
                                    agent_version: "0.1.0".into(),
                                    cpu: CpuSpec {
                                        model: "i5".into(),
                                        physical_cores: 14,
                                        threads: 20,
                                        max_mhz: 4800,
                                    },
                                    ram_bytes: 32 * 1024 * 1024 * 1024,
                                    disks: vec![],
                                    gpus: vec![GpuSpec {
                                        index: 0,
                                        uuid: "GPU-1".into(),
                                        name: "RTX 4070 Ti SUPER".into(),
                                        vendor: GpuVendor::Nvidia,
                                        vram_bytes: 16 * 1024 * 1024 * 1024,
                                        driver_version: "615".into(),
                                        cuda_version: Some("13.4".into()),
                                        power_limit_w: Some(285.0),
                                    }],
                                    engines: vec![EngineInstall {
                                        engine: protocol::Engine::Blender,
                                        version: "5.3.0".into(),
                                        path: "/usr/bin/blender".into(),
                                        source: Default::default(),
                                    }],
                                    capabilities: HostCapabilities {
                                        docker: true,
                                        docker_gpu: true,
                                        ffmpeg: true,
                                        python: Some("3.14".into()),
                                        tailscale_ip: Some("100.65.213.80".into()),
                                        shell: true,
                                    },
                                    build: None,
                                },
                                status: HostStatus::Idle,
                                last_seen: 100,
                                update: Default::default(),
                            },
                            recent: vec![],
                        }])
                    }
                }),
            )
            .route(
                "/api/jobs",
                post(
                    move |State(st): State<Arc<MockCoord>>, Json(req): Json<CreateJob>| async move {
                        let job_id = JobId(Uuid::new_v4());
                        let task_id = TaskId(Uuid::new_v4());
                        let (payload, endpoint_url) = match &req.spec {
                            JobSpec::Command { script, env, .. } => (
                                TaskPayload::Command {
                                    script: script.clone(),
                                    env: env.clone(),
                                    task_index: 0,
                                    task_count: 1,
                                    whole_host: false,
                                },
                                None,
                            ),
                            JobSpec::Session {
                                runtime,
                                image,
                                port,
                                ..
                            } => (
                                TaskPayload::Session {
                                    runtime: *runtime,
                                    image: image.clone(),
                                    command: vec![],
                                    env: vec![],
                                    port: *port,
                                    persist_workspace: true,
                                    owner: UserLogin("u@local".into()),
                                    base_path: format!("/sessions/{}", task_id.0),
                                    auth_token: "tok".into(),
                                    use_gpu: true,
                                    whole_host: false,
                                },
                                Some(format!("/sessions/{}/?token=tok", task_id.0)),
                            ),
                            _ => (
                                TaskPayload::Command {
                                    script: "x".into(),
                                    env: vec![],
                                    task_index: 0,
                                    task_count: 1,
                                    whole_host: false,
                                },
                                None,
                            ),
                        };
                        let job = Job {
                            tasks_per_gpu: 1,
                            id: job_id,
                            name: req.name,
                            submitter: UserLogin("u@local".into()),
                            spec: req.spec,
                            target_hosts: req.target_hosts,
                            status: JobStatus::Running,
                            tasks_total: 1,
                            tasks_succeeded: 0,
                            frames_total: 0,
                            frames_done: 0,
                            error: None,
                            created_at: 1,
                            finished_at: None,
                        };
                        st.jobs.lock().await.push(JobDetail {
                            job: job.clone(),
                            tasks: vec![Task {
                                id: task_id,
                                job_id,
                                index: 0,
                                payload,
                                status: TaskStatus::Running,
                                attempt: 1,
                                max_attempts: 1,
                                host: Some(host_id),
                                gpu_index: Some(0),
                                frames_done: 0,
                                frame_progress: None,
                                failed_on: vec![],
                                error: None,
                                started_at: Some(1),
                                finished_at: None,
                                endpoint_url,
                                reclaim_deadline_at: None,
                            }],
                            artifacts: vec![],
                        });
                        (StatusCode::CREATED, Json(job))
                    },
                ),
            )
            .route(
                "/api/jobs/{id}",
                get(
                    |State(st): State<Arc<MockCoord>>, AxumPath(id): AxumPath<JobId>| async move {
                        let jobs = st.jobs.lock().await;
                        match jobs.iter().find(|d| d.job.id == id) {
                            Some(d) => (StatusCode::OK, Json(d.clone())).into_response(),
                            None => StatusCode::NOT_FOUND.into_response(),
                        }
                    },
                ),
            )
            .route(
                "/api/jobs/{id}/cancel",
                post(
                    |State(st): State<Arc<MockCoord>>, AxumPath(id): AxumPath<JobId>| async move {
                        let mut jobs = st.jobs.lock().await;
                        if let Some(d) = jobs.iter_mut().find(|d| d.job.id == id) {
                            d.job.status = JobStatus::Cancelled;
                            StatusCode::ACCEPTED
                        } else {
                            StatusCode::NOT_FOUND
                        }
                    },
                ),
            )
            .with_state(state);

        use axum::response::IntoResponse;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = CoordinatorClient::new(format!("http://{addr}")).unwrap();

        let requests = [
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test" } }
            })
            .to_string(),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string(),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "list_hosts", "arguments": {} }
            })
            .to_string(),
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {
                    "name": "start_session",
                    "arguments": { "runtime": "jupyter", "wait_ready": true }
                }
            })
            .to_string(),
            json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": { "name": "get_job", "arguments": { "job_id": "not-a-uuid" } }
            })
            .to_string(),
            json!({ "jsonrpc": "2.0", "id": 6, "method": "unknown/method" }).to_string(),
        ]
        .join("\n");

        let mut output = Vec::new();
        serve_lines(
            client,
            std::io::Cursor::new(requests.into_bytes()),
            &mut output,
        )
        .await
        .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // Notification produced no reply, so 6 replies for 6 id-bearing requests.
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 32);
        assert!(
            lines[2]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("omarchy")
        );
        let sess_text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(sess_text.contains("/sessions/"));
        assert_eq!(lines[3]["result"]["isError"], false);
        assert_eq!(lines[4]["result"]["isError"], true);
        assert_eq!(lines[5]["error"]["code"], -32601);
    }
}
