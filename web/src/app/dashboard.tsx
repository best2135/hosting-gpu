import { useCallback, useEffect, useMemo, useReducer, useRef, type ReactNode } from "react"
import type { CoordinatorInfo } from "@/gen/CoordinatorInfo"
import type { JobDetail } from "@/gen/JobDetail"
import type { JobId } from "@/gen/JobId"
import type { Me } from "@/gen/Me"
import type { TaskId } from "@/gen/TaskId"
import { DashboardContext } from "@/app/dashboard-context"
import { fetchJobDetail, fetchTaskLog, useJson } from "@/lib/api"
import { openEventsSocket, type EventsSocket } from "@/lib/events-socket"
import { dashboardReducer, initialDashboardState, silentHosts } from "@/lib/hosts-store"
import { useNow } from "@/lib/use-now"

const ME_RETRY_BASE_MS = 1_000
const ME_RETRY_MAX_MS = 30_000

export function DashboardProvider({ children }: { children: ReactNode }) {
  const [state, dispatch] = useReducer(dashboardReducer, initialDashboardState)
  const { remote: me, retry: retryMe } = useJson<Me>("/api/me")
  const { remote: coordinatorInfo } = useJson<CoordinatorInfo>("/api/coordinator")
  const coordinator = coordinatorInfo.status === "ok" ? coordinatorInfo.data : null
  const socket = useRef<EventsSocket | null>(null)
  const taskLogsRef = useRef(state.jobs.taskLogs)
  useEffect(() => {
    taskLogsRef.current = state.jobs.taskLogs
  }, [state.jobs.taskLogs])
  const inFlightTaskLogs = useRef(new Set<TaskId>())
  const hydratedRunningJobs = useRef(new Set<JobId>())

  useEffect(() => {
    socket.current = openEventsSocket(
      (event, receivedAt) => {
        if (event.type === "snapshot") hydratedRunningJobs.current.clear()
        dispatch({ type: "event", event, receivedAt })
      },
      (connection) => dispatch({ type: "connection", connection }),
    )
    return () => socket.current?.close()
  }, [])

  // Snapshot hydrates active_tasks directly. Keep a fallback fetchJobDetail only
  // when a running job has no tasks hydrated yet (e.g. absent/empty active_tasks).
  useEffect(() => {
    const jobs = state.jobs.jobs
    if (!jobs) return
    const controller = new AbortController()
    for (const job of jobs.values()) {
      if (job.status !== "running") continue
      const hydratedTasks = state.jobs.jobTasks.get(job.id)
      if ((hydratedTasks && hydratedTasks.size > 0) || hydratedRunningJobs.current.has(job.id)) continue
      hydratedRunningJobs.current.add(job.id)
      fetchJobDetail(job.id, controller.signal).then(
        (detail) => dispatch({ type: "job_detail_loaded", detail }),
        () => {
          hydratedRunningJobs.current.delete(job.id)
        },
      )
    }
    return () => controller.abort()
  }, [state.jobs.jobs, state.jobs.jobTasks])

  const now = useNow(1000)
  const silent = useMemo(() => silentHosts(state.hosts, now), [state.hosts, now])
  const live = state.connection.state === "live"
  useEffect(() => {
    if (live && silent.size > 0) socket.current?.reconnect()
  }, [live, silent])

  // A failed /api/me retries with capped backoff, plus once right away when the stream recovers.
  const meFailures = useRef(0)
  const meStatus = useRef(me.status)
  useEffect(() => {
    meStatus.current = me.status
    if (me.status === "ok") meFailures.current = 0
    if (me.status !== "error") return
    const delay = Math.min(ME_RETRY_MAX_MS, ME_RETRY_BASE_MS * 2 ** meFailures.current)
    meFailures.current += 1
    const timer = setTimeout(retryMe, delay)
    return () => clearTimeout(timer)
  }, [me.status, retryMe])
  useEffect(() => {
    if (live && meStatus.current === "error") retryMe()
  }, [live, retryMe])

  const hydrateJobDetail = useCallback((detail: JobDetail) => {
    dispatch({ type: "job_detail_loaded", detail })
  }, [])

  const ensureTaskLog = useCallback((taskId: TaskId) => {
    const current = taskLogsRef.current.get(taskId)
    if (current?.loaded || current?.loading || inFlightTaskLogs.current.has(taskId)) return
    inFlightTaskLogs.current.add(taskId)
    dispatch({ type: "task_log_loading", taskId })
    fetchTaskLog(taskId).then(
      (lines) => {
        inFlightTaskLogs.current.delete(taskId)
        dispatch({ type: "task_log_loaded", taskId, lines })
      },
      () => {
        inFlightTaskLogs.current.delete(taskId)
        dispatch({ type: "task_log_error", taskId })
      },
    )
  }, [])

  const value = useMemo(
    () => ({
      ...state,
      silent,
      me,
      coordinator,
      retryNow: () => {
        socket.current?.retryNow()
        if (me.status === "error") retryMe()
      },
      hydrateJobDetail,
      ensureTaskLog,
    }),
    [state, silent, me, coordinator, retryMe, hydrateJobDetail, ensureTaskLog],
  )
  return <DashboardContext value={value}>{children}</DashboardContext>
}
