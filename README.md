<div align="center">
  <img src="assets/icon.svg" alt="hosting-gpu logo" width="112" height="112">
  <h1>hosting-gpu</h1>

  <p>
    <img src="https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white" alt="Rust 2024">
    <img src="https://img.shields.io/badge/API-Axum%200.8-2E7D32" alt="Axum 0.8">
    <img src="https://img.shields.io/badge/DB-SQLite-003B57?logo=sqlite&logoColor=white" alt="SQLite">
    <img src="https://img.shields.io/badge/GPU-NVML-76B900?logo=nvidia&logoColor=white" alt="NVML">
    <img src="https://img.shields.io/badge/Network-Tailscale-242424?logo=tailscale&logoColor=white" alt="Tailscale">
    <img src="https://img.shields.io/badge/Web-React%2019-149ECA?logo=react&logoColor=white" alt="React 19">
    <img src="https://img.shields.io/badge/UI-shadcn%20%2B%20Base%20UI-18181B" alt="shadcn on Base UI">
    <img src="https://img.shields.io/badge/CSS-Tailwind%204-06B6D4?logo=tailwindcss&logoColor=white" alt="Tailwind CSS 4">
  </p>

  <p>
    <a href="#run-it-locally">Run locally</a> ·
    <a href="#add-a-host">Add a host</a> ·
    <a href="#develop-the-dashboard">Dashboard dev</a> ·
    <a href="#check-a-change">Checks</a> ·
    <a href="#documentation">Docs</a>
  </p>
</div>

hosting-gpu is a render farm for a group of friends. Each friend runs `hosting-gpu-agent` on a machine they want to
share. The agent reports the machine's GPUs, CPU, RAM, disks and installed engines once, then sends live telemetry
every second over a WebSocket to one `coordinator` (Axum, SQLite). The coordinator keeps a two-minute live window
and one-minute history per host, and serves a web dashboard to everyone on the tailnet. Identity comes from
`tailscale whois`, so there is no separate login, and only a host's owner can pause it.

Phase 1, which makes hosts visible, works today. Phase 2 adds render jobs for Blender, then Unreal Engine 5 Movie
Render Queue and Unity batchmode.

<table>
  <tr>
    <td><img src="docs/images/hosts-dark.png" alt="Hosts screen in dark mode with ten hosts" width="420"></td>
    <td><img src="docs/images/hosts-light.png" alt="Hosts screen in light mode with ten hosts" width="420"></td>
  </tr>
  <tr>
    <td align="center"><em>Hosts, dark</em></td>
    <td align="center"><em>Hosts, light</em></td>
  </tr>
  <tr>
    <td><img src="docs/images/jobs-dark.png" alt="Jobs list with a running Blender render and a JupyterLab session" width="420"></td>
    <td><img src="docs/images/job-detail.png" alt="Blender job detail with per-task status and a live log" width="420"></td>
  </tr>
  <tr>
    <td align="center"><em>Jobs</em></td>
    <td align="center"><em>Job detail</em></td>
  </tr>
  <tr>
    <td><img src="docs/images/new-job.png" alt="New job form with workload picker and dispatch summary" width="420"></td>
    <td align="center"><img src="docs/images/hosts-phone.png" alt="Hosts screen at phone width" width="200"></td>
  </tr>
  <tr>
    <td align="center"><em>New job</em></td>
    <td align="center"><em>Hosts at phone width</em></td>
  </tr>
</table>

<sub>Screenshots use the simulated hosts from `web/scripts/fake-coordinator.ts`.</sub>

## Run it locally

You need Rust (2024 edition), Node and pnpm, and Tailscale running on the coordinator machine.

1. Build the dashboard. The coordinator serves `web/dist`:

   ```bash
   cd web && pnpm install && pnpm build && cd ..
   ```

2. Start the coordinator. It listens on this machine's Tailscale IPv4 at port 7420 and stores data in
   `./hosting-gpu.db`:

   ```bash
   cargo run --release -p coordinator
   ```

3. Start an agent on the same machine:

   ```bash
   cargo run --release -p hosting-gpu-agent -- run \
     --coordinator "ws://$(tailscale ip -4):7420/api/agent"
   ```

4. Open `http://<coordinator tailscale ip>:7420` from any device on the tailnet.

