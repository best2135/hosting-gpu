import type { BrowserEvent } from "@/gen/BrowserEvent"
import type { HostId } from "@/gen/HostId"
import type { Job } from "@/gen/Job"
import type { JobDetail } from "@/gen/JobDetail"
import type { JobId } from "@/gen/JobId"
import type { JobStatus } from "@/gen/JobStatus"
import type { Task } from "@/gen/Task"
import type { TaskId } from "@/gen/TaskId"
import type { TaskStatus } from "@/gen/TaskStatus"

export const MAX_LOG_LINES = 5_000

export type TaskLogEntry = {
  /** Merged log lines, oldest first, capped at MAX_LOG_LINES. */
  lines: readonly string[]
  /** True after `GET /api/tasks/{id}/log` has completed for the current attempt. */
  loaded: boolean
  /** True while `GET /api/tasks/{id}/log` is in flight. */
  loading: boolean
  /** Lines received via `task_log` while an initial fetch is in flight. */
  pendingLines: readonly string[]
}

export type JobsState = {
  /** Null until the first snapshot arrives. */
  jobs: ReadonlyMap<JobId, Job> | null
  tasks: ReadonlyMap<TaskId, Task>
  /** Task ids indexed by job id. */
  jobTasks: ReadonlyMap<JobId, ReadonlySet<TaskId>>
  /** Live and fetched logs per task id, including logs received before the task itself is loaded. */
  taskLogs: ReadonlyMap<TaskId, TaskLogEntry>
  /** Monotonic counter per job incremented only on WebSocket `job_upserted` events. */
  jobEventSeq: ReadonlyMap<JobId, number>
}

export type JobsAction =
  | { type: "event"; event: BrowserEvent }
  | { type: "job_detail_loaded"; detail: JobDetail }
  | { type: "task_log_loading"; taskId: TaskId }
  | { type: "task_log_loaded"; taskId: TaskId; lines: readonly string[] }
  | { type: "task_log_error"; taskId: TaskId }

export const initialJobsState: JobsState = {
  jobs: null,
  tasks: new Map(),
  jobTasks: new Map(),
  taskLogs: new Map(),
  jobEventSeq: new Map(),
}

const JOB_STATUS_RANK: Record<JobStatus, number> = {
  queued: 0,
  running: 1,
  succeeded: 2,
  failed: 2,
  cancelled: 2,
}

const TASK_STATUS_RANK: Record<TaskStatus, number> = {
  queued: 0,
  assigned: 1,
  running: 2,
  succeeded: 3,
  failed: 3,
  cancelled: 3,
}

function capLines(lines: readonly string[]): readonly string[] {
  return lines.length > MAX_LOG_LINES ? lines.slice(lines.length - MAX_LOG_LINES) : lines
}

function appendLines(existing: readonly string[], incoming: readonly string[]): readonly string[] {
  if (incoming.length === 0) return existing
  return capLines([...existing, ...incoming])
}

/**
 * Merges live lines buffered during an HTTP log fetch onto the fetched tail,
 * removing any suffix/prefix overlap so lines are neither dropped nor duplicated.
 */
function mergeFetchedWithPending(fetched: readonly string[], pending: readonly string[]): readonly string[] {
  if (pending.length === 0) return capLines(fetched)
  const maxOverlap = Math.min(fetched.length, pending.length)
  let overlap = 0
  for (let len = maxOverlap; len > 0; len -= 1) {
    let matches = true
    for (let i = 0; i < len; i += 1) {
      if (fetched[fetched.length - len + i] !== pending[i]) {
        matches = false
        break
      }
    }
    if (matches) {
      overlap = len
      break
    }
  }
  return capLines([...fetched, ...pending.slice(overlap)])
}

function isDetailJobNewer(existing: Job | undefined, incoming: Job): boolean {
  if (!existing) return true
  if (JOB_STATUS_RANK[incoming.status] !== JOB_STATUS_RANK[existing.status]) {
    return JOB_STATUS_RANK[incoming.status] > JOB_STATUS_RANK[existing.status]
  }
  return incoming.frames_done >= existing.frames_done && incoming.tasks_succeeded >= existing.tasks_succeeded
}

