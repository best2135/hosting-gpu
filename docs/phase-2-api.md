# Phase 2 API

The contract between `coordinator`, `hosting-gpu-agent` and `web` for render jobs. Wire types are in `crates/protocol/src/lib.rs` and `web/src/gen/`. Identity is the same as phase 1: Tailscale `whois`, with `--dev-user` for loopback.

## People

| Method and path | Body | Response |
|---|---|---|
| `GET /api/me` | | `Me`, the caller as Tailscale names them, with `profile_pic_url` when their identity provider has one |
| `GET /api/members` | | `Member[]`, everyone the coordinator has identified, most recently seen first. A caller is recorded the first time `whois` names them and refreshed at most once a minute |

## Engines run natively

The agent runs the host's own Blender binary (found on `PATH` or given with `--engine blender=<version>=<path>`). Docker is not used for Blender. It comes back with container jobs for AI work.

## Blobs

Every input and output file is a blob named by the lowercase hex SHA-256 of its bytes. The coordinator stores blobs under `<data-dir>/blobs/<first 2 hex>/<rest>`, writing to a temp file, checking the hash, then renaming into place.

| Method and path | Body | Response |
|---|---|---|
| `POST /api/blobs/missing` | `BlobList` | `BlobList` of the hashes the coordinator does not have |
| `PUT /api/blobs/{hash}` | raw bytes | `201` stored, `200` already present, `400` if the bytes do not hash to `{hash}` |
| `GET /api/blobs/{hash}?name=<file name>` | | the bytes. With `name`, `Content-Disposition: attachment` and a content type from the extension |

## Jobs

| Method and path | Body | Response |
|---|---|---|
| `POST /api/jobs` | `CreateJob` | `201` with `Job`. `400` with a plain text reason for a bad frame list, a `blend_file` not among the inputs, an unsafe `rel_path`, or an input blob that is missing |
| `GET /api/jobs` | | `Job[]`, newest first, last 7 days |
| `GET /api/jobs/{id}` | | `JobDetail` |
| `POST /api/jobs/{id}/cancel` | | `202`. `403` unless the caller submitted the job. `409` if the job already ended |
| `GET /api/jobs/{id}/outputs.zip` | | every artifact of the job, stored at its `rel_path` |
| `GET /api/tasks/{id}/log` | | `text/plain`, the full log of the task's latest attempt |

## Live events

`/api/events` sends `Snapshot { hosts, jobs }` first, then `JobUpserted`, `TaskUpserted` and `TaskLog` along with the phase 1 host events. `TaskLog` lines are batched about once a second per task.

## Agent protocol

1. The coordinator sends `AssignTask` to a host that is online, not paused, has Blender, and has a GPU with capacity for the job. By default each GPU runs one task. A job can set `tasks_per_gpu` to let its own tasks share a GPU. A host is `busy` while any of its GPUs runs a task.
2. The agent downloads missing input blobs into its cache (`~/.cache/hosting-gpu-agent/blobs`), builds a fresh work dir per attempt, and starts Blender with `CUDA_VISIBLE_DEVICES=<gpu_index>`. It sends `TaskStarted`.
3. While Blender runs, the agent sends `TaskProgress` and batched `TaskLog`.
4. On exit 0, the agent uploads every output (`POST /api/blobs/missing`, then `PUT` each missing one) and sends `TaskFinished` with `Succeeded { outputs }`. Otherwise it sends `Failed { error }` with the last log lines.
5. `CancelTask`, a local or dashboard pause, and losing the coordinator connection all kill Blender. The first two send `TaskFinished` with `Cancelled`.

The coordinator ignores any task message whose `attempt` is not the task's current attempt. When a host goes offline or is paused, its tasks go back to `Queued` and the attempt counter goes up, with no retry penalty. A `Failed` outcome adds the host to `failed_on` and requeues the task for another host, until `max_attempts` (3).

## Blender command

```
blender -b <work>/<blend_file> --disable-autoexec [--scene <scene>]
  -o <work>/out/frame_##### -F <format>
  --python-expr <select device>
  -f <frames joined with commas>
```

`<select device>` enables Cycles on the GPU for the chosen device type (`Auto` tries OPTIX, CUDA, HIP, METAL, then CPU). Blender 5 prefixes log lines with `render | `.

- `Saved: '<path>'` means a frame was written.
- `Sample N/M` gives `frame_progress`.
- `Time:` ends a frame.
