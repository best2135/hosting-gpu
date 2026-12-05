import { Clock, Cpu, Globe, HardDrive, Network, Server } from "lucide-react"
import { Link } from "react-router"
import { useDashboard } from "@/app/dashboard-context"
import { CancelJobButton } from "@/components/cancel-job-button"
import { Elapsed } from "@/components/elapsed"
import { ReclaimCountdownBanner } from "@/components/reclaim-banner"
import { SessionOpenButton } from "@/components/session-open-button"
import { CopyButton } from "@/components/ui/copy-button"
import { surface } from "@/components/ui/section-card"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import type { Job } from "@/gen/Job"
import type { Task } from "@/gen/Task"
import { coordinatorHttpUrl } from "@/lib/coordinator-url"
import { isJobActive } from "@/lib/jobs-store"
import { cn } from "@/lib/utils"
import { sessionGpuDescription, sessionRuntimeLabel, swarmPath } from "@/lib/workloads"

export function SessionPanel({
  job,
  tasks,
  getHost,
  hostLabel,
  canCancel,
}: {
  job: Job
  tasks: Task[]
  getHost: (id: HostId) => Host | undefined
  hostLabel: (id: HostId) => string
  canCancel: boolean
}) {
  const { coordinator } = useDashboard()
  if (job.spec.engine !== "session") return null
  const active = isJobActive(job.status)
  const readyCount = tasks.filter((t) => t.endpoint_url != null).length
  const ready = readyCount > 0
  // A reclaiming replica needs the banner most, then a ready one for the host details.
  const task =
    tasks.find((t) => t.reclaim_deadline_at != null) ?? tasks.find((t) => t.endpoint_url != null) ?? tasks[0]
  const host = task?.host ? getHost(task.host) : undefined
  const reclaiming = task?.reclaim_deadline_at != null
  const swarm = swarmPath(job)
  const url = swarm ? (ready ? swarm : null) : task?.endpoint_url

  return (
    <section
      aria-label="Interactive Session"
      className={cn(
        surface,
        "relative flex flex-col gap-4 overflow-hidden p-4 sm:p-5",
        reclaiming ? "ring-status-paused/50" : ready && active ? "ring-brand/35" : undefined,
      )}
    >
      {ready && active && (
        <span aria-hidden className="pointer-events-none absolute inset-x-0 top-0 h-px bg-linear-to-r from-transparent via-brand/70 to-transparent" />
      )}
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div className="flex min-w-0 items-center gap-3">
          <span
            className={cn(
              "grid size-10 shrink-0 place-items-center rounded-xl ring-1 ring-inset",
              ready && active ? "bg-brand/12 text-brand ring-brand/25" : "bg-muted text-muted-foreground ring-border",
            )}
          >
            <Globe aria-hidden className="size-5" />
          </span>
          <div className="min-w-0">
            <p className="flex flex-wrap items-center gap-2 text-sm font-semibold">
              {sessionRuntimeLabel(job.spec.runtime)}
              <span className="truncate rounded-md bg-muted px-1.5 py-0.5 font-mono text-[11px] font-normal text-muted-foreground">
                {job.spec.image}:{job.spec.port}
              </span>
            </p>
            <div className="mt-1 flex flex-wrap items-center gap-x-3.5 gap-y-1 text-xs text-muted-foreground">
              {swarm && (
                <span className="inline-flex items-center gap-1.5">
                  <Network aria-hidden className="size-3.5 shrink-0" />
                  {readyCount}/{tasks.length} replicas ready
                </span>
              )}
              <span className="inline-flex items-center gap-1.5">
                <Server aria-hidden className="size-3.5 shrink-0" />
                {task?.host ? (
                  <Link to={`/hosts/${task.host}`} className="font-medium text-foreground underline-offset-2 hover:underline">
                    {hostLabel(task.host)}
                  </Link>
                ) : (
                  "Waiting for host…"
                )}
              </span>
              <span className="inline-flex items-center gap-1.5">
                <Cpu aria-hidden className="size-3.5 shrink-0" />
                {task ? sessionGpuDescription(task, host) : job.spec.use_gpu ? "GPU" : "CPU only"}
              </span>
              {active && task?.started_at != null && (
                <span className="inline-flex items-center gap-1.5">
                  <Clock aria-hidden className="size-3.5 shrink-0" />
                  <Elapsed since={task.started_at} />
                </span>
              )}
              {job.spec.persist_workspace && (
                <span className="inline-flex items-center gap-1.5">
                  <HardDrive aria-hidden className="size-3.5 shrink-0" />
                  /workspace persists
                </span>
              )}
            </div>
          </div>
        </div>

        {active && (
          <div className="flex flex-wrap items-start gap-2">
            <SessionOpenButton url={url} />
            {canCancel && <CancelJobButton job={job} />}
          </div>
        )}
      </div>

      {swarm && active && (
        <div className="flex min-w-0 items-center gap-2 rounded-lg bg-muted/60 px-3 py-2 text-xs">
          <span className="shrink-0 text-muted-foreground">Swarm endpoint</span>
          <span className="min-w-0 flex-1 truncate font-mono">{coordinatorHttpUrl(coordinator) + swarm}</span>
          <CopyButton value={coordinatorHttpUrl(coordinator) + swarm} />
        </div>
      )}

      {task?.reclaim_deadline_at != null && (
        <ReclaimCountdownBanner deadlineAt={task.reclaim_deadline_at} hostLabel={task.host ? hostLabel(task.host) : undefined} />
      )}
    </section>
  )
}
