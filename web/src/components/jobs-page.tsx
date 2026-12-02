import { Clapperboard, ListFilter, Plus, Server, TriangleAlert } from "lucide-react"
import { Fragment, useMemo, useState } from "react"
import { Link } from "react-router"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { ActiveSessionsSection } from "@/components/active-sessions"
import { CoordinatorError } from "@/components/coordinator-error"
import { JobStatusBadge } from "@/components/job-status-badge"
import { ReclaimCountdownBanner } from "@/components/reclaim-banner"
import { WorkloadBadge } from "@/components/workload-badge"
import { buttonVariants } from "@/components/ui/button"
import { EmptyState, surface } from "@/components/ui/section-card"
import { Progress } from "@/components/ui/progress"
import type { HostId } from "@/gen/HostId"
import type { Job } from "@/gen/Job"
import type { JobStatus } from "@/gen/JobStatus"
import { formatAgo, formatDuration } from "@/lib/format"
import { activeHostsForJob, sortedJobs, tasksForJob } from "@/lib/jobs-store"
import { sampleJobs } from "@/lib/samples"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { earliestReclaimDeadline, jobProgress, jobSpecSummaryParts, WORKLOAD_META } from "@/lib/workloads"

function JobAge({ at }: { at: number }) {
  const now = useNow(15_000)
  return <span title={new Date(at).toLocaleString()}>{formatAgo(at, now)}</span>
}

type Filter = "all" | "active" | "succeeded" | "failed"

const FILTERS: ReadonlyArray<{ id: Filter; label: string; match: (status: JobStatus) => boolean }> = [
  { id: "all", label: "All", match: () => true },
  { id: "active", label: "Active", match: (status) => status === "running" || status === "queued" },
  { id: "succeeded", label: "Succeeded", match: (status) => status === "succeeded" },
  { id: "failed", label: "Failed", match: (status) => status === "failed" || status === "cancelled" },
]

function progressTone(status: JobStatus): string {
  switch (status) {
    case "succeeded":
      return "[&_[data-slot=progress-indicator]]:bg-status-idle"
    case "failed":
      return "[&_[data-slot=progress-indicator]]:bg-destructive"
    case "cancelled":
      return "[&_[data-slot=progress-indicator]]:bg-muted-foreground"
    default:
      return "[&_[data-slot=progress-indicator]]:bg-brand"
  }
}

function JobRow({ job }: { job: Job }) {
  const { hosts, jobs: jobsState } = useDashboard()
  const activeHostIds = useMemo(() => activeHostsForJob(jobsState, job.id), [jobsState, job.id])
  const jobTasks = useMemo(() => tasksForJob(jobsState, job.id), [jobsState, job.id])
  const hostName = (id: HostId) => hosts?.get(id)?.host.spec.hostname ?? id.slice(0, 8)
  const progress = useMemo(() => jobProgress(job, jobTasks), [job, jobTasks])
  const specParts = useMemo(() => jobSpecSummaryParts(job.spec), [job.spec])
  const meta = WORKLOAD_META[job.spec.engine]
  const duration = job.finished_at != null ? formatDuration(job.finished_at - job.created_at) : null
  const reclaimDeadline = useMemo(() => earliestReclaimDeadline(jobTasks), [jobTasks])

  return (
    <Link
      to={`/jobs/${job.id}`}
      className={cn(
        surface,
        "group/job flex flex-col gap-3 p-4 outline-none",
        "animate-in duration-300 fade-in-0 slide-in-from-bottom-1",
        "transition-[box-shadow,background-color] hover:ring-foreground/20 focus-visible:ring-3 focus-visible:ring-ring/50",
        job.status === "cancelled" && "bg-card/60",
      )}
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="truncate text-[15px] font-semibold tracking-tight">{job.name}</h2>
            <WorkloadBadge engine={job.spec.engine} />
            <JobStatusBadge status={job.status} />
          </div>
          <p className="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs text-muted-foreground">
            <span className="font-medium text-foreground/85">{job.submitter}</span>
            {specParts.map((part) => (
              <Fragment key={part}>
                <span aria-hidden>·</span>
                <span className="truncate tabular">{part}</span>
              </Fragment>
            ))}
            {job.frames_total > 0 && (
              <>
                <span aria-hidden>·</span>
                <span className="tabular">
                  {job.tasks_succeeded}/{job.tasks_total} {job.tasks_total === 1 ? "task" : "tasks"}
                </span>
              </>
            )}
          </p>
        </div>
        <span className="shrink-0 text-xs text-muted-foreground tabular">
          <JobAge at={job.created_at} />
        </span>
      </div>

      <div className="flex flex-col gap-1.5" skullet-block="">
        <Progress
          value={progress.pct}
          getAriaValueText={() => progress.ariaText}
          className={cn("gap-1.5 [&_[data-slot=progress-track]]:h-1.5", progressTone(job.status))}
        >
          <span className="text-xs font-medium text-muted-foreground tabular">
            {progress.label}
          </span>
          <span className="ml-auto text-xs font-semibold tabular">{progress.pct}%</span>
        </Progress>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
        <div className="flex flex-wrap items-center gap-1.5">
          {activeHostIds.length > 0 ? (
            <>
              <span className="inline-flex items-center gap-1 text-muted-foreground">
                <Server aria-hidden className="size-3.5" />
                {meta.activeVerb} on
              </span>
              {activeHostIds.map((id) => (
                <span
                  key={id}
                  className="inline-flex items-center rounded-md bg-status-busy/10 px-1.5 py-0.5 font-medium text-status-busy-fg"
                >
                  {hostName(id)}
                </span>
              ))}
            </>
          ) : job.status === "queued" ? (
            <span>
              {job.target_hosts.length > 0
                ? `Waiting for ${job.target_hosts.map(hostName).join(", ")}`
                : `Waiting for ${meta.emptyWaitLabel}`}
            </span>
          ) : job.status === "running" ? (
            <span>Scheduling tasks…</span>
          ) : duration ? (
            <span>
              {job.status === "succeeded" ? "Finished" : job.status === "failed" ? "Failed" : "Cancelled"} in {duration}
            </span>
          ) : null}
        </div>
        {job.error && (
          <span className="inline-flex max-w-full items-center gap-1 truncate text-destructive" title={job.error}>
            <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
            <span className="truncate">{job.error}</span>
          </span>
        )}
      </div>

      {reclaimDeadline != null && (
        <ReclaimCountdownBanner deadlineAt={reclaimDeadline} />
      )}
    </Link>
  )
}