function isDetailTaskNewer(existing: Task | undefined, incoming: Task): boolean {
  if (!existing) return true
  if (incoming.attempt !== existing.attempt) return incoming.attempt > existing.attempt
  if (TASK_STATUS_RANK[incoming.status] !== TASK_STATUS_RANK[existing.status]) {
    return TASK_STATUS_RANK[incoming.status] > TASK_STATUS_RANK[existing.status]
  }
  if (incoming.frames_done !== existing.frames_done) return incoming.frames_done > existing.frames_done
  // Preserve newer live session readiness / soft-reclaim state against a stale GET /api/jobs/{id} response.
  if (existing.endpoint_url && !incoming.endpoint_url) return false
  if (existing.reclaim_deadline_at != null && incoming.reclaim_deadline_at == null) return false
  return true
}

function upsertTask(state: JobsState, task: Task, preferLive: boolean): JobsState {
  const previous = state.tasks.get(task.id)
  if (!preferLive && !isDetailTaskNewer(previous, task)) return state

  const tasks = new Map(state.tasks)
  tasks.set(task.id, task)

  let jobTasks: ReadonlyMap<JobId, ReadonlySet<TaskId>> = state.jobTasks
  const existingSet = jobTasks.get(task.job_id)
  if (!existingSet || !existingSet.has(task.id)) {
    const nextJobTasks = new Map(jobTasks)
    const nextSet = new Set(existingSet)
    nextSet.add(task.id)
    nextJobTasks.set(task.job_id, nextSet)
    jobTasks = nextJobTasks
  }

  // A new attempt starts a fresh engine log on the coordinator, so clear prior attempt lines.
  let taskLogs: ReadonlyMap<TaskId, TaskLogEntry> = state.taskLogs
  if (previous && task.attempt > previous.attempt && taskLogs.has(task.id)) {
    const nextTaskLogs = new Map(taskLogs)
    nextTaskLogs.delete(task.id)
    taskLogs = nextTaskLogs
  }

  return { ...state, tasks, jobTasks, taskLogs }
}

export function jobsReducer(state: JobsState, action: JobsAction): JobsState {
  switch (action.type) {
    case "event": {
      const { event } = action
      switch (event.type) {
        case "snapshot": {
          const jobs = new Map<JobId, Job>(event.jobs.map((job) => [job.id, job]))
          const tasks = new Map<TaskId, Task>()
          const jobTasks = new Map<JobId, Set<TaskId>>()
          let taskLogs: ReadonlyMap<TaskId, TaskLogEntry> = state.taskLogs

          for (const task of event.active_tasks ?? []) {
            tasks.set(task.id, task)
            let set = jobTasks.get(task.job_id)
            if (!set) {
              set = new Set<TaskId>()
              jobTasks.set(task.job_id, set)
            }
            set.add(task.id)

            const previous = state.tasks.get(task.id)
            if (previous && task.attempt > previous.attempt && taskLogs.has(task.id)) {
              const nextLogs = new Map(taskLogs)
              nextLogs.delete(task.id)
              taskLogs = nextLogs
            }
          }

          return { ...state, jobs, tasks, jobTasks, taskLogs }
        }
        case "job_upserted": {
          const jobs = new Map(state.jobs ?? [])
          jobs.set(event.job.id, event.job)
          const jobEventSeq = new Map(state.jobEventSeq)
          jobEventSeq.set(event.job.id, (jobEventSeq.get(event.job.id) ?? 0) + 1)
          return { ...state, jobs, jobEventSeq }
        }
        case "task_upserted":
          return upsertTask(state, event.task, true)
        case "task_log": {
          if (event.lines.length === 0) return state
          const current = state.taskLogs.get(event.task_id)
          const taskLogs = new Map(state.taskLogs)
          if (!current) {
            taskLogs.set(event.task_id, {
              lines: capLines(event.lines),
              loaded: false,
              loading: false,
              pendingLines: [],
            })
          } else {
            taskLogs.set(event.task_id, {
              ...current,
              lines: appendLines(current.lines, event.lines),
              pendingLines: current.loading ? appendLines(current.pendingLines, event.lines) : current.pendingLines,
            })
          }
          return { ...state, taskLogs }
        }
        default:
          return state
      }
    }

    case "job_detail_loaded": {
      const { job, tasks: detailTasks } = action.detail
      let next = state
      if (next.jobs === null || isDetailJobNewer(next.jobs.get(job.id), job)) {
        const jobs = new Map(next.jobs ?? [])
        jobs.set(job.id, job)
        next = { ...next, jobs }
      }
      for (const task of detailTasks) {
        next = upsertTask(next, task, false)
      }
      return next
    }

    case "task_log_loading": {
      const current = state.taskLogs.get(action.taskId)
      const taskLogs = new Map(state.taskLogs)
      taskLogs.set(action.taskId, {
        lines: current?.lines ?? [],
        loaded: current?.loaded ?? false,
        loading: true,
        pendingLines: [],
      })
      return { ...state, taskLogs }
    }

    case "task_log_loaded": {
      const current = state.taskLogs.get(action.taskId)
      const merged = mergeFetchedWithPending(action.lines, current?.pendingLines ?? [])
      const taskLogs = new Map(state.taskLogs)
      taskLogs.set(action.taskId, {
        lines: merged,
        loaded: true,
        loading: false,
        pendingLines: [],
      })
      return { ...state, taskLogs }
    }

    case "task_log_error": {
      const current = state.taskLogs.get(action.taskId)
      if (!current || !current.loading) return state
      const taskLogs = new Map(state.taskLogs)
      taskLogs.set(action.taskId, { ...current, loading: false, pendingLines: [] })
      return { ...state, taskLogs }
    }
  }
}

