import { ArrowUpRight, Clock, Cpu, Globe, Server } from "lucide-react"
import { useMemo } from "react"
import { Link } from "react-router"
import { useDashboard } from "@/app/dashboard-context"
import { CancelJobButton } from "@/components/cancel-job-button"
import { Elapsed } from "@/components/elapsed"
import { ReclaimCountdownBanner } from "@/components/reclaim-banner"
import { SessionOpenButton } from "@/components/session-open-button"
import { Section, surface } from "@/components/ui/section-card"
import { activeSessions, type ActiveSession } from "@/lib/jobs-store"
import { cn } from "@/lib/utils"
import { sessionGpuDescription, sessionRuntimeLabel } from "@/lib/workloads"

function ActiveSessionCard({ session, canStop }: { session: ActiveSession; canStop: boolean }) {
  const { hosts } = useDashboard()
  const { job, task } = session
  const host = task.host ? hosts?.get(task.host)?.host : undefined
  const hostName = host?.spec.hostname ?? (task.host ? task.host.slice(0, 8) : "Assigning…")
  const ready = task.endpoint_url != null
  const reclaiming = task.reclaim_deadline_at != null

  return (
    <div
      className={cn(
        surface,
        "flex flex-col gap-3 p-4",
        reclaiming ? "ring-status-paused/50" : ready ? "ring-brand/30" : undefined,
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 flex-1 items-center gap-3">
          <span
            className={cn(
              "relative grid size-9 shrink-0 place-items-center rounded-lg",
              ready ? "bg-brand/12 text-brand" : "bg-muted text-muted-foreground",
            )}
          >
            <Globe aria-hidden className="size-4" />
            <span
              aria-hidden
              className={cn(
                "absolute -top-0.5 -right-0.5 size-2.5 rounded-full ring-2 ring-card",
                ready ? "bg-status-idle" : "animate-pulse bg-status-busy motion-reduce:animate-none",
              )}
            />
          </span>
          <div className="min-w-0">
            <h3 className="flex items-center gap-2 text-sm font-semibold tracking-tight">
              <Link to={`/jobs/${job.id}`} className="truncate underline-offset-2 hover:underline">
                {job.name}
              </Link>
              <span className="shrink-0 rounded-md bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                {task.payload.engine === "session" ? sessionRuntimeLabel(task.payload.runtime) : "Session"}
              </span>
            </h3>
            <div className="mt-0.5 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-xs text-muted-foreground">
              <span className="inline-flex items-center gap-1">
                <Server aria-hidden className="size-3 shrink-0" />
                {task.host ? (
                  <Link to={`/hosts/${task.host}`} className="font-medium text-foreground/90 underline-offset-2 hover:underline">
                    {hostName}
                  </Link>
                ) : (
                  hostName
                )}
              </span>
              <span className="inline-flex min-w-0 items-center gap-1">
                <Cpu aria-hidden className="size-3 shrink-0" />
                <span className="truncate">{sessionGpuDescription(task, host)}</span>
              </span>
              <span className="inline-flex items-center gap-1">
                <Clock aria-hidden className="size-3 shrink-0" />
                <Elapsed since={task.started_at ?? job.created_at} />
              </span>
            </div>
          </div>
        </div>
        <div className="flex flex-wrap items-start gap-2">
          <SessionOpenButton url={task.endpoint_url} size="sm" />
          {canStop && <CancelJobButton job={job} size="sm" />}
        </div>
      </div>
      {task.reclaim_deadline_at != null && (
        <ReclaimCountdownBanner deadlineAt={task.reclaim_deadline_at} hostLabel={hostName} />
      )}
    </div>
  )
}

export function ActiveSessionsSection({ className }: { className?: string }) {
  const { jobs, me } = useDashboard()
  const sessions = useMemo(() => activeSessions(jobs), [jobs])

  if (sessions.length === 0) return null

  return (
    <Section
      title="Active sessions"
      count={sessions.length}
      className={className}
      action={
        <Link
          to="/jobs/new?tab=session"
          className="inline-flex items-center gap-1 text-xs font-medium text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
        >
          Launch session
          <ArrowUpRight aria-hidden className="size-3.5" />
        </Link>
      }
    >
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
        {sessions.map((session) => (
          <ActiveSessionCard
            key={session.task.id}
            session={session}
            canStop={me.status === "ok" && me.data.login === session.job.submitter}
          />
        ))}
      </div>
    </Section>
  )
}
