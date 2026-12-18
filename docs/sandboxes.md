# Agent sandboxes

A sandbox is a long-lived Docker container on one member's host that another member's AI agent works in. The agent
gets a root shell in a Linux container, a persistent `/workspace` volume, the internet and, if it asks, the GPU. It
gets none of the host's files, its Docker daemon, its LAN or the tailnet. Several sandboxes, from the same member or
from different ones, can run on one host at once.

Use a sandbox instead of `run_script` whenever the host isn't yours. `run_script` runs as the host owner's user, in
their home folder.

## Lifecycle

| MCP tool | REST | Who |
| --- | --- | --- |
| `open_sandbox(host, name?, image?, gpu?, memory_gb?, cpus?)` | `POST /api/sandboxes` | any member |
| `list_sandboxes` | `GET /api/sandboxes` | everyone sees their own; a host's owner also sees every sandbox on their hosts |
| `close_sandbox(sandbox_id)` | `DELETE /api/sandboxes/{id}` | the creator or the host's owner |
| — (dashboard switch) | `PUT /api/hosts/{id}/sandboxes {"enabled": bool}` | the host's owner |

The defaults are `ubuntu:24.04`, 8 GiB of memory and 4 CPUs, with no GPU. Opening a sandbox is refused with `409` and
a reason when any of these fail:

- the host is offline or paused, or its owner has turned sandboxes off for it;
- the host has no Docker, or the request asks for a GPU and the host has no `docker_gpu`;
- free RAM is less than the memory limit, or the memory limits of the sandboxes already on the host plus this one
  exceed its total RAM;
- the agent's disk has less than 20 GiB free;
- the request asks for a GPU and no GPU has at least 2 GiB of VRAM free.

The creator is the caller's tailnet login, as the coordinator's `whois` identifies it. The request body has no owner
field, and the coordinator ignores one if a client sends it.

A sandbox lasts until it is closed or until nobody has used it for `--sandbox-idle-hours`
(`HOSTING_GPU_SANDBOX_IDLE_HOURS`, 24 by default). The coordinator checks every minute. Closing a sandbox deletes its
container and volume, so download results first. If the host is offline when a sandbox is closed or reclaimed, the
coordinator removes it from its list straight away (`removed_now: false`). On the host's next connection, the
coordinator sends the host the list of sandboxes it should still have, and the agent deletes the rest.

When the owner pauses the host, the agent stops every sandbox container and refuses all work except closing. When
the owner resumes, the next command starts the container again with its volume intact.

## Working in a sandbox

Every command goes through `POST /api/sandboxes/{id}/op` with a body tagged by `op`. Only the creator and the host's
owner may send one. Anyone else gets `403`, and nothing reaches the host.

| MCP tool | `op` | Notes |
| --- | --- | --- |
| `sandbox_exec(sandbox_id, command, timeout_secs?, workdir?)` | `exec` | Runs `sh -c` as root in `workdir` (relative paths are under `/workspace`). Returns `exit_code`, `stdout` and `stderr`, each capped to its last 96 KiB, plus a `truncated` note when anything was cut. Timeout is 600 s by default and 3600 s at most. On timeout the whole process group is killed and `exit_code` is `null`. |
| `sandbox_exec(..., background: true)` | `exec` | Starts the command detached and returns a `job_id` straight away. Output and the exit code go to `/tmp/.hosting-gpu/jobs/<job_id>/` in the container. |
| `sandbox_job_output(sandbox_id, job_id, tail_bytes?)` | `job_output` | `running`, `exit_code` and the last part of the combined output. |
| `sandbox_write_file` / `sandbox_read_file` | `upload` / `download` | Text files, through the same path as below. |
| `sandbox_upload(sandbox_id, local_path, dest_dir)` | `upload` | Packs a local file or folder as a tar file (symlinks are stored as links, not followed), puts it in the coordinator's blob store and has the agent `docker cp` it in. |
| `sandbox_download(sandbox_id, path, local_dir)` | `download` | The agent `docker cp`s the path out as a tar file, up to 8 GiB, and uploads it as a blob. The CLI unpacks only regular files and folders, and skips links and anything that would land outside `local_dir`. |

