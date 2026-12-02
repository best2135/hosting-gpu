# Phase 3 Multi-Workload Compute & Engine Connectors API

Phase 3 extends `hosting-gpu` beyond single-`.blend` renders into a multi-workload distributed GPU/CPU compute platform while preserving backward compatibility with Phase 2 SQLite state.

Wire types live in [`crates/protocol/src/lib.rs`](../crates/protocol/src/lib.rs) and generated TypeScript definitions in [`web/src/gen/`](../web/src/gen/).

## 1. Host Capabilities

`HostSpec.capabilities` (`HostCapabilities`, `#[serde(default)]` for Phase 2 backwards compatibility) is detected by `hosting-gpu-agent` at startup:

- `docker`: `true` if `docker info` succeeds.
- `docker_gpu`: `true` if `docker info` advertises an `nvidia` runtime, or `nvidia-ctk` / `nvidia-container-runtime` is on `PATH`.
- `ffmpeg`: `true` if `ffmpeg -version` succeeds.
- `python`: `Some("<version>")` parsed from `python3 --version` if present on `PATH`.
- `tailscale_ip`: `Some("<ipv4>")` from `tailscale ip -4` if connected (non-fatal if absent).

## 2. Workloads (`JobSpec` & `TaskPayload`)

All variants keep `#[serde(tag = "engine", rename_all = "snake_case")]`.

### `blender` (Upgraded)
- Phase 2 fields (`blend_file`, `scene`, `frames`, `chunk_size`, `format`, `device`) plus optional Phase 3 fields (`#[serde(default)]`):
  - `render_engine`: optional `"CYCLES"` or `"BLENDER_EEVEE"` override (`scene.render.engine = ...`).
  - `samples`: optional positive Cycles sample override (`scene.cycles.samples = N`).
  - `resolution`: optional `[width, height]` (`> 0`) override (`resolution_x`, `resolution_y`, `resolution_percentage = 100`).
  - `python_script`: optional safe relative path of a script present in `inputs`, passed via `--python <work>/<python_script>` (always preserving `--disable-autoexec`).
  - `encode_video`: if `true`, once every frame task succeeds, the coordinator invokes `ffmpeg` (if available on `PATH`) to encode sorted PNG/JPEG output frames into `output.mp4` (`-c:v libx264 -pix_fmt yuv420p -movflags +faststart`), stores the MP4 as a blob, and attaches it as an artifact on the job (non-fatal warning logged if `ffmpeg` is missing or fails).
- **Splitting:** frame chunks (`frames_total = parsed_frames.len()`).
- **Host requirement:** `Engine::Blender` installed.

### `command` (Native Script / Distributed Map-Reduce)
- Fields: `script` (non-empty), `env: EnvVar[]` (`key` non-empty, no `=` or `\0`), `tasks` (`1..=1000`, default `1`), `min_vram_bytes`, `min_cuda`, `whole_host`.
- **Splitting:** `tasks` parallel tasks (`task_index = 0..tasks`, `task_count = tasks`, `frames_total = 0`).
- **Execution (`crates/agent`):**
  - Runs `sh -c <script>` in `<work>` (with staged `inputs`).
  - Sets `OUT_DIR=<work>/out`, `WORK_DIR=<work>`, `TASK_INDEX`, `TASK_COUNT`, `JOB_ID`, custom `env`, and `CUDA_VISIBLE_DEVICES`: set to `<gpu_index>` for single-GPU tasks, or omitted/all when `whole_host` is true or host has 0 GPUs.
  - Parses stdout/stderr lines matching `PROGRESS: <n>` (`0..=100` percentage or `0.0..=1.0` fraction) to emit `AgentMessage::TaskProgress { frames_done: 0, frame_progress: Some(p) }`.
  - Collects every regular file written anywhere under `<work>/out/` (preserving relative paths under `out/`) and uploads them as `OutputFile` artifacts.

### `container` (Docker / AI Batch & Inference)
- Fields: `image` (non-empty, no whitespace/NUL), `command: string[]`, `env: EnvVar[]`, `tasks` (`1..=1000`, default `1`), `use_gpu` (default `true`), `min_vram_bytes`, `min_cuda`, `whole_host`.
- **Splitting:** `tasks` parallel tasks (`task_index = 0..tasks`, `task_count = tasks`, `frames_total = 0`).
- **Execution (`crates/agent`):**
  - Runs `docker run --rm --name hosting-gpu-<task_id>-<attempt>` with:
    - `-v <work>:/work`
    - `-v <work>/out:/outputs`
    - `-v <cache>/huggingface:/cache/huggingface`
    - `-v <cache>/datasets:/datasets`
    - `-w /work`
    - `-e OUT_DIR=/outputs`, `-e WORK_DIR=/work`, `-e TASK_INDEX`, `-e TASK_COUNT`, `-e JOB_ID`, `-e HF_HOME=/cache/huggingface`, plus custom `-e KEY=VALUE`
    - GPU flags: if `use_gpu`: `--gpus all` when `whole_host` is true, else `--gpus device=<gpu_index>`.
    - `<image>` followed by `<command...>`.
  - Parses `PROGRESS:` lines and uploads everything written under `<work>/out/` as `OutputFile` artifacts.
  - On `CancelTask`, host pause, or coordinator disconnect, kills the child process **and** executes `docker rm -f hosting-gpu-<task_id>-<attempt>` so no orphan GPU container lingers.

