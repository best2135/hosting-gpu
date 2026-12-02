---
name: hosting-gpu
description: >-
  Run compute workloads, model training/fine-tuning, GPU inference, Python/shell scripts,
  Docker containers, interactive JupyterLab/ComfyUI/vLLM sessions, multi-node distributed DDP/NCCL
  jobs, and Blender/UE5/Unity renders on remote GPUs in the `hosting-gpu` tailnet cluster.
  Activate whenever the user wants to run work on a remote/friend GPU, check available GPUs or
  VRAM, offload heavy scripts/builds, start a GPU notebook or server, inspect job logs, or download
  job outputs.
---

# hosting-gpu Compute & GPU Cluster Tooling

Use the **`hosting-gpu` MCP server tools** directly when available (registered globally for Claude Code, Codex, and Antigravity), or fall back to the **`hosting-gpu` CLI** (`~/.local/bin/hosting-gpu`).

## Core Workflow

1. **Inspect cluster hardware first:**
   - MCP: `list_hosts`
   - CLI: `hosting-gpu hosts`
   - Check `status` (`idle`, `busy`, `paused`, `offline`), each GPU's `vram_gb`, `cuda` version, live `util_pct` / `temp_c`, `capabilities.docker`, `capabilities.docker_gpu`, `capabilities.ffmpeg`, `capabilities.tailscale_ip`, and installed 3D `engines`.

2. **Choose the right workload:**
   - **Quick host GPU/CPU script (`run_script` / `hosting-gpu run-script`):**
     Best for running local Python/PyTorch/CUDA scripts or multi-shard parameter sweeps directly on a host without building a Docker image.
     - Files/dirs passed in `inputs` are uploaded into the task work directory (`$WORK_DIR`).
     - Write all generated models, plots, metrics, JSON, or archives to **`$OUT_DIR`** so they are automatically collected as downloadable artifacts.
     - Emit `PROGRESS: 0..100` lines on stdout for live dashboard progress.
     - Use `tasks > 1` for parallel fan-out (`TASK_INDEX` `0..TASK_COUNT-1` and `TASK_COUNT` are set automatically).
   - **Docker batch / AI job (`run_container` / `hosting-gpu run-container`):**
     Requires `capabilities.docker_gpu == true` when `use_gpu: true` (or `use_gpu: false` / `--cpu` for CPU containers).
     - Shared host caches are mounted automatically: `/cache/huggingface` (`HF_HOME`), `/datasets`, `/cache/pip` (`PIP_CACHE_DIR`).
     - Inputs land at `/work`, and outputs written to **`$OUT_DIR`** (`/outputs`) are uploaded automatically.
   - **Interactive GPU session (`start_session` / `hosting-gpu session`):**
     Long-lived **JupyterLab** (`jupyter`, port `8888`), **ComfyUI** (`comfy_ui`, port `8188`), **vLLM** (`vllm`, port `8000`), or **custom** container exposed safely through the coordinator reverse proxy.
     - Returns a clickable `session_url` (e.g. `http://<coordinator>/sessions/<task_id>/...`).
     - Persistent per-user storage is mounted at `/workspace` (keep checkpoints/notebooks there — owner pause gives a 60-second soft-reclaim countdown before stopping).
   - **Multi-node gang job (`run_distributed` / `hosting-gpu distributed`):**
     All-or-nothing gang scheduling across `nodes` distinct matching hosts (`1..64`). Injects `MASTER_ADDR`, `MASTER_PORT`, `WORLD_SIZE`, `NODE_RANK`, `RANK`, `LOCAL_WORLD_SIZE`, and `NCCL_SOCKET_IFNAME=tailscale0` on tailnet hosts.
   - **3D Engine renders (`render_blender`, `render_unreal`, `run_unity`):**
     Upload `.blend` (+ external textures/`python_script`), Unreal MRQ specs, or Unity GPU builds (`no_graphics: false` by default so GPU lightmaps & Unity Recorder use the GPU). Blender and UE5 support `encode_video: true` with `video_fps` (`1..240`, default `24`) and `video_crf` (`0` lossless – `51`, default `18`).

3. **Monitor & collect results:**
   - Poll/wait: `get_job` (or pass `wait: true` / `--wait` when launching short jobs).
   - Inspect failures or output: `get_task_logs` / `hosting-gpu logs <task_id>`.
   - Fetch outputs locally: `download_outputs` / `hosting-gpu download <job_id> <out_dir>` (or pass `download_to` / `--out-dir`).
   - Stop a running session or job when done: `cancel_job` / `hosting-gpu cancel <job_id>`.

## Coordinator Resolution Order

Both the MCP server and CLI resolve the coordinator URL in this order:
1. `--coordinator <URL>` (CLI)
2. `HOSTING_GPU_URL` environment variable
3. `~/.config/hosting-gpu/coordinator-url`
4. `http://127.0.0.1:7420` (default)