Replies have to fit the coordinator's 256 KiB WebSocket message cap, so the agent trims output further when needed
and adds a note saying so.

The coordinator returns these errors:

- `404`: no such sandbox.
- `403`: the caller is neither the creator nor the host's owner.
- `400`: a bad request.
- `409`: the host is offline, paused or has sandboxes turned off.
- `502`: the agent or Docker refused the request.
- `504`: the agent didn't answer in time.

## Isolation

The agent creates every sandbox container with a fixed set of options. Requests can choose only the image, memory,
CPUs and whether to add the GPU:

- **No host mounts.** A named volume (`hosting-gpu-sandbox-<id>`) at `/workspace` is the only mount. There are no
  bind mounts and no Docker socket.
- **Not privileged.** `--cap-drop ALL`, with only CHOWN, DAC_OVERRIDE, FOWNER, FSETID, SETUID, SETGID and KILL added
  back so package managers work. `--security-opt no-new-privileges`.
- **Limits.** `--memory` equals `--memory-swap`. The container also gets `--cpus`, `--pids-limit 4096`,
  `--shm-size 1g` and `--restart no`.
- **GPU only on request.** `--gpus all` and `NVIDIA_DRIVER_CAPABILITIES=all` are added only for `gpu: true`.
- **Network.** The container is on Docker's default bridge network, with public DNS servers. After it starts, a
  `busybox:1.37` helper joins its network namespace with `NET_ADMIN` and adds `unreachable` routes for 100.64.0.0/10
  (the tailnet), 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and 169.254.0.0/16. Without these, Docker's NAT would let
  the sandbox reach the coordinator, and the coordinator would treat it as the host's owner. The sandbox itself has
  no `NET_ADMIN`, so it can't remove the routes. They are added again every time the container starts.

### Runtime checks on omarchy (RTX 4070 Ti SUPER, Docker 29, nvidia runtime)

These checks ran against a temporary coordinator and a real agent:

- Two sandboxes opened in parallel in 0.88 s. Sandbox B couldn't see a file in sandbox A's `/workspace`, and
  `sandbox_read_file` on that path failed.
- Inside a sandbox, the owner's home directory and `/var/run/docker.sock` were absent. `/proc/self/mountinfo` listed only the
  overlay root, the volume at `/workspace`, and Docker's `hostname`, `hosts` and `resolv.conf`. `CapEff` was
  `00000000000000fb` and `NoNewPrivs` was `1`.
- `docker inspect` showed `Privileged=false`, `CapDrop=[ALL]`, `no-new-privileges`, no binds, `Memory=MemorySwap=8 GiB`,
  `NanoCpus=4e9` and `PidsLimit=4096`.
- The internet worked (`apt-get install` succeeded). The production coordinator at `100.x:7420` and the LAN router
  both gave "No route to host". `ip route del` inside the sandbox failed.
- A GPU sandbox ran `nvidia-smi`, and `vulkaninfo` listed the RTX 4070 Ti SUPER. A sandbox without `gpu: true` had no
  NVIDIA devices.
- A 64 GB request was refused with "8.5 GiB of RAM free…".
- Pausing the host stopped both containers, and commands then got `409`. After resuming, a command started the
  container again, the files were still there and the routes were back.
- After closing, `docker ps -a` and `docker volume ls` filtered on the sandbox label were empty.

The hub tests in `crates/coordinator/src/sandbox_tests.rs` cover authorization, because a second tailnet identity
can't be tested from loopback. They check that:

- the creator comes from the login, not the body;
- a third member can't exec or close, and their request never reaches the agent;
- the host's owner can list, exec and close;
- only the owner can turn sandboxes off;
- a close made while the host was offline is applied when it reconnects.

`crates/agent/src/sandboxes.rs` tests that the `docker run` arguments have no host paths, drop capabilities, and add
the GPU only when asked.