### `unreal` (Unreal Engine 5 Movie Render Queue)
- Fields: `project_file` (safe relative path, or host-local path when `inputs` is empty; validated safe relative if `inputs` contains it), `map`, `sequence`, `config`, `engine_version` (optional prefix/exact match), `frames`, `chunk_size` (`> 0`).
- **Splitting:** frame chunks (`frames_total = parsed_frames.len()`).
- **Host requirement:** matching `Engine::Unreal` install in `HostSpec.engines` (matching `engine_version` prefix if specified).
- **Execution (`crates/agent`):** launches `UnrealEditor-Cmd` with `<work>/<project_file> <map> -game -MoviePipelineConfig=<config> -LevelSequence=<sequence> -MovieFolder=<work>/out` (plus frame range / `-RenderOffscreen -Unattended -stdout`), streams logs, uploads `<work>/out/`.

### `unity` (Unity Batchmode)
- Fields: `project_dir` (safe relative path), `execute_method` (non-empty), `build_target`, `engine_version`, `extra_args`.
- **Splitting:** 1 task (`frames_total = 0`).
- **Host requirement:** matching `Engine::Unity` install in `HostSpec.engines` (matching `engine_version` prefix if specified).
- **Execution (`crates/agent`):** launches `Unity -batchmode -nographics -quit -projectPath <work>/<project_dir> -executeMethod <execute_method>` (plus optional `-buildTarget <build_target>`, `<extra_args...>`, `-logFile -`, and `OUT_DIR=<work>/out`), streams logs, uploads `<work>/out/`.

## 3. Coordinator Scheduling & State Fixes

### Capability, VRAM, CUDA, and `whole_host` matching
- **Engine match:** `Blender` -> `Engine::Blender`; `Unreal` -> `Engine::Unreal` (matching `engine_version` prefix if given); `Unity` -> `Engine::Unity` (matching `engine_version` prefix if given).
- **Container / Command match:**
  - `Container`: host must have `capabilities.docker == true`; if `use_gpu == true`, host must also have `capabilities.docker_gpu == true`.
  - GPU requirement: if `min_vram_bytes > 0 || min_cuda.is_some()` (or `Container { use_gpu: true }` or `whole_host == true`), schedule only on a GPU meeting `gpu.vram_bytes >= min_vram_bytes` and semantic `major.minor` `gpu.cuda_version >= min_cuda`.
  - CPU-only fallback: `Command` or `Container { use_gpu: false }` with `min_vram_bytes == 0 && min_cuda.is_none() && !whole_host` may also schedule on online non-paused hosts that have **0 GPUs** (using a virtual slot `gpu_index = 0`, 1 task at a time on that host).
  - `whole_host == true`: host must have **all** GPUs idle (0 busy GPUs), and every GPU on the host is eligible for the constraints (`min_vram_bytes`, `min_cuda`). While the task runs (`Assigned` / `Running`), the task occupies **all** GPUs on the host; when it finishes/cancels/requeues, all GPUs become free.

### `BrowserEvent::Snapshot` includes `active_tasks`
- `Snapshot { hosts, jobs, active_tasks }` carries every task currently in `Assigned` or `Running` state so browsers joining mid-run immediately display active host badges and busy host indicators without extra fetches.

### Pause/Requeue attempt counter fix
- `requeue()` resets `status = Queued`, clears `host`, `gpu_index`, `started_at`, `frames_done`, and `frame_progress` **without** incrementing `attempt`.
- Dispatch increments `task.attempt += 1` (so first run is `attempt = 1`; after a pause/requeue, next run is `attempt = 2`).
- `registry.accepts(conn, task_id, attempt)` requires `task.status` in `{Assigned, Running}`, `task.host == Some(host_id)`, and `task.attempt == attempt`, so stale reports from an interrupted attempt are rejected both while `Queued` and once re-dispatched.

### Blobs & Archives (`crates/coordinator/src/files.rs`)
- `archive()` calls `std::fs::create_dir_all(files.0.as_path())` before `tempfile::tempfile_in(...)` so 0-artifact ZIPs work even before any blob upload creates `data_dir`.
- `GET /api/blobs/{hash}?name=<file>&inline=1`: when `inline=true` (or `inline=1`), sets `Content-Type` inferred from `name` (e.g. `image/png`, `video/mp4`) **without** `Content-Disposition: attachment`, enabling direct inline `<img>` and `<video>` playback.

## 4. Downloadable Engine Connectors
- Served statically from `web/public/downloads/` (mirrored in `connectors/`) so `/connectors` remains a client-side route:
  - `/downloads/hosting_gpu_addon.py` (Blender 4.x/5.x Render Properties panel)
  - `/downloads/HostingGpuSubmitter.cs` (Unity Editor `Tools/hosting-gpu/Submit Job`)
  - `/downloads/hosting_gpu_ue5.py` (UE5 Python Editor Utility MRQ submitter)
