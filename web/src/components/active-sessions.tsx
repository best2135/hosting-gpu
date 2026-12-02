import { Clock, Cpu, ExternalLink, Globe, LoaderCircle, Server, Square, TriangleAlert } from "lucide-react"
import { useMemo, useState } from "react"
import { Link } from "react-router"
import { useDashboard } from "@/app/dashboard-context"
import { ReclaimCountdownBanner } from "@/components/reclaim-banner"
import { Button, buttonVariants } from "@/components/ui/button"
import { cancelJob } from "@/lib/api"
import { formatDuration } from "@/lib/format"
import { activeSessions, type ActiveSession } from "@/lib/jobs-store"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { sessionGpuDescription, sessionRuntimeLabel } from "@/lib/workloads"

function ElapsedTime({ startedAt }: { startedAt: number }) {
  const now = useNow(1_000)
  return <span className="tabular">{formatDuration(Math.max(0, now - startedAt))}</span>
}

function ActiveSessionCard({ session, canStop }: { session: ActiveSession; canStop: boolean }) {
  const { hosts } = useDashboard()
  const [stopping, setStopping] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const { job, task } = session
  const host = task.host ? hosts?.get(task.host)?.host : undefined
  const hostName = host?.spec.hostname ?? (task.host ? task.host.slice(0, 8) : "Assigning…")
  const runtimeLabel =
    task.payload.engine === "session" ? sessionRuntimeLabel(task.payload.runtime) : "Session"
  const gpuInfo = sessionGpuDescription(task, host)
  const ready = task.endpoint_url != null
  const reclaiming = task.reclaim_deadline_at != null

  const onStop = () => {
    setStopping(true)
    setError(null)
    cancelJob(job.id).catch((err: unknown) => {
      setStopping(false)
      setError(err instanceof Error ? err.message : String(err))
    })
  }

  return (
    <div
      className={cn(
        "flex flex-col gap-3 rounded-xl bg-card p-4 text-card-foreground ring-1 ring-inset transition-shadow",
        reclaiming
          ? "ring-amber-500/45"
          : ready
            ? "ring-teal-500/35"
            : "ring-foreground/10",
      )}
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="inline-flex items-center gap-1 rounded-full bg-teal-500/12 px-2 py-0.5 text-[11px] font-medium text-teal-700 ring-1 ring-teal-500/25 ring-inset dark:text-teal-300">
              <Globe aria-hidden className="size-3" />
              {runtimeLabel}
            </span>
            {ready ? (
              <span className="inline-flex items-center gap-1.5 rounded-full bg-status-idle/12 px-2 py-0.5 text-[11px] font-medium text-status-idle-fg ring-1 ring-status-idle/25 ring-inset">
                <span aria-hidden className="size-1.5 rounded-full bg-status-idle" />
                Ready
              </span>
            ) : (
              <span className="inline-flex items-center gap-1 rounded-full bg-status-busy/12 px-2 py-0.5 text-[11px] font-medium text-status-busy-fg ring-1 ring-status-busy/25 ring-inset">
                <LoaderCircle aria-hidden className="size-3 animate-spin motion-reduce:animate-none" />
                Starting
              </span>
            )}
          </div>
          <h3 className="mt-1.5 truncate text-sm font-semibold tracking-tight">
            <Link to={`/jobs/${job.id}`} className="underline-offset-2 hover:underline">
              {job.name}
            </Link>
          </h3>
          <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              <Server aria-hidden className="size-3.5 shrink-0" />
              {task.host ? (
                <Link to={`/hosts/${task.host}`} className="font-medium text-foreground/90 underline-offset-2 hover:underline">
                  {hostName}
                </Link>
              ) : (
                <span>{hostName}</span>
              )}
            </span>
            <span className="inline-flex items-center gap-1">
              <Cpu aria-hidden className="size-3.5 shrink-0" />
              <span className="truncate">{gpuInfo}</span>
            </span>
            <span className="inline-flex items-center gap-1">
              <Clock aria-hidden className="size-3.5 shrink-0" />
              <ElapsedTime startedAt={task.started_at ?? job.created_at} />
            </span>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {ready && task.endpoint_url ? (
            <a
              href={task.endpoint_url}
              target="_blank"
              rel="noopener noreferrer"
              className={buttonVariants({ size: "sm" })}
            >
              <ExternalLink data-icon="inline-start" />
              Open Session
            </a>
          ) : (
            <Button type="button" variant="secondary" size="sm" disabled focusableWhenDisabled>
              <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
              Starting container…
            </Button>
          )}

          {canStop && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={onStop}
              disabled={stopping}
              focusableWhenDisabled
              className="text-destructive hover:bg-destructive/10 hover:text-destructive"
            >
              {stopping ? (
                <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
              ) : (
                <Square data-icon="inline-start" />
              )}
              {stopping ? "Stopping…" : "Stop Session"}
            </Button>
          )}
        </div>
      </div>

      {reclaiming && task.reclaim_deadline_at != null && (
        <ReclaimCountdownBanner deadlineAt={task.reclaim_deadline_at} hostLabel={hostName} />
      )}

      {error && (
        <p role="alert" className="flex items-center gap-1 text-xs text-destructive">
          <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
          {error}
        </p>
      )}
    </div>
  )
}

export function ActiveSessionsSection({ className }: { className?: string }) {
  const { jobs, me } = useDashboard()
  const sessions = useMemo(() => activeSessions(jobs), [jobs])

  if (sessions.length === 0) return null

  return (
    <section aria-label="Active Sessions" className={cn("flex flex-col gap-3", className)}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h2 className="text-sm font-semibold tracking-tight">Active Sessions</h2>
          <span className="inline-flex h-5 min-w-5 items-center justify-center rounded-full bg-teal-500/15 px-1.5 text-[11px] font-semibold text-teal-700 tabular dark:text-teal-300">
            {sessions.length}
          </span>
        </div>
        <Link
          to="/jobs/new?tab=session"
          className="text-xs font-medium text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
        >
          Launch another session →
        </Link>
      </div>
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
        {sessions.map((session) => (
          <ActiveSessionCard
            key={session.task.id}
            session={session}
            canStop={me.status === "ok" && me.data.login === session.job.submitter}
          />
        ))}
      </div>
    </section>
  )
}
