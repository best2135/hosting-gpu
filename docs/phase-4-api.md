# Phase 4 API Contract: Interactive GPU Sessions, Soft Reclaim & Distributed Gang Compute

Phase 4 adds two major capabilities on top of the Phase 2/3 job platform while preserving full backwards compatibility with persisted SQLite `Job` / `Task` JSON records via `#[serde(default)]`:

1. **Interactive GPU Sessions (`JobSpec::Session`)** — Long-lived JupyterLab, ComfyUI, vLLM, or custom web containers with coordinator-proxied HTTP + WebSocket access (`/sessions/{task_id}/`), per-user persistent `/workspace` storage, shared model/dataset caches, and a 60-second soft-reclaim grace period when the host owner pauses their machine.
2. **Gang-Scheduled Multi-Node Distributed Compute (`JobSpec::Distributed`)** — All-or-nothing multi-host scheduling that reserves `N` matching nodes simultaneously and injects PyTorch/NCCL rendezvous environment variables (`MASTER_ADDR`, `MASTER_PORT`, `WORLD_SIZE`, `NODE_RANK`, `RANK`, `LOCAL_WORLD_SIZE`, `NCCL_SOCKET_IFNAME`).

Wire types live in [`crates/protocol/src/lib.rs`](../crates/protocol/src/lib.rs) and exported TypeScript bindings live in [`web/src/gen/`](../web/src/gen/).

---

## 1. Protocol Additions

### `SessionRuntime`
```rust
#[serde(rename_all = "snake_case")]
pub enum SessionRuntime {
    Jupyter,
    ComfyUi,
    Vllm,
    Custom,
}
```
Serialized values: `"jupyter"`, `"comfy_ui"`, `"vllm"`, `"custom"`.

