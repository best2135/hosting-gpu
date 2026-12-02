import assert from "node:assert/strict"
import { test } from "node:test"
import type { BrowserEvent } from "../src/gen/BrowserEvent.ts"
import type { Job } from "../src/gen/Job.ts"
import type { Task } from "../src/gen/Task.ts"
import {
  activeHostsForJob,
  activeJobsForHost,
  initialJobsState,
  jobsReducer,
  sortedJobs,
  tasksForJob,
  type JobsState,
} from "../src/lib/jobs-store.ts"

function makeJob(overrides: Partial<Job> & { id: string }): Job {
  return {
    name: "scene.blend",
    submitter: "dhruv@github",
    spec: {
      engine: "blender",
      blend_file: "scene.blend",
      scene: null,
      frames: "1-20",
      chunk_size: 10,
      format: "PNG",
      device: "auto",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
      encode_video: false,
      video_fps: null,
      video_crf: null,
    },
    target_hosts: [],
    status: "running",
    tasks_total: 2,
    tasks_succeeded: 0,
    frames_total: 20,
    frames_done: 0,
    error: null,
    created_at: 1_000,
    finished_at: null,
    ...overrides,
  }
}

function makeTask(overrides: Partial<Task> & { id: string; job_id: string }): Task {
  return {
    index: 0,
    payload: {
      engine: "blender",
      blend_file: "scene.blend",
      scene: null,
      frames: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
      format: "PNG",
      device: "auto",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
    },
    status: "queued",
    attempt: 0,
    max_attempts: 3,
    host: null,
    gpu_index: null,
    frames_done: 0,
    frame_progress: null,
    failed_on: [],
    error: null,
    started_at: null,
    finished_at: null,
    ...overrides,
  }
}

function applyEvents(state: JobsState, ...events: BrowserEvent[]): JobsState {
  return events.reduce((s, event) => jobsReducer(s, { type: "event", event }), state)
}

test("snapshot populates jobs sorted newest first and job_upserted adds and updates jobs", () => {
  const older = makeJob({ id: "j1", created_at: 1_000, frames_done: 0 })
  const newer = makeJob({ id: "j2", created_at: 2_000, frames_done: 4 })

  const afterSnapshot = applyEvents(initialJobsState, {
    type: "snapshot",
    hosts: [],
    jobs: [older, newer],
    active_tasks: [],
  })
  assert.deepEqual(
    sortedJobs(afterSnapshot.jobs)?.map((j) => j.id),
    ["j2", "j1"],
  )

  const updated = applyEvents(
    afterSnapshot,
    { type: "job_upserted", job: { ...older, frames_done: 10 } },
    { type: "job_upserted", job: makeJob({ id: "j3", created_at: 3_000 }) },
  )
  assert.deepEqual(
    sortedJobs(updated.jobs)?.map((j) => j.id),
    ["j3", "j2", "j1"],
  )
  assert.equal(updated.jobs?.get("j1")?.frames_done, 10)
})

test("task_log events buffer lines even for a task not loaded yet", () => {
  const withLogs = applyEvents(
    initialJobsState,
    { type: "task_log", task_id: "t-unloaded", lines: ["render | Fra:1 Sample 1/64"] },
    { type: "task_log", task_id: "t-unloaded", lines: ["render | Fra:1 Sample 32/64", "render | Saved: 'frame_00001.png'"] },
  )

  assert.equal(withLogs.tasks.has("t-unloaded"), false)
  const entry = withLogs.taskLogs.get("t-unloaded")
  assert.ok(entry)
  assert.equal(entry.loaded, false)
  assert.deepEqual(entry.lines, [
    "render | Fra:1 Sample 1/64",
    "render | Fra:1 Sample 32/64",
    "render | Saved: 'frame_00001.png'",
  ])

  // Later loading the task itself preserves the buffered log lines for the same attempt.
  const afterTask = applyEvents(withLogs, {
    type: "task_upserted",
    task: makeTask({ id: "t-unloaded", job_id: "j1", status: "running", attempt: 1, host: "h1", gpu_index: 0 }),
  })
  assert.deepEqual(afterTask.taskLogs.get("t-unloaded")?.lines, entry.lines)
})

test("fetching full task log merges with live lines received during the fetch without duplicates", () => {
  let state = applyEvents(initialJobsState, {
    type: "task_log",
    task_id: "t1",
    lines: ["line 2"],
  })
  state = jobsReducer(state, { type: "task_log_loading", taskId: "t1" })
  // Live event arrives while GET /api/tasks/t1/log is in flight.
  state = applyEvents(state, { type: "task_log", task_id: "t1", lines: ["line 3", "line 4"] })
  // HTTP fetch returns lines 1..3 (overlapping line 3).
  state = jobsReducer(state, { type: "task_log_loaded", taskId: "t1", lines: ["line 1", "line 2", "line 3"] })
  assert.equal(state.taskLogs.get("t1")?.loaded, true)
  assert.deepEqual(state.taskLogs.get("t1")?.lines, ["line 1", "line 2", "line 3", "line 4"])

  // Subsequent live lines append cleanly.
  state = applyEvents(state, { type: "task_log", task_id: "t1", lines: ["line 5"] })
  assert.deepEqual(state.taskLogs.get("t1")?.lines, ["line 1", "line 2", "line 3", "line 4", "line 5"])
})

