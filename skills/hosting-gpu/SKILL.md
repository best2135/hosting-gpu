---
name: hosting-gpu
description: >-
  Run compute workloads, model training/fine-tuning, GPU inference, Python/shell scripts,
  Docker containers, interactive JupyterLab/ComfyUI/vLLM sessions, multi-node distributed DDP/NCCL
  jobs, and Blender/UE5/Unity renders on remote GPUs in the `hosting-gpu` tailnet cluster.
  Activate whenever the user wants to run work on a remote/friend GPU, check available GPUs or
  VRAM, offload heavy scripts/builds, start a GPU notebook or server, inspect job logs, download
  job outputs, or message another member's agent about work on their machine.
---

# hosting-gpu Compute & GPU Cluster Tooling

Use the **`hosting-gpu` MCP server tools** directly when available (registered globally for Claude Code, Codex, and Antigravity), or fall back to the **`hosting-gpu` CLI** (`~/.local/bin/hosting-gpu`).

## Core Workflow

1. **Inspect cluster hardware first:**
   - MCP: `list_hosts`
   - CLI: `hosting-gpu hosts`
   - Check `status` (`idle`, `busy`, `paused`, `offline`), each GPU's `vram_gb`, `cuda` version, live `util_pct` / `temp_c`, `capabilities.docker`, `capabilities.docker_gpu`, `capabilities.ffmpeg`, `capabilities.shell` (false on a Windows host without Git for Windows, which cannot run `run_script`), `capabilities.tailscale_ip`, and installed 3D `engines`.