To try it without Tailscale, listen on loopback and name the user for local callers:

```bash
cargo run -p coordinator -- --listen 127.0.0.1:7420 --dev-user you@example
cargo run -p hosting-gpu-agent -- run --coordinator ws://127.0.0.1:7420/api/agent
```

## Add a host

A friend joins from a machine signed in to the tailnet as themselves. Do not tag host machines. Tailscale reports
every tagged device under one shared identity, so the coordinator refuses tagged devices.

```bash
cargo install --path crates/agent
hosting-gpu-agent run --coordinator ws://<coordinator>:7420/api/agent

# Optional: declare engines that are not on PATH
hosting-gpu-agent run --coordinator ws://<coordinator>:7420/api/agent \
  --engine unreal=5.5=/opt/UnrealEngine --engine unity=6000.0.1f1=/opt/Unity

# Take the machine back, or offer it again
hosting-gpu-agent pause
hosting-gpu-agent resume
```

The agent keeps its host ID and pause flag in `~/.local/state/hosting-gpu-agent`, so a restart rejoins as the same
host. GPU data comes from NVML, so NVIDIA cards report full telemetry. A machine without NVML reports CPU, RAM and
disks only.

## Invite friends

There are no passwords or accounts to create. Tailscale is the sign-in: the coordinator asks Tailscale who each
connection belongs to, and that login is the person's identity on the dashboard.

To invite someone, open the Team page and press Invite a friend. It shows the dashboard link and the steps. How you give
them access in the Tailscale admin console depends on what they will do:

- **Only use GPUs:** share the coordinator's machine with them from Machines. They stay on their own tailnet and see
  only that one machine.
- **Also host a GPU:** invite them to your tailnet from Users. Tailscale quarantines a shared machine's users, so the
  coordinator cannot open connections back to their machine. Their host would take batch jobs, but its interactive
  sessions (JupyterLab, ComfyUI, vLLM) would fail with 502.

They install Tailscale, sign in with their own account, and open the link. The coordinator records them the first time it sees them, so they appear on the Team page
with any hosts they add and jobs they run.

A device Tailscale cannot tie to a person sees a "Join the tailnet" screen with the same steps instead of the
dashboard. First-time visitors get a short welcome page at `/welcome` that shows the agent commands for this
coordinator and turns green as soon as their machine connects.

## Develop the dashboard

```bash
cd web
pnpm fake --port 7433    # 10 simulated hosts, no Rust needed
COORDINATOR_URL=http://127.0.0.1:7433 pnpm dev
```

The TypeScript wire types in `web/src/gen/` are generated from `crates/protocol`. Never edit them by hand.
Regenerate them after changing a protocol type:

```bash
cargo test -p protocol
```

## Check a change

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd web && pnpm lint && pnpm build
```

## Use with AI Agents (Claude Code, Codex, Antigravity)

Install the `hosting-gpu` CLI / stdio MCP server (`~/.local/bin/hosting-gpu`), the cross-agent `hosting-gpu` skill, and global MCP registrations for Claude Code, Codex, and Antigravity with one script:

```bash
./scripts/install-agent-tools.sh
# Or point all agents at a remote tailnet coordinator by default:
./scripts/install-agent-tools.sh --coordinator http://100.65.213.80:7420
```

This exposes MCP tools (`list_hosts`, `run_script`, `run_container`, `start_session`, `run_distributed`, `render_blender`, `render_unreal`, `run_unity`, `get_job`, `get_task_logs`, `download_outputs`, `cancel_job`, `set_host_paused`), installs [skills/hosting-gpu/SKILL.md](skills/hosting-gpu/SKILL.md) into `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, and `~/.gemini/config/skills`, and enables direct CLI access via `hosting-gpu hosts`, `hosting-gpu run-script`, `hosting-gpu session jupyter`, etc.

## Documentation

- [docs/phase-2-jobs-design.md](docs/phase-2-jobs-design.md): job and task design for phase 2, from a read of Flamenco
- [docs/phase-3-api.md](docs/phase-3-api.md): multi-workload compute & engine connectors API
- [docs/phase-4-api.md](docs/phase-4-api.md): interactive GPU sessions, soft reclaim & distributed gang compute
- [crates/protocol/src/lib.rs](crates/protocol/src/lib.rs): every message between agent, coordinator and dashboard