### Known limits

- **The host's own services.** The bridge subnet's on-link route (`172.17.0.0/16`) is more specific than the
  blocked 172.16.0.0/12, so the routes don't stop a sandbox from connecting to the bridge gateway `172.17.0.1`.
  That address reaches any service the host binds to `0.0.0.0`. On omarchy, the host's firewall dropped those
  connections: probes of four listening ports timed out. A host without such a firewall should bind its services to
  loopback or the tailnet address.
- **Disk.** The volume has no size limit. The 20 GiB free-disk check happens only at open.
- **Blobs.** Files pass through the coordinator's content-addressed blob store. Anyone who knows a blob's hash can
  fetch it, as with job inputs and outputs.
- **Root in the container.** This is ordinary Docker isolation, not a VM. A kernel or runtime escape bug would reach
  the host.
- **Old agents.** An agent from before this change doesn't understand sandbox messages. Requests to it time out with
  `504`.

## Windows games: GE-Proton on a virtual display

`docker/sandbox-games` builds an image with GE-Proton 11-16 (checked against its published sha512), Xvfb, the Vulkan
loader and the X11, GL and audio libraries games load. The host's owner builds it once:

```sh
docker build -t hosting-gpu/sandbox-games:ge-proton11-16 docker/sandbox-games
```

`run-windows-game Game.exe [args...]` starts Xvfb on `:99` (`SCREEN`, default `1920x1080x24`) and runs the game with
`proton run`. It doesn't use the Steam runtime. The Wine prefix is kept at `/workspace/.proton`, so only the first run
pays for setting it up.

### Tested recipe: a Unity 6 HDRP build

The test used AEON Institute, a Unity 6000.2.15f1 HDRP build of about 1.3 GB, with its lab QA video mode.

1. Open the sandbox:
   `open_sandbox(host: "omarchy", image: "hosting-gpu/sandbox-games:ge-proton11-16", gpu: true, memory_gb: 6, cpus: 8)`.
2. Upload the build: `sandbox_upload(local_path: ".../Build", dest_dir: "/workspace/game")`. This took 46 s.
3. Write `/workspace/launch.sh`:

   ```sh
   set -e
   rm -rf /workspace/run /workspace/frames; mkdir -p /workspace/run /workspace/frames
   cd /workspace/game/Build
   export LAB_QA_ROOM_TIMEOUT=3600 SCREEN=1280x720x24
   exec run-windows-game AEON_Institute.exe -no-level-relaunch \
     -labplay 'Z:\workspace\run' -labroom G6_03B_FoodAnalysisLab -labvideo \
     -labvariant s0-iodine-test -labstationname 'Bench foods tray' \
     -labvideoframes 'Z:\workspace\frames' \
     -screen-width 1280 -screen-height 720 -screen-fullscreen 0 \
     -logFile 'Z:\workspace\player.log' "$@"
   ```

4. Start it with `sandbox_exec(command: "sh /workspace/launch.sh", background: true)` and poll
   `sandbox_job_output`.

What was proven:

- The game ran to completion and exited 0.
- `player.log` shows the renderer was Direct3D 11 (level 11.1) on the NVIDIA GeForce RTX 4070 Ti SUPER, which means
  DXVK on the real GPU rather than a software renderer. Unity's D3D12 device filter also saw the NVIDIA adapter.
- The run produced 900 JPEG video frames (108 MB) in `/workspace/frames`, plus each QA step's PNG screenshots and JSON
  in `/workspace/run`. The log ends with `SUMMARY 1 of 1 checks pass (0 fail)`.
- The screenshots, downloaded with `sandbox_download`, show the fully rendered lab scene and its UI.

What wasn't tested:

- D3D12 rendering (vkd3d-proton), because Unity chose D3D11.
- Audio: there is no sound device, so ALSA logs errors that are harmless.
- Unreal builds.
- Anti-cheat or DRM-protected games.
- Frame rates.
- Any host other than omarchy.