export function isJobActive(status: JobStatus): boolean {
  return status === "queued" || status === "running"
}

export function isTaskActive(status: TaskStatus): boolean {
  return status === "assigned" || status === "running"
}

/** Jobs sorted newest first. Returns null before the first snapshot arrives. */
export function sortedJobs(jobs: ReadonlyMap<JobId, Job> | null): Job[] | null {
  if (!jobs) return null
  return [...jobs.values()].sort((a, b) => b.created_at - a.created_at || a.id.localeCompare(b.id))
}

/** Tasks belonging to `jobId`, sorted by task index ascending. */
export function tasksForJob(state: JobsState, jobId: JobId): Task[] {
  const ids = state.jobTasks.get(jobId)
  if (!ids) return []
  const list: Task[] = []
  for (const id of ids) {
    const task = state.tasks.get(id)
    if (task) list.push(task)
  }
  return list.sort((a, b) => a.index - b.index)
}

/** Unique host ids currently running or assigned tasks for `jobId`. */
export function activeHostsForJob(state: JobsState, jobId: JobId): HostId[] {
  const hosts = new Set<HostId>()
  for (const task of tasksForJob(state, jobId)) {
    if (task.host && isTaskActive(task.status)) hosts.add(task.host)
  }
  return [...hosts]
}

export type ActiveSession = {
  job: Job
  task: Task
}

/** Running or assigned interactive sessions paired with their job, newest first. */
export function activeSessions(state: JobsState): ActiveSession[] {
  if (!state.jobs) return []
  const list: ActiveSession[] = []
  for (const task of state.tasks.values()) {
    if (task.payload.engine !== "session" || !isTaskActive(task.status)) continue
    const job = state.jobs.get(task.job_id)
    if (!job || job.spec.engine !== "session" || !isJobActive(job.status)) continue
    list.push({ job, task })
  }
  return list.sort(
    (a, b) =>
      (b.task.started_at ?? b.job.created_at) - (a.task.started_at ?? a.job.created_at) ||
      a.job.id.localeCompare(b.job.id),
  )
}

/** Unique active jobs currently rendering on `hostId`, newest first. */
export function activeJobsForHost(state: JobsState, hostId: HostId): Job[] {
  if (!state.jobs) return []
  const jobIds = new Set<JobId>()
  for (const task of state.tasks.values()) {
    if (task.host === hostId && isTaskActive(task.status)) jobIds.add(task.job_id)
  }
  const result: Job[] = []
  for (const id of jobIds) {
    const job = state.jobs.get(id)
    if (job) result.push(job)
  }
  return result.sort((a, b) => b.created_at - a.created_at)
}
