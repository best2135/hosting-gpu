import { SearchX, TriangleAlert, ArrowLeft } from "lucide-react"
import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Link, useParams } from "react-router"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { ReclaimCountdownBanner } from "@/components/reclaim-banner"
import { Button, buttonVariants } from "@/components/ui/button"
import { EmptyState, Section } from "@/components/ui/section-card"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import type { JobDetail } from "@/gen/JobDetail"
import type { Task } from "@/gen/Task"
import type { TaskId } from "@/gen/TaskId"
import { fetchJobDetail, HttpError } from "@/lib/api"
import { tasksForJob } from "@/lib/jobs-store"
import { sampleJobDetail } from "@/lib/samples"
import { earliestReclaimDeadline } from "@/lib/workloads"
import { GangTopology } from "./gang-topology"
import { JobHeader } from "./job-header"
import { Outputs } from "./outputs"
import { SessionPanel } from "./session-panel"
import { TaskLog } from "./task-log"
import { TaskTable } from "./task-table"

function defaultTaskId(tasks: readonly Task[]): TaskId | null {
  return (
    tasks.find((t) => t.status === "running")?.id ??
    tasks.find((t) => t.status === "failed")?.id ??
    tasks.find((t) => t.status === "assigned")?.id ??
    tasks[0]?.id ??
    null
  )
}

function JobDetailContent({
  detail,
  canCancel,
  hostLabel,
  getHost,
}: {
  detail: JobDetail
  canCancel: boolean
  hostLabel: (id: HostId) => string
  getHost: (id: HostId) => Host | undefined
}) {
  const { job, tasks, artifacts } = detail
  const [selectedId, setSelectedId] = useState<TaskId | null>(null)
  const effectiveSelectedId = selectedId && tasks.some((t) => t.id === selectedId) ? selectedId : defaultTaskId(tasks)
  const selectedTask = tasks.find((t) => t.id === effectiveSelectedId) ?? null
  const reclaimDeadline = useMemo(() => earliestReclaimDeadline(tasks), [tasks])
  const reclaimingTask = tasks.find((t) => t.reclaim_deadline_at != null && t.reclaim_deadline_at === reclaimDeadline)
  const sessionTask = job.spec.engine === "session" ? tasks.find((t) => t.payload.engine === "session") : undefined

  return (
    <div className="flex flex-col gap-6">
      {reclaimDeadline != null && job.spec.engine !== "session" && (
        <ReclaimCountdownBanner
          deadlineAt={reclaimDeadline}
          hostLabel={reclaimingTask?.host ? hostLabel(reclaimingTask.host) : undefined}
        />
      )}

      <JobHeader job={job} tasks={tasks} hasOutputs={artifacts.length > 0} canCancel={canCancel} />

      {job.spec.engine === "session" && (
        <SessionPanel
          job={job}
          task={sessionTask}
          host={sessionTask?.host ? getHost(sessionTask.host) : undefined}
          hostLabel={hostLabel}
          canCancel={canCancel}
        />
      )}

      {job.spec.engine === "distributed" && (
        <GangTopology
          job={job}
          tasks={tasks}
          selectedTaskId={effectiveSelectedId}
          onSelect={setSelectedId}
          hostLabel={hostLabel}
          getHost={getHost}
        />
      )}

      <Section title="Tasks" count={tasks.length} action={<span className="text-xs text-muted-foreground">Select a task to stream its log</span>}>
        <TaskTable tasks={tasks} selectedTaskId={effectiveSelectedId} onSelect={setSelectedId} hostLabel={hostLabel} />
      </Section>

      <TaskLog task={selectedTask} hostLabel={hostLabel} isSample={detail === sampleJobDetail} />

      <Outputs job={job} artifacts={artifacts} />
    </div>
  )
}

function NotFound() {
  return (
    <EmptyState
      size="page"
      icon={<SearchX />}
      title="Job not found"
      description="The coordinator doesn't have this job. Jobs older than 7 days are pruned."
      action={
        <Link to="/jobs" className={buttonVariants({ variant: "outline" })}>
          Back to jobs
        </Link>
      }
    />
  )
}

