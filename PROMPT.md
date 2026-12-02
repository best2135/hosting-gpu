# hosting-gpu build prompt

## Goal

Build an internal render farm for a small group of friends. Anyone in the group can register a machine as a host and offer its GPU, CPU, RAM and disk. Anyone in the group can submit Blender, Unity or Unreal Engine 5 work to those hosts and get the output back. A web dashboard shows every host's live hardware state and every job's progress. Load is low, maybe 10 hosts and a handful of jobs at once, so pick simple parts over scalable ones.

## What the system is

The product is a job system with a dashboard on top. Build it as three parts.

1. `coordinator`. One Rust service (tokio, axum, sqlx on SQLite). It holds the host registry, the job queue, the scheduler and the HTTP and WebSocket API. It serves the built web app.
2. `agent`. One Rust binary that runs on each host. It reports hardware specs and live telemetry, pulls job assets, runs the engine headless, streams logs and progress, and uploads output.
3. `web`. A React dashboard that talks only to the coordinator.

Define the data shape before any logic. Write the Rust types for `Host`, `HostSpec`, `Telemetry`, `Job`, `Task` (one chunk of a job, such as a frame range), `Artifact` and `User`, and the job state machine (queued, assigned, running, succeeded, failed, cancelled, plus requeue on agent loss). Generate the TypeScript types for `web` from the Rust types with `ts-rs` or `specta`, so the API contract has one source.

## Engine integration

Each engine gets one adapter in the agent behind a single Rust trait. Start with Blender and finish it before the others.

- Blender. Run `blender -b scene.blend --disable-autoexec -o ... -f N` or `-s/-e` per task. Split animations into frame-range tasks across hosts. Parse progress from stdout. Pick Cycles device (OPTIX, CUDA, HIP, METAL) from what the host reports. Ship a small Blender add-on that packs the scene (File, External Data, Pack Resources) and submits it to the coordinator.
- Unreal Engine 5. Run Movie Render Queue from the command line (`UnrealEditor-Cmd` with `-game -MoviePipelineConfig=...`) on hosts that have the matching engine version installed. Record installed engine versions in `HostSpec` and schedule only onto matching hosts.
- Unity. Run `Unity -batchmode -quit -executeMethod ...` for builds and lightmap bakes, again matched on installed editor version.

Before writing the scheduler, read how Flamenco (Blender's own open source render farm manager, written in Go) splits jobs, assigns tasks and handles worker loss. Report what to copy and what to skip. Do not adopt Go. The backend stays Rust.

## Hardware data

Every host reports full specs at registration and telemetry every second while connected.

- GPU through NVML (`nvml-wrapper` crate) for NVIDIA. Model, VRAM total and used, utilization, temperature, power draw, clocks, driver and CUDA version. Add AMD through ROCm SMI only if someone in the group has an AMD card.
- CPU, RAM, disk, OS and network through the `sysinfo` crate.
- Installed engines and their versions.

Stream telemetry from agent to coordinator over one WebSocket per agent, and from coordinator to browsers over one WebSocket or SSE stream. Keep a short rolling window in memory for live charts and store one-minute rollups in SQLite for history.

## Networking and identity

Use Tailscale. Every host and user joins one tailnet. The coordinator listens only on its tailnet address. Identify the caller of each request with the Tailscale LocalAPI `whois` on the remote address, so there is no separate login system. Agent machines stay owned by their user and are never tagged, because Tailscale reports every tagged node as the shared user `tagged-devices` and the coordinator refuses tagged peers. Write ACLs by user to limit who can reach the coordinator's port. Only the coordinator itself may carry a tag (`tag:coordinator`).

Move scene files and outputs as content-addressed blobs (hash the file, skip the upload if the coordinator has it). Agents pull inputs from and push outputs to the coordinator over the tailnet.

## Safety

A `.blend` file can carry Python that runs on open, and Unity and Unreal projects run arbitrary code at build time. A host runs a friend's code on its own machine. Run every job as an unprivileged user inside a container (Docker or Podman with GPU passthrough through the NVIDIA Container Toolkit) with only the job directory mounted. Each host owner sets limits in the agent config (max VRAM share, allowed hours, which engines) and can pause the agent from the dashboard or a tray command at any time.

## UI

- shadcn/ui on its Base UI variant, Tailwind CSS v4, Inter, lucide-react.
- UI SDK (`@ui-sdk/react` and `@ui-sdk/core` from github.com/vercel-labs/ui) for any primitive shadcn does not have, such as a host picker with typeahead or a drag-to-reorder job queue. Install its agent skill with `npx skills@latest add vercel-labs/ui --skill ui-sdk` and follow it.
- Skullet (skullet.lochie.me) for every loading skeleton. A skeleton must match the layout of the content it stands in for.
- One chart library for all charts. Prototype evilcharts against plain shadcn charts (Recharts) on the live telemetry view and keep the one that renders a 60-point stream per host at 1 Hz without dropped frames.
- Take ideas for transitions and micro-interactions from transitions.dev and bencho.dev, but add a dependency only when it replaces code you would otherwise write. Do not mix several component libraries for the same job.

Screens, in build order:

1. Hosts. A grid of host cards with GPU model, VRAM bar, utilization sparkline, temperature, status (idle, busy, paused, offline) and owner. Clicking a card opens full specs and history charts.
2. Jobs. Queue and history with per-task progress, live log tail, cancel and retry.
3. Submit. Drop a packed `.blend` (or pick an engine project), pick frame range, device and target hosts or "any".
4. Job detail. Frame thumbnails as they finish, per-host timing, download all output.

Dark mode first, light mode supported. Every screen has a designed empty state, loading state and error state.

## Build order

Each step ends in a check that runs on real hardware.

1. Agent reports specs and telemetry. Check against `nvidia-smi` and `htop` on the same machine.
2. Hosts screen shows two real machines on the tailnet live.
3. One Blender frame renders end to end. Check by rendering the same frame locally and diffing the images.
4. An animation splits across two hosts. Kill one agent mid-job and confirm its tasks requeue and finish on the other host.
5. Blender add-on submits a job.
6. UE5 Movie Render Queue, then Unity batchmode.

## Verification

- Hardware numbers match `nvidia-smi` and `sysinfo` readings taken on the host at the same moment.
- Benchmark each host once with Blender Open Data (`benchmark-launcher-cli`) and show the score on its card. Compare the score with the published results for that GPU to catch a misreported or throttled card.
- Rendered output matches a local render of the same scene and frame.
- A job survives agent restart, coordinator restart and a dropped tailnet connection, and never renders a task twice into the final output.
- Each screen is checked in a real browser at desktop and phone width, with screenshots saved as evidence.

## How to decide

Prototype any choice an experiment can settle, such as the chart library, WebSocket versus SSE, or the chunk size for frame splitting, and recommend the option based on what you observed. Ask me only about product choices no experiment settles.

## Product decisions

1. The owner gets the GPU back instantly. Pausing a host kills its running task and requeues it. Tasks are small frame ranges, so the lost work is a few frames.
2. One task per GPU at a time. A task owns the whole GPU, so VRAM never runs out because of another job.
3. Everyone in the group sees job metadata (who, which engine, progress, host). Only the submitter sees and downloads scene files and renders in the dashboard. A host owner can still read files on their own disk, so this is a courtesy, not a security boundary.
4. UE5 scope is Movie Render Queue only. Distributed shader and lighting builds are out of scope.
