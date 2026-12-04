# Phase 2 jobs design notes

Source: a read of Flamenco at commit `76806d0` (projects.blender.org/studio/flamenco), done before designing jobs. File paths below are in that repo.

## Copy from Flamenco

- A job splits into tasks. Progress counts finished frames per task and adds them up per job.
- One component owns all job and task state changes (`internal/manager/task_state_machine/`).
- On startup, tasks left in `assigned` or `running` go back to `queued`.
- Frame range parsing from `frameChunker` (`internal/manager/job_compilers/js_globals.go`). It accepts `1-10,15`, removes duplicates, slices by chunk size and merges runs.
- Blender stdout parsing (`internal/worker/command_blender.go:25-26`). `Saved: '...'` means a file was written. `Time: ...` means a frame finished. Both regexes accept the `render | ` prefix that Blender 5 adds.
- Content-addressed upload (`pkg/shaman/`). The client sends a list of SHA-256 hashes and sizes, and the server answers with the hashes it does not have. Uploads stream to a temp file, the server checks size and hash, then renames the file into `stored/<aa>/<rest>`. Two uploads of the same blob are deduplicated.
- Losing a host or pausing it is not a task failure. Only an engine error counts toward retries.
- After 3 failures of one job on one host, block that host for that job (`BlocklistThreshold`, `internal/manager/config/defaults.go:40`).

## Change

- Push, not poll. Flamenco workers poll every 20 s. We already hold a WebSocket per agent, so the coordinator sends `AssignTask` and `CancelTask` the moment a host goes idle or a job arrives, plus a 10 s reconciliation sweep.
- Schedule one task per GPU by default. A job can set `tasks_per_gpu` to run more of its own tasks on that GPU or on a CPU-only host’s single slot.
- Each dispatch increments `Task.attempt`. Agent reports and uploads carry the attempt, and the coordinator drops any that are stale. This stops a reconnecting zombie agent from committing output twice.
- Pausing a host kills the task and requeues it immediately with no retry penalty. Flamenco waits for the task to finish.
- Typed Rust `JobSpec` enum per engine instead of Flamenco's JavaScript job compiler scripts.
- Render with `use_overwrite = True` into a scratch directory per attempt, and upload only on success. Flamenco uses `use_overwrite = False` to skip finished frames, which leaves corrupt half-written frames in place.
- Parse Cycles `Sample X/Y` for progress inside a frame. Flamenco counts whole frames only.
- Logs and progress stream over the agent WebSocket in chunks of about one second. Flamenco buffers up to 30 s.
- No shared filesystem. Agents pull missing input blobs from the coordinator into a local content-addressed cache and mount it read-only into the job container.
- Blob cleanup queries SQLite for referenced hashes. Flamenco walks symlinks.

## Skip

- Transient job states (`pause-requested`, `cancel-requested`, `requeueing`, `under-construction`).
- Task dependency graph. Add it when a post-render encode task exists.
- Worker tags, sleep schedules, HTTP polling, Socket.IO.
- Failing a whole job once 10% of tasks fail. Too aggressive for jobs with a handful of tasks.
- Flamenco's failure counting, which adds a failure before counting it and so counts it twice (`internal/manager/api_impl/worker_task_updates.go:227,296`).

## Blender add-on

Pack into a temporary copy with Pack Resources, so the artist's file stays untouched. Hash it with a local `(mtime, size) -> sha256` cache, ask the coordinator which blobs are missing, upload them, then submit. Run a dry-run job check before upload so a bad setting fails fast. Show progress in a modal that ESC cancels. Add Blender Asset Tracer style tracing of linked files only when a real scene needs it.

## Proposed states

`JobStatus`: queued, running, succeeded, failed, cancelled.
`TaskStatus`: queued, assigned, running, succeeded, failed, cancelled.

Type sketches for `JobId`, `TaskId`, `BlobHash`, `JobSpec`, `TaskPayload`, `Job`, `Task` and `Artifact` are in the research thread. Finalize them in `crates/protocol` when phase 2 starts.
