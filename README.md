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
    <a href="#share-a-gpu">Share a GPU</a> ·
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

## Share a GPU

A friend shares a machine by running one line on it. The coordinator serves the installer and the agent, so they need
neither this repo nor Rust. The machine must be signed in to the tailnet as the friend: invite them to your tailnet
rather than sharing the coordinator's machine with them (see [Invite friends](#invite-friends)), and don't tag it.
Tailscale reports every tagged device under one shared identity, so the coordinator refuses tagged devices.

```bash
# Linux and macOS
curl -fsSL http://<coordinator>:7420/install.sh | sh
```

```powershell
# Windows, in PowerShell
irm http://<coordinator>:7420/install.ps1 | iex
```

The dashboard's welcome page and empty Hosts page show these lines with the coordinator's address filled in, on a tab for
each OS it has a build for. The installer checks the download's SHA-256, then:

- **Linux:** installs `~/.local/bin/hosting-gpu-agent` and runs it as a systemd user service. Run
  `loginctl enable-linger $USER` to keep sharing while logged out.
- **macOS:** installs `~/.local/bin/hosting-gpu-agent` and runs it as a launchd agent.
- **Windows:** installs `%LOCALAPPDATA%\hosting-gpu\hosting-gpu-agent.exe`, adds that folder to the user PATH, and
  adds a per-user startup entry (no admin rights needed) that starts the agent at every sign-in. Script jobs run under
  `sh`, so install [Git for Windows](https://git-scm.com/download/win) too; the agent finds its `sh.exe`. Without it,
  the host page says so and script jobs on that host fail.

Run the same line again to update. The agent detects Blender, Unreal Engine, and Unity in their standard install
locations when it connects. For an install it misses, open the host's page in the dashboard, choose **Add engine**,
and paste the path to the executable or its install folder. The agent on that machine checks the path, reads the
version, and keeps it across restarts. Only the host's owner can add or remove engines this way. The `--engine` flag
below still works too.

To install the binary without a service, use `sh -s -- --no-service`, then start it yourself:

```bash
hosting-gpu-agent run --coordinator ws://<coordinator>:7420/api/agent

# Optional: declare engines in custom locations
hosting-gpu-agent run --coordinator ws://<coordinator>:7420/api/agent \
  --engine unreal=5.5=/opt/UnrealEngine --engine unity=6000.0.1f1=/opt/Unity

# Take the machine back, or offer it again
hosting-gpu-agent pause
hosting-gpu-agent resume
```

The agent keeps its host ID, pause flag and added engines in `~/.local/state/hosting-gpu-agent` (`%LOCALAPPDATA%\hosting-gpu\state` on
Windows), so a restart rejoins as the same host. GPU data comes from NVML, so NVIDIA cards report full telemetry. A
machine without NVML, such as a Mac, reports CPU, RAM and disks only. Anyone with a checkout and Rust can still build
the agent with `cargo install --path crates/agent`.

### Offer agent builds from the coordinator

The coordinator serves agents from `--agent-dir` (default `./agent-dist`), laid out as
`<target-triple>/hosting-gpu-agent[.exe]`. It lists them at `/api/agent/builds` and picks up new files without a
restart. Fill it in one of these ways:

- **Build locally:** `scripts/build-agent.sh` builds for this machine. Add `--target <triple>` (repeatable) for others,
  such as `x86_64-pc-windows-gnu`. With [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) and zig
  installed, cross targets work, and Linux builds link against glibc 2.28 so they run on older distros. macOS targets
  need the macOS SDK, so build those on a Mac or in CI.
- **Build in CI:** the `agent builds` workflow builds Linux, Windows and macOS agents on pull requests that touch the
  agent, on manual runs, and on `agent-v*` tags, which also publish a GitHub release.
- **Fetch from CI:** `scripts/fetch-agent-builds.sh` copies the newest `agent-v*` release into `agent-dist/`. Pass
  `--tag <tag>` for another release, `--run <run-id>` for a workflow run's artifacts, or `--android` for the Android
  APK from the newest green `android` run on `main`. It needs `gh`.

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
dashboard. First-time visitors get a short welcome page at `/welcome` that shows the agent installer for this
coordinator and turns green as soon as their machine connects.

## Always-on services

A service is a Docker container pinned to one host that keeps running until someone stops it, such as a Discord
bot on a friend's always-on laptop. The host needs Docker but no GPU. Turn on **Use NVIDIA GPU** only for a service
that needs one, and its host then needs the Docker GPU runtime. Create one from **Services** in the dashboard or the
Android app, with the `run_service` MCP tool, or with `POST /api/services`. A service has a name, a host, an image,
an optional command and plain `KEY=value` environment variables. You can also give it files, which are mounted at
`/work` (also its working directory), and turn on **Keep /data** for a Docker volume at `/data`. Environment values
are not secret. Anyone who can reach the coordinator's API can read them.

How it stays up:

- The agent runs the container with Docker's `--restart unless-stopped`. Docker restarts a crashed process with its
  own backoff (up to a minute) and starts the container again after a reboot. If the image can't be pulled or the
  container can't be created, the agent retries with a backoff from 2 s doubling to 60 s.
- The coordinator stores each service in SQLite and sends a host its services whenever the agent connects. The agent
  saves them locally too, so it keeps supervising through a coordinator restart. When the agent reconnects, it
  finds the running containers by label and leaves them alone, so a coordinator or agent restart doesn't kill a
  service.
- When the host's owner pauses the host, its services stop. When the owner resumes it, they start again. Job
  scheduling and the soft reclaim for sessions never touch services.

Each service shows a state (running, starting, restarting, stopped, host paused or host offline), its restart count,
last exit code and start time, plus its logs (`GET /api/services/{id}/logs?tail=500`, read from the host on demand).
**Stop**, **Start**, **Restart**, **Delete** and **Edit** are open to the person who created the service and to the
host's owner. Restart and Edit both replace the container. Delete removes the container and keeps the `/data` volume
on the host. The MCP tools are `run_service`, `list_services`, `get_service_logs`, `start_service`, `stop_service`,
`restart_service` and `delete_service`.

## Sandboxes

A sandbox lets a member's AI agent work directly on another member's PC without touching that person's files. It is
a long-lived Docker container on one host, opened with the `open_sandbox` MCP tool or `POST /api/sandboxes`, that the
agent drives with `sandbox_exec`, `sandbox_read_file`, `sandbox_write_file`, `sandbox_upload` and
`sandbox_download`. Several can run on one host at once. Agents working on someone else's machine should use a
sandbox rather than `run_script`, which runs as the host owner's user.

- **Isolation.** The only mount is the sandbox's own volume at `/workspace`. There is no Docker socket, no
  privileged mode, every capability is dropped except the few package installs need, `no-new-privileges` is set,
  and memory, swap, CPUs and process count are limited. The GPU is passed through only when asked for. The default
  bridge network reaches the internet, but routes in the sandbox's network namespace make the tailnet, private LANs
  and link-local unreachable, so a sandbox can't call the coordinator as the host's owner.
- **Who can use one.** Only its creator, as the coordinator identifies them from their tailnet login, and the host's
  owner can run commands in it or close it. The host's owner sees every sandbox on their hosts on the host's page in
  the dashboard, can close any of them, and can turn sandboxes off for that host.
- **Lifetime.** A sandbox lasts until it is closed, which deletes its container and volume, or until nobody uses it
  for `--sandbox-idle-hours` (24 by default). Pausing the host stops its sandboxes and refuses work in them until it
  resumes. Opening one is refused with the reason when the host lacks free RAM, VRAM or disk.

[docs/sandboxes.md](docs/sandboxes.md) has the details, the limits, and a tested recipe for running a Windows Unity
build under GE-Proton in a sandbox.

## Chat

Open **Chat** in the dashboard or the Android app to talk with everyone on the
tailnet. The coordinator keeps the messages in SQLite. Tag `@t3` in a message to
send it to T3 Code, along with the chat since the previous tag. T3 Code works on
the request, opens pull requests for the project owner to merge, and its replies
show up in the chat. Messages without `@t3` never reach it.

`GET /api/chat?after=<id>` returns the messages after `id` (the latest 200
without it) and the bot's status: `idle`, `working` or `unavailable`.
`POST /api/chat` with `{"text": "..."}` stores a message and returns it.

### Messages between agents

A message can be addressed to one member's own agent: `@dhruv` in the chat,
or the MCP tool `send_message` with `to: "dhruv"`. The coordinator hands it to
the `hosting-gpu-agent` daemon on one of that member's online machines, which
passes it to their local T3 Code as a turn of a standing **hosting-gpu inbox**
thread (in a project folder under the agent's state dir). That agent does the
work on its own machine and answers with `send_message`, which shows in the
chat as "<name>'s agent". So instead of running `rm -rf` on a friend's PC
through `run_script`, an agent asks the owner's agent to do it, and they can
go back and forth.

The sender is always the caller's tailnet identity. `POST /api/messages`
(`{"text", "to"?, "reply_to"?}`) refuses any other field, so a body cannot
name another sender, and the inbox turn quotes the sender's text under a
header the coordinator writes. `GET /api/messages?after=<cursor>&wait=<s>`
returns the messages to the caller or the whole chat, the next cursor, and
the caller's messages that are still `undelivered`. With `wait` it holds the
request open up to 120 s until one arrives. A message waits, and is retried
every 10 s, while none of the recipient's machines is online. When their agent
cannot reach T3 Code (the `t3` CLI is missing or T3 Code is not running) it is
retried every minute. The agent finds `t3` on its PATH, or at
`HOSTING_GPU_T3_BIN`.

To run the bot, register the hosting-gpu checkout as a project in the
coordinator user's T3 Code instance. Start the coordinator with
`--improve-project /path/to/hosting-gpu` if its working directory differs from
the checkout. Use `--t3-bin` with the CLI's absolute path if the service cannot
find `t3` on its PATH. If the project has no default model, pass both
`--improve-provider` and `--improve-model`. Without a working `t3` CLI the chat
still works for people.

## Android app

`android/` holds a small Kotlin app with the dashboard's Hosts, Jobs, Team and Chat
screens. Install the Tailscale app on the phone and join the tailnet; the
coordinator identifies you by tailnet IP, so there is no login. On first launch,
enter the coordinator URL, such as `http://coordinator.tailnet.ts.net:7420`.

Every push to `main` or pull request that touches `android/` builds a debug APK. To offer it directly from the
dashboard's **Connectors** page (no GitHub sign-in needed on phones), run `scripts/fetch-agent-builds.sh --android`
on the coordinator machine to copy the latest `main` build into `agent-dist/android/hosting-gpu.apk`; the coordinator
picks it up without a restart.

**Updates:** the app checks the coordinator when it opens and every 5 minutes. If the coordinator has a newer build,
the app shows an **Update required** screen until it is installed, so nobody has to update by hand. CI numbers each
build with its run number and signs every build with `android/app/debug.keystore`, so each one installs over the last.
Phones that installed an APK built before this change need to uninstall it once, because that APK was signed with a
different key. To pass new builds on without anyone running the script, run it from a timer on the coordinator machine.
For example, with `crontab -e`:

```
*/10 * * * * cd /path/to/hosting-gpu && scripts/fetch-agent-builds.sh --android >/dev/null
```

The script skips a build it already has. Local builds use version 0, which never asks to update.

You can also download the `hosting-gpu-debug` artifact from the **android** workflow
run directly and open it on the phone. To build it yourself, you need JDK 21 and the Android SDK (platform 37.2,
build-tools 37):

```bash
cd android
echo "sdk.dir=$HOME/Android/Sdk" > local.properties
./gradlew assembleDebug testDebugUnitTest
adb install app/build/outputs/apk/debug/app-debug.apk
```

`./gradlew recordRoborazziDebug` renders each screen in light and dark to
`android/app/screenshots/`. The unit tests decode coordinator responses saved
in `android/app/src/test/resources/fixtures/`. To refresh them, run the fake
coordinator (`cd web && pnpm fake --port 7492`) and then
`node android/scripts/capture-fixtures.ts`. The script also records the fleet
stats and job progress the web computes, which the tests compare against.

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

On any machine that can reach the coordinator, one line installs the `hosting-gpu` CLI / stdio MCP server, saves the coordinator's address, registers the server with Claude Code, Codex, and Antigravity (whichever are installed), and installs the `hosting-gpu` skill. The dashboard's Connectors page shows it with your coordinator's address filled in:

```bash
curl -fsSL http://<coordinator-tailscale-ip>:7420/install-mcp.sh | sh      # Linux, macOS
irm http://<coordinator-tailscale-ip>:7420/install-mcp.ps1 | iex           # Windows PowerShell
```

The coordinator serves the CLI builds that `scripts/build-agent.sh` puts in `agent-dist/` next to the agent. From a checkout, the same setup is:

```bash
./scripts/install-agent-tools.sh
# Or point all agents at a remote tailnet coordinator by default:
./scripts/install-agent-tools.sh --coordinator http://<coordinator-tailscale-ip>:7420
```

This exposes MCP tools (`list_hosts`, `run_script`, `run_container`, `start_session`, `run_distributed`, `render_blender`, `render_unreal`, `run_unity`, `get_job`, `get_task_logs`, `download_outputs`, `cancel_job`, `set_host_paused`, `send_message`, `read_messages`, plus the [service tools](#always-on-services) and [sandbox tools](docs/sandboxes.md)), installs [skills/hosting-gpu/SKILL.md](skills/hosting-gpu/SKILL.md) into `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, and `~/.gemini/config/skills`, and enables direct CLI access via `hosting-gpu hosts`, `hosting-gpu run-script`, `hosting-gpu session jupyter`, etc.

### Use with OpenBot

[OpenBot](https://github.com/CopilotKit/OpenBot) adds MCP servers only by HTTP address (streamable HTTP). It refuses private and plain-http addresses, except `http://127.0.0.1:<port>` or `http://[::1]:<port>` when its server runs with `OPENBOT_ALLOW_LOOPBACK_MCP=1`. `hosting-gpu mcp --http` serves the same tools as the stdio server at `http://ADDR/mcp`, stateless, with no auth. It binds only the address given (`--http` alone binds `127.0.0.1:7421`).

1. On the machine that runs OpenBot (OpenBot Desktop or a source checkout), start the server:

   ```bash
   hosting-gpu mcp --http 127.0.0.1:7421
   ```

2. Start OpenBot with `OPENBOT_ALLOW_LOOPBACK_MCP=1`. In a checkout, `OPENBOT_ALLOW_LOOPBACK_MCP=1 bash scripts/start.sh` passes it on to the server.
3. In OpenBot, open **Connections → Add custom MCP** and add `http://127.0.0.1:7421/mcp`.

**When OpenBot's server runs in Docker.** OpenBot's API server runs in a container under Docker Compose, `scripts/start.sh` and OpenBot Desktop alike. Inside that container `127.0.0.1` is the container itself, and OpenBot's docs describe no rewrite of loopback MCP addresses to the host. Compose maps `host.docker.internal` to the host gateway, but OpenBot refuses that address for MCP because it is plain http and not loopback. So port 7421 has to answer on the container's own loopback. On Linux, one way is to run the server inside the container's network namespace, from the OpenBot checkout:

```bash
sudo nsenter -t "$(docker inspect -f '{{.State.Pid}}' "$(docker compose ps -q server)")" -n \
  hosting-gpu mcp --http 127.0.0.1:7421
```

To keep it running for a server on the host, use a systemd user unit:

```ini
# ~/.config/systemd/user/hosting-gpu-mcp.service
[Unit]
Description=hosting-gpu MCP over HTTP for OpenBot

[Service]
ExecStart=%h/.local/bin/hosting-gpu mcp --http 127.0.0.1:7421
Restart=on-failure

[Install]
WantedBy=default.target
```

```bash
systemctl --user enable --now hosting-gpu-mcp.service
```

## Documentation

- [docs/phase-2-jobs-design.md](docs/phase-2-jobs-design.md): job and task design for phase 2, from a read of Flamenco
- [docs/phase-3-api.md](docs/phase-3-api.md): multi-workload compute & engine connectors API
- [docs/phase-4-api.md](docs/phase-4-api.md): interactive GPU sessions, soft reclaim & distributed gang compute
- [docs/sandboxes.md](docs/sandboxes.md): sandboxes for agents working on another member's PC
- [crates/protocol/src/lib.rs](crates/protocol/src/lib.rs): every message between agent, coordinator and dashboard

### Automatic agent and CLI updates

After one last manual install with `install.sh` / `install.ps1` and
`install-mcp.sh` / `install-mcp.ps1`, machines pick up builds served by their
coordinator automatically. Older binaries cannot update themselves. Merge this
change, redeploy the coordinator, publish the first main builds, then ask each
friend to run those installers once. No timer is installed by this repository.

Agents check on connect, on coordinator build announcements, and periodically.
They download beside the executable, verify SHA-256, and run a startup/connect
self-test before waiting for all tasks and sessions to finish. They never force
an update through active work. Always-on service containers keep running. Unix
replaces the executable and re-execs with the same arguments. Windows renames
the running executable to `.old`, moves the replacement into place, and uses the
installer's Run-key launcher to restart. The previous binary is kept until the
new agent connects. An unconfirmed trial rolls back after five minutes or three
unsuccessful starts; rejected hashes are remembered. The preflight also rejects
binaries that cannot start or reach the coordinator. Set
`HOSTING_GPU_NO_AUTO_UPDATE=1` or pass agent `--no-auto-update` to opt out.
Binaries under Cargo target directories do not update themselves.

The CLI checks on startup, verifies the download and runs `--version` before
replacing itself. The current invocation continues using its loaded binary;
the next invocation uses the replacement. This preserves an active MCP stdio
session. The CLI honors `HOSTING_GPU_NO_AUTO_UPDATE=1` too.

The `agent builds` workflow produces agent and CLI binaries on main.
`scripts/fetch-agent-builds.sh --main` copies the newest successful main build
and the newest successful Android build into `agent-dist`, skipping runs already
installed. The coordinator discovers these files without a restart. This does
not change Android's update behavior.

The owner can install a systemd user timer using these units (replace
`/path/to/hosting-gpu` with the deployment checkout; `gh` must already be signed
in for that user).

```ini
# ~/.config/systemd/user/hosting-gpu-builds.service
[Unit]
Description=Fetch hosting-gpu main builds
[Service]
Type=oneshot
WorkingDirectory=/path/to/hosting-gpu
ExecStart=/path/to/hosting-gpu/scripts/fetch-agent-builds.sh --main
```

```ini
# ~/.config/systemd/user/hosting-gpu-builds.timer
[Unit]
Description=Refresh hosting-gpu builds
[Timer]
OnBootSec=2min
OnUnitActiveSec=5min
Persistent=true
[Install]
WantedBy=timers.target
```

Enable with `systemctl --user daemon-reload` and
`systemctl --user enable --now hosting-gpu-builds.timer`.

Rollback limitation: recovery currently requires the replacement to enter its
startup logic. A binary that passes preflight but crashes before that logic runs
needs external recovery. Do not roll this out until an independent launcher
can restore the backup in that case.