export function JobDetailPage() {
  const { id } = useParams()
  const dashboard = useDashboard()
  const { hosts, jobs: jobsState, me, retryNow, hydrateJobDetail } = dashboard
  const block = coordinatorBlock(dashboard)

  const [fetched, setFetched] = useState<{
    id: string
    detail: JobDetail | null
    notFound: boolean
    error: string | null
  } | null>(null)
  const [refetchNonce, setRefetchNonce] = useState(0)

  // Initial load on open (and manual retry)
  useEffect(() => {
    if (!id) return
    const controller = new AbortController()
    fetchJobDetail(id, controller.signal).then(
      (detail) => {
        hydrateJobDetail(detail)
        setFetched({ id, detail, notFound: false, error: null })
      },
      (err: unknown) => {
        if (controller.signal.aborted) return
        if (err instanceof HttpError && err.status === 404) {
          setFetched({ id, detail: null, notFound: true, error: null })
        } else {
          setFetched({ id, detail: null, notFound: false, error: err instanceof Error ? err.message : String(err) })
        }
      },
    )
    return () => controller.abort()
  }, [id, refetchNonce, hydrateJobDetail])

  const currentFetch = fetched?.id === id ? fetched : null
  const liveJob = id ? jobsState.jobs?.get(id) : undefined
  const liveTasks = useMemo(() => (id ? tasksForJob(jobsState, id) : []), [jobsState, id])

  const jobSeq = id ? (jobsState.jobEventSeq.get(id) ?? 0) : 0

  // Refetch artifacts whenever another task in this job succeeds or a post-success job update arrives (e.g. MP4 ready).
  const succeededKey = useMemo(() => {
    const succeededTaskIds = liveTasks
      .filter((t) => t.status === "succeeded")
      .map((t) => t.id)
      .sort()
      .join(",")
    const postSuccessSeq = liveJob?.status === "succeeded" ? jobSeq : 0
    return `${liveJob?.tasks_succeeded ?? 0}:${succeededTaskIds}:${postSuccessSeq}`
  }, [liveJob?.tasks_succeeded, liveJob?.status, liveTasks, jobSeq])

  const lastSucceededKey = useRef<{ id: string; key: string } | null>(null)
  useEffect(() => {
    if (!id || !currentFetch?.detail) return
    if (lastSucceededKey.current === null || lastSucceededKey.current.id !== id) {
      lastSucceededKey.current = { id, key: succeededKey }
      return
    }
    if (lastSucceededKey.current.key === succeededKey) return
    lastSucceededKey.current = { id, key: succeededKey }

    const controller = new AbortController()
    fetchJobDetail(id, controller.signal).then(
      (detail) => {
        hydrateJobDetail(detail)
        setFetched({ id, detail, notFound: false, error: null })
      },
      () => {},
    )
    return () => controller.abort()
  }, [id, succeededKey, currentFetch?.detail, hydrateJobDetail])

  const fetchedDetail = currentFetch?.detail ?? null
  const mergedDetail = useMemo<JobDetail | null>(() => {
    if (!fetchedDetail) return null
    const job = liveJob ?? fetchedDetail.job
    if (liveTasks.length === 0) return { job, tasks: fetchedDetail.tasks, artifacts: fetchedDetail.artifacts }
    const byId = new Map<TaskId, Task>(fetchedDetail.tasks.map((t) => [t.id, t]))
    for (const live of liveTasks) byId.set(live.id, live)
    const tasks = [...byId.values()].sort((a, b) => a.index - b.index)
    return { job, tasks, artifacts: fetchedDetail.artifacts }
  }, [fetchedDetail, liveJob, liveTasks])

  const hostLabel = useCallback(
    (hostId: HostId) => hosts?.get(hostId)?.host.spec.hostname ?? hostId.slice(0, 8),
    [hosts],
  )
  const getHost = useCallback(
    (hostId: HostId) => hosts?.get(hostId)?.host,
    [hosts],
  )

  return (
    <div className="flex flex-col gap-4">
      <Link
        to="/jobs"
        className="inline-flex w-fit items-center gap-1 rounded-md text-xs font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/40"
      >
        <ArrowLeft className="size-3.5" aria-hidden /> All jobs
      </Link>

      {block ? (
        <CoordinatorError block={block} onRetry={retryNow} />
      ) : currentFetch?.notFound ? (
        <NotFound />
      ) : currentFetch?.error ? (
        <div role="alert">
          <EmptyState
            size="page"
            tone="destructive"
            icon={<TriangleAlert />}
            title="Couldn't load job"
            description={currentFetch.error}
            action={<Button onClick={() => setRefetchNonce((n) => n + 1)}>Retry</Button>}
          />
        </div>
      ) : (
        <Skeleton data={mergedDetail} sample={sampleJobDetail} label="Loading job">
          {(detail) => (
            <JobDetailContent
              detail={detail}
              canCancel={me.status === "ok" && me.data.login === detail.job.submitter}
              hostLabel={hostLabel}
              getHost={getHost}
            />
          )}
        </Skeleton>
      )}
    </div>
  )
}