### `JobSpec` Variants
- `JobSpec::Session`:
  - `runtime: SessionRuntime`
  - `image: String` (non-empty, no whitespace or NUL)
  - `command: Vec<String>` (`#[serde(default)]`)
  - `env: Vec<EnvVar>` (`#[serde(default)]`)
  - `port: u16` (`1..=65535`)
  - `persist_workspace: bool` (default `true`)
  - `use_gpu: bool` (default `true`)
  - `min_vram_bytes: u64` (default `0`)
  - `min_cuda: Option<String>` (default `None`)
  - `whole_host: bool` (default `false`)
  - `replicas: u32` (default `1`, `1..=64`). Above 1 only for `Vllm` and `Custom`. See [Inference swarms](#inference-swarms-swarmsjob_id).
- `JobSpec::Distributed`:
  - `image: String` (non-empty, no whitespace or NUL)
  - `command: Vec<String>` (`#[serde(default)]`)
  - `env: Vec<EnvVar>` (`#[serde(default)]`)
  - `nodes: u32` (`1..=64`)
  - `master_port: u16` (`1..=65535`, default `29500`)
  - `use_gpu: bool` (default `true`)
  - `min_vram_bytes: u64` (default `0`)
  - `min_cuda: Option<String>` (default `None`)
  - `whole_host: bool` (default `true`)

### `TaskPayload` Variants
- `TaskPayload::Session`:
  - Same container settings plus coordinator-assigned:
    - `owner: UserLogin` (job submitter, used for per-user workspace isolation on host)
    - `base_path: String` (`/sessions/{task_id}`)
    - `auth_token: String` (64-char random hex token generated per session task)
- `TaskPayload::Distributed`:
  - `image`, `command`, `env`, `use_gpu`, `whole_host`
  - `node_rank: u32` (`0..world_size`)
  - `world_size: u32` (`nodes`)
  - `master_addr: String` (empty string when queued; populated at gang-dispatch time)
  - `master_port: u16`

### `AgentMessage` Variants & `Task` Fields
- `AgentMessage::TaskEndpoint { task_id, attempt, upstream_url }`
  - Sent by the agent once the interactive session container is listening on `<bind_ip>:<host_port>`.
  - `upstream_url` is e.g. `"http://100.64.0.12:41234"` or `"http://127.0.0.1:41234"`.
- `AgentMessage::TaskReclaiming { task_id, attempt, deadline_at }`
  - Sent by the agent when the host owner pauses while an AI/session workload (`Session`, `Container`, `Distributed`) is running and SIGTERM has been issued with a 60s grace window until `deadline_at` (`UnixMs`).
- `Task` new backwards-compatible fields (`#[serde(default)]`):
  - `endpoint_url: Option<String>` — coordinator-relative URL exposed to browsers once ready (never leaks raw host IP/port).
  - `reclaim_deadline_at: Option<UnixMs>` — deadline timestamp if soft reclaim is active.

---

## 2. Coordinator Semantics (`crates/coordinator/`)

### Dependencies & Persistence
- `crates/coordinator/Cargo.toml`:
  - Add `reqwest = { version = "0.12", default-features = false, features = ["rustls-tls", "stream"] }` to `[dependencies]`.
  - Move `tokio-tungstenite = "0.30.0"` from `[dev-dependencies]` to `[dependencies]`.
- `Store` (`crates/coordinator/src/store.rs`): jobs and tasks are persisted as serialized JSON in `jobs.record` / `tasks.record`, so `#[serde(default)]` on `endpoint_url` and `reclaim_deadline_at` keeps existing SQLite databases readable without schema breaks.

### Submission Validation (`POST /api/jobs`)
- `JobSpec::Session`:
  - Reject empty image, whitespace/NUL in image, invalid `env` keys, invalid `min_cuda`, `port == 0`, `replicas` outside `1..=64`, or `replicas > 1` for `Jupyter` or `ComfyUi`.
  - Create **`replicas` tasks**, each with its own `task_id` and `max_attempts: 1`, `frames_total: 0`, `base_path = format!("/sessions/{}", task_id.0)`, and one cryptographically/randomly generated 32-byte lowercase hex `auth_token` shared by every replica.
- `JobSpec::Distributed`:
  - Reject empty image, whitespace/NUL in image, `nodes` outside `1..=64`, `master_port == 0`, invalid `env` keys, or invalid `min_cuda`.
  - Create **`nodes` tasks** (`index = 0..nodes`, `node_rank = 0..nodes`, `world_size = nodes`, `master_addr = String::new()`, `master_port`, `max_attempts: 1`, `frames_total: 0`).

### Scheduling & Reclaim Rules
- **Host matching (`Session` & `Distributed`):**
  - Require `capabilities.docker == true`, and if `use_gpu == true`, require `capabilities.docker_gpu == true` and at least one GPU matching `min_vram_bytes` + `min_cuda` (or all GPUs idle & matching when `whole_host == true`).
  - If `use_gpu == false && min_vram_bytes == 0 && min_cuda.is_none() && !whole_host`, hosts with 0 GPUs may also run on virtual slot `gpu_index = 0`.
- **Gang Scheduling (`Distributed`):**
  - **All-or-nothing placement:** A queued `Distributed` job with `nodes = N` is only dispatched when at least `N` **distinct** eligible online, non-paused hosts all have qualifying free slots simultaneously.
  - Select rank `0` host first. Determine `master_addr` from rank-0 host's `spec.capabilities.tailscale_ip` if `Some`, otherwise the host's observed WebSocket peer IP if non-unspecified, otherwise `"127.0.0.1"`.
  - Write `master_addr` into every task's `TaskPayload::Distributed` and assign all `N` tasks atomically in one scheduling pass.
  - **Coordinated failure / cancellation:** Because `max_attempts == 1`, if any rank finishes `Failed`, or is `Cancelled` (including owner pause or host disconnect), immediately cancel all sibling tasks of the same `Distributed` job (sending `CancelTask` to any active siblings). Do **not** silently requeue single ranks onto another host.
- **Interactive `Session` lifecycle:**
  - Single attempt (`max_attempts: 1`): if the session is paused/reclaimed or the host disconnects, do **not** requeue onto another host (user data lives in that host's `/workspace`); transition the session cleanly to `Cancelled` (or `Failed` on container crash) and tear down proxy state.
  - On `AgentMessage::TaskEndpoint { task_id, attempt, upstream_url }` accepted for the active run:
    - Store `(upstream_url, runtime, auth_token)` in memory keyed by `task_id`.
    - Set `task.endpoint_url`:
      - For `SessionRuntime::Jupyter`: `Some(format!("/sessions/{}/?token={}", task_id.0, auth_token))`
      - For `ComfyUi`, `Vllm`, `Custom`: `Some(format!("/sessions/{}/", task_id.0))`
    - Persist & broadcast `BrowserEvent::TaskUpserted`.
  - On `AgentMessage::TaskReclaiming { task_id, attempt, deadline_at }` accepted for the active run:
    - Set `task.reclaim_deadline_at = Some(deadline_at)` and broadcast `BrowserEvent::TaskUpserted`.
  - Clear `upstream_url` from the proxy registry and clear `task.endpoint_url = None`, `task.reclaim_deadline_at = None` when the task terminates or disconnects.

### Reverse Proxy Routes (`/sessions/{task_id}` and `/sessions/{task_id}/{*rest}`)
- Mounted on the top-level coordinator router behind `identity::require_caller` authentication (same Tailscale/dev-user auth middleware as `/api`).
- Look up `task_id`:
  - Unknown `task_id` or non-`Session` task -> `404 Not Found`.
  - `Session` task without an active `upstream_url` (still starting or already finished) -> `503 Service Unavailable`.
- Forward requests to `<upstream_url><forwarded_path>[?<query>]`:
  - **Path forwarding:**
    - `SessionRuntime::Jupyter`: preserve `/sessions/{task_id}...` intact (e.g. `/sessions/<id>/lab` -> `<upstream>/sessions/<id>/lab`).
    - `ComfyUi`, `Vllm`, `Custom`: strip the `/sessions/{task_id}` prefix (e.g. `/sessions/<id>/v1/models` -> `<upstream>/v1/models`, `/sessions/<id>` or `/sessions/<id>/` -> `<upstream>/`).
  - Forward HTTP method, query parameters, streaming body (`reqwest`), and non-hop-by-hop headers (inject/preserve `X-Forwarded-Prefix: /sessions/{task_id}`, `X-Forwarded-Proto`, `Host` rewritten appropriately).
  - If request is a WebSocket upgrade (`axum::extract::ws::WebSocketUpgrade`), connect upstream via `tokio_tungstenite::connect_async` (converting `http://` -> `ws://`, `https://` -> `wss://`, forwarding query string & `Sec-WebSocket-Protocol` if present) and bridge frames bidirectionally.

### Inference swarms (`/swarms/{job_id}`)
A `Vllm` or `Custom` session with `replicas > 1` runs that many identical containers, placed like any other session tasks, so they spread across the farm's GPUs. `/swarms/{job_id}`, `/swarms/{job_id}/` and `/swarms/{job_id}/{*rest}` give the swarm one stable URL:
- Strip the `/swarms/{job_id}` prefix and forward through the same code as `/sessions/{task_id}`, with `X-Forwarded-Prefix: /swarms/{job_id}`.
- Pick the ready replica with the fewest requests and websockets in flight, rotating among ties. A request counts until its response body finishes, and a websocket until it closes. Requests through a replica's own `/sessions/{task_id}` URL count too.
- No ready replica: `503` for a known session job, `404` for an unknown one. A failed request is not retried on another replica.
- Replicas are single-attempt like any session, so one replica failing ends the whole job and cancels its siblings. Reclaim of one replica's host cancels the job the same way.
- The CLI and MCP report the swarm URL as `session_url`. The dashboard shows it with the count of ready replicas.

---

## 3. Agent Runner & Soft Reclaim (`crates/agent/`)

### `TaskPayload::Session`
- Verify `docker` (and `docker_gpu` if `use_gpu`).
- Allocate an ephemeral free host port on `bind_ip` (`spec.capabilities.tailscale_ip` if present, else `"127.0.0.1"`).
- Container name: `hosting-gpu-<task_id>-<attempt>` (removed with `docker rm -f` on teardown).
- Bind port `-p <bind_ip>:<host_port>:<port>`.
- Mounts:
  - Shared caches (matching Phase 3 layout):
    - `<cache_dir>/huggingface:/cache/huggingface`
    - `<cache_dir>/datasets:/datasets`
    - `<cache_dir>/pip:/cache/pip`
  - Env vars: `HF_HOME=/cache/huggingface`, `HUGGINGFACE_HUB_CACHE=/cache/huggingface/hub`, `PIP_CACHE_DIR=/cache/pip`, `SESSION_PORT=<port>`, `SESSION_BASE_PATH=<base_path>`, `SESSION_TOKEN=<auth_token>`, `JOB_ID=<job_id>`, plus custom `env` entries.
  - Per-user persistent workspace (when `persist_workspace == true`): create `<state_dir>/workspaces/<sanitized_owner>` (sanitized `[A-Za-z0-9._-]`, non-empty fallback) and mount `-v <dir>:/workspace`.
  - Task work/input/output dirs: `-v <work>:/inputs:ro` (or `/work`) and `-v <work>/out:/outputs`, with `-e OUT_DIR=/outputs`.
  - GPU flags: `--gpus all` if `use_gpu && whole_host`, `--gpus device=<gpu_index>` if `use_gpu && !whole_host`, omitted if `!use_gpu`.
- Default command when `command.is_empty()`:
  - `SessionRuntime::Jupyter`: `jupyter lab --ip=0.0.0.0 --port=<port> --no-browser --allow-root --ServerApp.base_url=<base_path> --ServerApp.token=<auth_token> --ServerApp.allow_origin=* --notebook-dir=/workspace`
  - Other runtimes (`ComfyUi`, `Vllm`, `Custom`): rely on the image default `ENTRYPOINT`/`CMD` unless custom `command` is provided.
- **Readiness Probe:** Poll TCP connect to `<bind_ip>:<host_port>` while container is running (e.g. every 250ms–500ms); as soon as it accepts connections, send `AgentMessage::TaskEndpoint { task_id, attempt, upstream_url: format!("http://{}:{}", bind_ip, host_port) }`.

### 60-Second Soft Reclaim Grace Period
- Distinguish explicit user `CancelTask` (`ImmediateCancel`) from host owner pause (`PauseReclaim`):
  - For **AI workloads** (`Session`, `Container`, `Distributed`) when paused by owner:
    1. Compute `deadline_at = now_ms() + reclaim_grace_ms` (default `60_000` ms, injectable for tests).
    2. Emit `AgentMessage::TaskReclaiming { task_id, attempt, deadline_at }`.
    3. Send graceful `SIGTERM` (`docker stop --time <grace_secs> hosting-gpu-<task_id>-<attempt>`).
    4. Wait up to the grace deadline for clean exit (collecting any `/outputs` written during shutdown before removing the container if stopped cleanly, or force `docker rm -f` once expired) and report `TaskOutcome::Cancelled`.
  - For explicit `CancelTask` (user stops a job/session) or non-AI engines (`Blender`, `Unreal`, `Unity`) on owner pause: stop immediately as before.

### `TaskPayload::Distributed`
- Launch `docker run --rm --name hosting-gpu-<task_id>-<attempt> --network host --ipc=host` (plus `--gpus`, shared caches, `/work:/work`, `/work/out:/outputs`).
- Inject distributed environment variables:
  - `MASTER_ADDR=<master_addr>`
  - `MASTER_PORT=<master_port>`
  - `WORLD_SIZE=<world_size>`
  - `NODE_RANK=<node_rank>`
  - `RANK=<node_rank>`
  - `LOCAL_WORLD_SIZE=<1 or host GPU count when whole_host>`
  - `NCCL_SOCKET_IFNAME=tailscale0` when `capabilities.tailscale_ip.is_some()` and user `env` didn't already set `NCCL_SOCKET_IFNAME`.
  - Plus `OUT_DIR=/outputs`, `WORK_DIR=/work`, `JOB_ID`, and user `env` (applied last so user overrides win).
- Stream stdout/stderr logs, parse `PROGRESS: <n>`, and upload artifacts under `<work>/out/`.

---

## 4. Web Studio UI (`web/`)

Strictly under `web/` without modifying `web/src/gen/*` (generated by `cargo test -p protocol`):
1. **`NewJobPage` tabs:**
   - **Interactive Session** (`engine: "session"`): runtime presets (JupyterLab PyTorch GPU port `8888`, ComfyUI port `8188`, vLLM OpenAI Server port `8000`, Custom Web Container), image, port, startup command, persistent `/workspace` toggle, GPU/VRAM/CUDA/Whole-host options, env vars.
   - **Multi-Node Cluster** (`engine: "distributed"`): presets (PyTorch DDP `torchrun`, NCCL All-Reduce Benchmark), `nodes` count with live count of matching ready hosts, `master_port` (default `29500`), image, command, env vars, GPU constraints, whole-host toggle.
2. **Active Sessions & Soft-Reclaim UX:**
   - Active Sessions strip/section on Jobs/Overview & Session controls on Job Detail: elapsed runtime, host/GPU badge, **"Open Session"** button linking to `task.endpoint_url` (`target="_blank" rel="noopener noreferrer"`) when ready (or "Starting container…" spinner while `endpoint_url == null`), and **"Stop Session"** button.
   - Live 1s countdown banner whenever `task.reclaim_deadline_at != null` warning the user to save work to `/workspace` before SIGKILL.
3. **Distributed Gang View:**
   - On Job Detail for `engine: "distributed"`, show `MASTER_ADDR:MASTER_PORT`, `WORLD_SIZE`, and per-rank node cards (`Rank 0 (Master)`, `Rank 1`, …).
4. **Mocks & Tests:**
   - Update `workloads.ts`, `samples.ts`, `fake-coordinator.ts` (including simulated ready `endpoint_url`, mock `/sessions/{task_id}/` page response, reclaim simulation, and multi-host gang dispatch), and `web/test/*`.