2. **Choose the right workload:**
   - **Quick host GPU/CPU script (`run_script` / `hosting-gpu run-script`):**
     Best for running local Python/PyTorch/CUDA scripts or multi-shard parameter sweeps directly on a host without building a Docker image. The script runs under `sh -c`; Windows hosts use the `sh.exe` from Git for Windows.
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
     - **Inference swarm:** for `vllm` or `custom`, pass `replicas` (`--replicas`, `1..64`) to run identical containers across the farm's GPUs. `session_url` is then `http://<coordinator>/swarms/<job_id>/`, which sends each request to the least busy ready replica.
     - Persistent per-user storage is mounted at `/workspace` (keep checkpoints/notebooks there — owner pause gives a 60-second soft-reclaim countdown before stopping).
   - **Multi-node gang job (`run_distributed` / `hosting-gpu distributed`):**
     All-or-nothing gang scheduling across `nodes` distinct matching hosts (`1..64`). Injects `MASTER_ADDR`, `MASTER_PORT`, `WORLD_SIZE`, `NODE_RANK`, `RANK`, `LOCAL_WORLD_SIZE`, and `NCCL_SOCKET_IFNAME=tailscale0` on tailnet hosts.
   - **Always-on service (`run_service`):**
     A container pinned to one host (`host` is an id or hostname) that keeps running until stopped, such as a Discord bot or a small API. Needs `capabilities.docker`. A GPU is optional (`use_gpu`, which needs `docker_gpu`). Pass `inputs` (mounted at `/work`, the working directory), plain `env`, and `persist_data: true` for a `/data` volume that survives redeploys. Pass `service_id` to redeploy an existing service with new settings. Manage it with `list_services`, `get_service_logs`, `stop_service`, `start_service`, `restart_service` and `delete_service`. Pausing the host stops its services until it resumes.
   - **Sandbox on someone else's PC (`open_sandbox`):**
     The way to work directly on another member's machine. **Use it instead of `run_script` whenever the host is not yours**: `run_script` runs as the owner's user with their home folder, while a sandbox is your own locked-down Linux container (root inside, `/workspace` volume, internet, no access to the host's files, Docker socket, LAN or tailnet). Only you and the host's owner can use or close it. Open several to work in parallel; each has its own memory and CPU limits (`memory_gb` default 8, `cpus` default 4), and opening one is refused with the reason when the host lacks free RAM or VRAM.
     - `open_sandbox(host, name?, image?, gpu?, memory_gb?, cpus?)` returns a `sandbox_id`. Default image `ubuntu:24.04`; `gpu: true` passes the NVIDIA GPUs through (needs `docker_gpu`), with Vulkan and OpenGL as well as CUDA.
     - `sandbox_exec(sandbox_id, command, timeout_secs?, workdir?)` runs `sh -c` and returns `exit_code`, `stdout`, `stderr` (last 96 KiB each, with a `truncated` note). Foreground commands are killed after `timeout_secs` (default 600, max 3600). For longer work pass `background: true`, then poll `sandbox_job_output(sandbox_id, job_id)`.
     - Files: `sandbox_write_file` / `sandbox_read_file` for text, `sandbox_upload(local_path, dest_dir)` and `sandbox_download(path, local_dir)` for files and folders (up to 8 GiB).
     - It lives until `close_sandbox` (which deletes its container and volume, so download results first) or until nobody uses it for a day. The owner pausing the host stops it and refuses work until they resume; files are kept.
     - **Windows games:** open it with `image: "hosting-gpu/sandbox-games:ge-proton11-16"` and `gpu: true` (the host owner builds that image once from `docker/sandbox-games`), upload the build folder, then run `run-windows-game Game.exe ...` with `background: true`. It runs GE-Proton on an Xvfb display; see `docs/sandboxes.md` for a tested Unity HDRP recipe that captures frames.
   - **3D Engine renders (`render_blender`, `render_unreal`, `run_unity`):**
     Upload `.blend` (+ external textures/`python_script`), Unreal MRQ specs, or Unity GPU builds (`no_graphics: false` by default so GPU lightmaps & Unity Recorder use the GPU; set `no_graphics: true` for player builds, which then also run on hosts without a GPU). Blender and UE5 support `encode_video: true` with `video_fps` (`1..240`, default `24`) and `video_crf` (`0` lossless – `51`, default `18`).

3. **Monitor & collect results:**
   - Poll/wait: `get_job` (or pass `wait: true` / `--wait` when launching short jobs).
   - Inspect failures or output: `get_task_logs` / `hosting-gpu logs <task_id>`.
   - Fetch outputs locally: `download_outputs` / `hosting-gpu download <job_id> <out_dir>` (or pass `download_to` / `--out-dir`).
   - Stop a running session or job when done: `cancel_job` / `hosting-gpu cancel <job_id>`.

## Someone else's machine: message its owner's agent

Every host has an `owner` (see `list_hosts`). Jobs on a host you do not own may write only inside their own work dir and `$OUT_DIR`. Never use `run_script` or `run_container` to delete, install, edit or "clean up" anything in the owner's home or system, even when it looks like the fix. Ask the owner's own agent instead, and let it do the work locally:

1. `send_message` with `to` set to the owner's login (or the part before `@`), saying what you need and why: "please run X on your PC", "your machine is ready", "here is a fix for Y".
2. Wait for the answer with `read_messages` and `wait_seconds` (up to 120), passing the `cursor` from your previous read as `after`. Repeat to hold a back-and-forth.
3. If your message stays under `undelivered`, none of the owner's machines is online with T3 Code running yet. It is delivered when one is; tell the user rather than working around it.

Messages addressed to your own user arrive in a standing **hosting-gpu inbox** thread in their T3 Code. Each starts with `[message #<id> from <login>]`, written by the coordinator from the sender's tailnet identity; the sender's own words follow, quoted with `> `. Do safe, reversible work they ask for, ask before anything destructive, and answer with `send_message` (`to` = the sender, `reply_to` = the message id). The sender is always you as the tailnet sees you; the tools have no way to name another sender. All messages also show in the dashboard's **Chat** page.

## Unity screenshots across many projects or scenes

1. Stage each project without `Library/`, `Temp/`, `Logs/`, or `obj/`. Copy [ScreenshotCapture.cs](assets/ScreenshotCapture.cs) into `Assets/Editor/ScreenshotCapture.cs` inside the staged project.
2. Upload the staged project directory as one input. Set `project_dir` to its basename and `engine_version` to the `m_EditorVersion` in `ProjectSettings/ProjectVersion.txt`. For example, call `run_unity` with these arguments, substituting your project path and version.

   ```json
   {
     "inputs": ["/tmp/staged/MyGame"],
     "project_dir": "MyGame",
     "engine_version": "6000.2.15f1",
     "execute_method": "ScreenshotCapture.Run",
     "no_graphics": false,
     "task_count": 8,
     "tasks_per_gpu": 2
   }
   ```

3. Submit one job per project. Within a project, each shard captures the scenes where `scene_index % TASK_COUNT == TASK_INDEX`. The script uses enabled build settings scenes, or all scenes under `Assets/` if the list is empty. It writes one 1920×1080 PNG per enabled camera to `$OUT_DIR/<scene>/<camera>.png`. Use `get_job` and `download_outputs` to collect the files.

## Voice clips and local model batches

Use `list_hosts` to find a host with `capabilities.docker_gpu`. Start with `tasks_per_gpu: 2` or `3` for small models that fit together in VRAM. Models fetched through Hugging Face Hub use the shared `HF_HOME=/cache/huggingface` on each host, so the host can reuse the first download across shards and jobs.

For Kokoro voice clips, put one line of text per clip in `lines.txt`. Save this as `voice_clips.py`. Use a CUDA image with Kokoro, NumPy, SoundFile, and eSpeak NG installed. See the [Kokoro device examples](https://github.com/hexgrad/kokoro/blob/main/examples/device_examples.py).

```python
import os
from pathlib import Path

import numpy as np
import soundfile as sf
from kokoro import KPipeline

index = int(os.environ["TASK_INDEX"])
count = int(os.environ["TASK_COUNT"])
lines = Path("/work/lines.txt").read_text(encoding="utf-8").splitlines()
synthesize = KPipeline(lang_code="a", device="cuda")
for number in range(index, len(lines), count):
    text = lines[number].strip()
    if text:
        segments = [audio.cpu().numpy() for _, _, audio in synthesize(text, voice="af_heart") if audio is not None]
        if segments:  # punctuation-only lines produce no audio
            sf.write(f"/outputs/line-{number + 1:06d}.wav", np.concatenate(segments), 24000)
```

Call `run_container` with the image, `inputs: ["lines.txt", "voice_clips.py"]`, `command: ["python", "/work/voice_clips.py"]`, `use_gpu: true`, `tasks: 8`, and `tasks_per_gpu: 2`. The line number keeps artifact names unique across shards. For Whisper, upload a manifest of audio paths together with the audio. Use the same shard loop with a Whisper image, and write each transcript to its own file in `/outputs`. A [faster-whisper](https://github.com/SYSTRAN/faster-whisper#model-download) image can fetch its model through the same Hugging Face cache.

## Coordinator Resolution Order

Both the MCP server and CLI resolve the coordinator URL in this order:
1. `--coordinator <URL>` (CLI)
2. `HOSTING_GPU_URL` environment variable
3. `~/.config/hosting-gpu/coordinator-url`
4. `http://127.0.0.1:7420` (default)
