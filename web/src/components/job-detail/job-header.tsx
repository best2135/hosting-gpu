import { Download, TriangleAlert, UserRound } from "lucide-react"
import { useMemo } from "react"
import { CancelJobButton } from "@/components/cancel-job-button"
import { JobStatusBadge } from "@/components/job-status-badge"
import { WorkloadBadge } from "@/components/workload-badge"
import { buttonVariants } from "@/components/ui/button"
import { Callout } from "@/components/ui/callout"
import { Progress } from "@/components/ui/progress"
import { surface } from "@/components/ui/section-card"
import type { Job } from "@/gen/Job"
import type { Task } from "@/gen/Task"
import { formatAgo, formatDuration } from "@/lib/format"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { jobProgress, jobSpecDetailParts } from "@/lib/workloads"
import { outputsZipUrl } from "./artifact-urls"

const INDICATOR_TONE: Record<Job["status"], string> = {
  succeeded: "[&_[data-slot=progress-indicator]]:bg-status-idle",
  failed: "[&_[data-slot=progress-indicator]]:bg-destructive",
  cancelled: "[&_[data-slot=progress-indicator]]:bg-muted-foreground",
  queued: "[&_[data-slot=progress-indicator]]:bg-brand",
  running: "[&_[data-slot=progress-indicator]]:bg-brand",
}

function CreatedAge({ at }: { at: number }) {
  const now = useNow(15_000)
  return <span title={new Date(at).toLocaleString()}>{formatAgo(at, now)}</span>
}

function Meta({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-[11px] text-muted-foreground">{label}</dt>
      <dd className="mt-0.5 truncate text-xs font-medium tabular">{children}</dd>
    </div>
  )
}

export function JobHeader({
  job,
  tasks,
  hasOutputs,
  canCancel,
}: {
  job: Job
  tasks: readonly Task[]
  hasOutputs: boolean
  canCancel: boolean
}) {
  const progress = useMemo(() => jobProgress(job, tasks), [job, tasks])
  const detailParts = useMemo(() => jobSpecDetailParts(job.spec), [job.spec])
  const duration = job.finished_at != null ? formatDuration(job.finished_at - job.created_at) : null
  const isSession = job.spec.engine === "session"

  return (
    <div className={cn(surface, "flex flex-col gap-4 p-4 sm:p-5")}>
      <div className="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <WorkloadBadge engine={job.spec.engine} />
            <JobStatusBadge status={job.status} className="h-5 px-2 text-[11px]" />
          </div>
          <h1 className="mt-2 truncate text-2xl font-semibold tracking-tight">{job.name}</h1>
          <div className="mt-1.5 flex flex-wrap gap-1.5">
            {detailParts.map((part) => (
              <span key={part} className="rounded-md bg-muted px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground tabular">
                {part}
              </span>
            ))}
          </div>
        </div>
        <div className="flex flex-wrap items-start gap-2">
          {hasOutputs && (
            <a href={outputsZipUrl(job.id)} download className={buttonVariants({ variant: "outline" })}>
              <Download data-icon="inline-start" />
              Download all
            </a>
          )}
          {canCancel && !isSession && <CancelJobButton job={job} />}
        </div>
      </div>

      <dl className="grid grid-cols-2 gap-3 border-t pt-3 sm:grid-cols-4">
        <Meta label="Submitter">
          <span className="inline-flex items-center gap-1">
            <UserRound aria-hidden className="size-3 text-muted-foreground" />
            {job.submitter}
          </span>
        </Meta>
        <Meta label="Created">
          <CreatedAge at={job.created_at} />
        </Meta>
        <Meta label="Tasks">
          {job.tasks_succeeded} / {job.tasks_total} succeeded
        </Meta>
        <Meta label="Duration">{duration ?? (job.status === "queued" ? "Queued" : "In progress")}</Meta>
      </dl>

      <Progress
        value={progress.pct}
        getAriaValueText={() => progress.ariaText}
        className={cn("gap-1.5 [&_[data-slot=progress-track]]:h-1.5", INDICATOR_TONE[job.status])}
      >
        <span className="text-xs font-medium text-muted-foreground tabular">
          {job.frames_total > 0 || isSession ? progress.label : `${progress.label} succeeded`}
        </span>
        <span className="ml-auto text-xs font-semibold tabular">{progress.pct}%</span>
      </Progress>

      {job.error && (
        <Callout role="alert" tone="danger" icon={<TriangleAlert />}>
          {job.error}
        </Callout>
      )}
    </div>
  )
}