function JobsList({ jobs }: { jobs: Job[] }) {
  const [filter, setFilter] = useState<Filter>("all")
  const counts = useMemo(
    () => Object.fromEntries(FILTERS.map((f) => [f.id, jobs.filter((job) => f.match(job.status)).length])) as Record<Filter, number>,
    [jobs],
  )
  const match = FILTERS.find((f) => f.id === filter)?.match ?? (() => true)
  const visible = jobs.filter((job) => match(job.status))

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Jobs</h1>
          <p className="text-sm text-muted-foreground tabular">
            {jobs.length} {jobs.length === 1 ? "job" : "jobs"} · {counts.active} active
          </p>
        </div>
        <Link to="/jobs/new" className={buttonVariants({ variant: "outline" })}>
          <Plus data-icon="inline-start" />
          New job
        </Link>
      </div>
      <ActiveSessionsSection />
      <div className="flex flex-col gap-3">
        <div role="tablist" aria-label="Filter jobs" className="flex w-fit gap-0.5 rounded-lg bg-muted/60 p-0.5 ring-1 ring-border ring-inset">
          {FILTERS.map((f) => (
            <button
              key={f.id}
              type="button"
              role="tab"
              aria-selected={filter === f.id}
              onClick={() => setFilter(f.id)}
              className={cn(
                "inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/40",
                filter === f.id ? "bg-card text-foreground shadow-xs ring-1 ring-border" : "text-muted-foreground hover:text-foreground",
              )}
            >
              {f.label}
              <span className="text-[11px] text-muted-foreground tabular">{counts[f.id]}</span>
            </button>
          ))}
        </div>
        {visible.length === 0 ? (
          <div className={surface}>
            <EmptyState icon={<ListFilter />} title={`No ${filter} jobs`} description="Try another filter." />
          </div>
        ) : (
          visible.map((job) => <JobRow key={job.id} job={job} />)
        )}
      </div>
    </div>
  )
}

export function JobsPage() {
  const dashboard = useDashboard()
  const { jobs, retryNow } = dashboard
  const list = useMemo(() => sortedJobs(jobs.jobs), [jobs.jobs])
  const block = coordinatorBlock(dashboard)

  if (block) return <CoordinatorError block={block} onRetry={retryNow} />

  return (
    <Skeleton data={list} sample={sampleJobs} label="Loading jobs">
      {(items) =>
        items.length === 0 ? (
          <EmptyState
            size="page"
            tone="brand"
            icon={<Clapperboard />}
            title="No jobs yet"
            description="Launch Blender renders, interactive GPU sessions, multi-node clusters, scripts, Docker AI containers, UE5 MRQ, or Unity builds across your online GPU hosts."
            action={
              <Link to="/jobs/new" className={buttonVariants({ variant: "brand", size: "lg" })}>
                <Plus data-icon="inline-start" />
                Submit a job
              </Link>
            }
          />
        ) : (
          <JobsList jobs={items} />
        )
      }
    </Skeleton>
  )
}