test("task retry with a higher attempt resets stale log lines from the prior attempt", () => {
  let state = applyEvents(
    initialJobsState,
    { type: "task_upserted", task: makeTask({ id: "t1", job_id: "j1", attempt: 1, status: "running", host: "h1" }) },
    { type: "task_log", task_id: "t1", lines: ["attempt 1 error: CUDA OOM"] },
  )
  assert.equal(state.taskLogs.get("t1")?.lines.length, 1)

  state = applyEvents(state, {
    type: "task_upserted",
    task: makeTask({ id: "t1", job_id: "j1", attempt: 2, status: "running", host: "h2", failed_on: ["h1"] }),
  })
  assert.equal(state.taskLogs.has("t1"), false)
})

test("job_detail_loaded hydrates tasks without overwriting newer live progress", () => {
  const job = makeJob({ id: "j1", frames_done: 8 })
  let state = applyEvents(
    initialJobsState,
    { type: "snapshot", hosts: [], jobs: [job], active_tasks: [] },
    {
      type: "task_upserted",
      task: makeTask({ id: "t0", job_id: "j1", index: 0, status: "running", attempt: 1, host: "h1", frames_done: 8 }),
    },
  )

  // Stale GET /api/jobs/j1 resolves with older frames_done = 3.
  state = jobsReducer(state, {
    type: "job_detail_loaded",
    detail: {
      job: { ...job, frames_done: 3 },
      tasks: [
        makeTask({ id: "t0", job_id: "j1", index: 0, status: "running", attempt: 1, host: "h1", frames_done: 3 }),
        makeTask({ id: "t1", job_id: "j1", index: 1, status: "queued" }),
      ],
      artifacts: [],
    },
  })

  assert.equal(state.jobs?.get("j1")?.frames_done, 8)
  assert.equal(state.tasks.get("t0")?.frames_done, 8)
  assert.deepEqual(
    tasksForJob(state, "j1").map((t) => t.id),
    ["t0", "t1"],
  )
})

test("derives active hosts per job and active jobs per host from running and assigned tasks", () => {
  const j1 = makeJob({ id: "j1", name: "kitchen.blend", created_at: 1_000 })
  const j2 = makeJob({ id: "j2", name: "car.blend", created_at: 2_000 })
  const state = applyEvents(
    initialJobsState,
    { type: "snapshot", hosts: [], jobs: [j1, j2], active_tasks: [] },
    { type: "task_upserted", task: makeTask({ id: "t0", job_id: "j1", index: 0, status: "running", host: "h1", attempt: 1 }) },
    { type: "task_upserted", task: makeTask({ id: "t1", job_id: "j1", index: 1, status: "assigned", host: "h2", attempt: 1 }) },
    { type: "task_upserted", task: makeTask({ id: "t2", job_id: "j1", index: 2, status: "succeeded", host: "h3", attempt: 1 }) },
    { type: "task_upserted", task: makeTask({ id: "t3", job_id: "j2", index: 0, status: "running", host: "h1", attempt: 1 }) },
  )

  assert.deepEqual(activeHostsForJob(state, "j1"), ["h1", "h2"])
  assert.deepEqual(
    activeJobsForHost(state, "h1").map((j) => j.id),
    ["j2", "j1"],
  )
  assert.deepEqual(activeJobsForHost(state, "h3"), [])
})

test("snapshot hydrates active_tasks directly for busy hosts and jobs", () => {
  const j1 = makeJob({ id: "j1", name: "PyTorch Eval", created_at: 1_000, frames_total: 0, frames_done: 0 })
  const t0 = makeTask({
    id: "t0",
    job_id: "j1",
    index: 0,
    status: "running",
    attempt: 1,
    host: "h1",
    gpu_index: 0,
    frame_progress: 0.4,
  })
  const t1 = makeTask({
    id: "t1",
    job_id: "j1",
    index: 1,
    status: "assigned",
    attempt: 1,
    host: "h2",
    gpu_index: 0,
  })

  const state = applyEvents(initialJobsState, {
    type: "snapshot",
    hosts: [],
    jobs: [j1],
    active_tasks: [t0, t1],
  })

  assert.deepEqual(activeHostsForJob(state, "j1"), ["h1", "h2"])
  assert.deepEqual(
    activeJobsForHost(state, "h1").map((j) => j.id),
    ["j1"],
  )
  assert.equal(tasksForJob(state, "j1").length, 2)
})

test("jobEventSeq increments on repeated job_upserted events and not on job_detail_loaded", () => {
  const j1 = makeJob({ id: "j1", status: "running", tasks_total: 1, tasks_succeeded: 0 })
  const j1Succeeded = makeJob({ id: "j1", status: "succeeded", tasks_total: 1, tasks_succeeded: 1 })

  let state = applyEvents(
    initialJobsState,
    { type: "snapshot", hosts: [], jobs: [j1], active_tasks: [] },
    { type: "job_upserted", job: j1Succeeded },
  )
  assert.equal(state.jobEventSeq.get("j1"), 1)

  state = jobsReducer(state, {
    type: "job_detail_loaded",
    detail: { job: j1Succeeded, tasks: [], artifacts: [] },
  })
  assert.equal(state.jobEventSeq.get("j1"), 1)

  state = jobsReducer(state, { type: "event", event: { type: "job_upserted", job: j1Succeeded } })
  assert.equal(state.jobEventSeq.get("j1"), 2)
})
