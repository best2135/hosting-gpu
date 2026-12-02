import { Dialog } from "@base-ui/react/dialog"
import {
  ArrowLeft,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  Clock,
  Cpu,
  Download,
  ExternalLink,
  FileImage,
  FileText,
  Film,
  Globe,
  HardDrive,
  LoaderCircle,
  Maximize2,
  Network,
  RotateCcw,
  SearchX,
  Server,
  Square,
  Terminal,
  TriangleAlert,
  X,
  XCircle,
} from "lucide-react"
import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { Link, useParams } from "react-router"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { JobStatusBadge, TaskStatusBadge } from "@/components/job-status-badge"
import { ReclaimCountdownBanner } from "@/components/reclaim-banner"
import { WorkloadBadge } from "@/components/workload-badge"
import { Button, buttonVariants } from "@/components/ui/button"
import { Progress } from "@/components/ui/progress"
import type { Artifact } from "@/gen/Artifact"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import type { Job } from "@/gen/Job"
import type { JobDetail } from "@/gen/JobDetail"
import type { Task } from "@/gen/Task"
import type { TaskId } from "@/gen/TaskId"
import { cancelJob, fetchJobDetail, HttpError } from "@/lib/api"
import { formatAgo, formatBytes, formatDuration } from "@/lib/format"
import {
  artifactFileName,
  isPreviewableImage,
  isPreviewableText,
  isPreviewableVideo,
} from "@/lib/frames"
import { isJobActive, tasksForJob } from "@/lib/jobs-store"
import { sampleJobDetail } from "@/lib/samples"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import {
  earliestReclaimDeadline,
  jobProgress,
  jobSpecDetailParts,
  sessionGpuDescription,
  sessionRuntimeLabel,
  taskHasFrames,
  taskPayloadLabel,
  taskProgressPct,
  taskProgressText,
  taskReservesWholeHost,
} from "@/lib/workloads"

const MAX_INLINE_TEXT_CHARS = 120_000

function Section({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="flex flex-col gap-3">
      <div className="flex min-h-8 flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-semibold tracking-tight">{title}</h2>
        {action}
      </div>
      {children}
    </section>
  )
}

function CreatedAge({ at }: { at: number }) {
  const now = useNow(15_000)
  return <span title={new Date(at).toLocaleString()}>{formatAgo(at, now)}</span>
}

function blobUrl(artifact: Artifact, mode: "inline" | "download" = "inline"): string {
  const fileName = artifactFileName(artifact.rel_path)
  const base = `/api/blobs/${encodeURIComponent(artifact.hash)}?name=${encodeURIComponent(fileName)}`
  return mode === "inline" ? `${base}&inline=1` : base
}

function artifactTitle(artifact: Artifact): string {
  return artifact.frame != null
    ? `Frame ${String(artifact.frame).padStart(5, "0")}`
    : artifactFileName(artifact.rel_path)
}

function artifactExt(relPath: string): string {
  const dot = relPath.lastIndexOf(".")
  return dot >= 0 ? relPath.slice(dot + 1).toUpperCase() : "FILE"
}

function defaultTaskId(tasks: readonly Task[]): TaskId | null {
  return (
    tasks.find((t) => t.status === "running")?.id ??
    tasks.find((t) => t.status === "failed")?.id ??
    tasks.find((t) => t.status === "assigned")?.id ??
    tasks[0]?.id ??
    null
  )
}

function CancelJobControl({ job, label }: { job: Job; label?: string }) {
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const active = isJobActive(job.status)
  const isSession = job.spec.engine === "session"

  if (pending && !active) {
    setPending(false)
  }

  if (!active) return null

  const onCancel = () => {
    setPending(true)
    setError(null)
    cancelJob(job.id).catch((err: unknown) => {
      setPending(false)
      setError(err instanceof Error ? err.message : String(err))
    })
  }

  return (
    <div className="flex flex-col items-start gap-1 sm:items-end">
      <Button variant="destructive" onClick={onCancel} disabled={pending} focusableWhenDisabled>
        {pending ? (
          <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
        ) : isSession ? (
          <Square data-icon="inline-start" />
        ) : (
          <XCircle data-icon="inline-start" />
        )}
        {pending ? (isSession ? "Stopping…" : "Cancelling…") : (label ?? (isSession ? "Stop Session" : "Cancel job"))}
      </Button>
      {error && (
        <p role="alert" className="flex items-center gap-1 text-xs text-destructive">
          <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
          {error}
        </p>
      )}
    </div>
  )
}

function SessionElapsed({ startedAt }: { startedAt: number }) {
  const now = useNow(1_000)
  return <span className="tabular">{formatDuration(Math.max(0, now - startedAt))}</span>
}

function SessionControlPanel({
  job,
  task,
  host,
  hostLabel,
  canCancel,
}: {
  job: Job
  task: Task | undefined
  host: Host | undefined
  hostLabel: (id: HostId) => string
  canCancel: boolean
}) {
  if (job.spec.engine !== "session") return null
  const active = isJobActive(job.status)
  const ready = task?.endpoint_url != null
  const runtimeLabel = sessionRuntimeLabel(job.spec.runtime)
  const gpuInfo = task ? sessionGpuDescription(task, host) : job.spec.use_gpu ? "GPU" : "CPU only"

  return (
    <section
      aria-label="Interactive Session"
      className={cn(
        "flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-inset sm:p-5",
        task?.reclaim_deadline_at != null
          ? "ring-amber-500/45"
          : ready
            ? "ring-teal-500/35"
            : "ring-foreground/10",
      )}
    >
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0 flex-1 space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <span className="inline-flex items-center gap-1.5 rounded-full bg-teal-500/12 px-2.5 py-0.5 text-xs font-semibold text-teal-700 ring-1 ring-teal-500/25 ring-inset dark:text-teal-300">
              <Globe aria-hidden className="size-3.5" />
              {runtimeLabel}
            </span>
            <span className="rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
              {job.spec.image}:{job.spec.port}
            </span>
            {job.spec.persist_workspace && (
              <span className="inline-flex items-center gap-1 rounded bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                <HardDrive aria-hidden className="size-3" />
                Persistent /workspace
              </span>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-xs text-muted-foreground">
            <span className="inline-flex items-center gap-1.5">
              <Server aria-hidden className="size-3.5 shrink-0" />
              {task?.host ? (
                <Link to={`/hosts/${task.host}`} className="font-medium text-foreground underline-offset-2 hover:underline">
                  {hostLabel(task.host)}
                </Link>
              ) : (
                <span>Waiting for host…</span>
              )}
            </span>
            <span className="inline-flex items-center gap-1.5">
              <Cpu aria-hidden className="size-3.5 shrink-0" />
              <span>{gpuInfo}</span>
            </span>
            {active && task?.started_at != null && (
              <span className="inline-flex items-center gap-1.5">
                <Clock aria-hidden className="size-3.5 shrink-0" />
                Running <SessionElapsed startedAt={task.started_at} />
              </span>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {ready && task?.endpoint_url ? (
            <a
              href={task.endpoint_url}
              target="_blank"
              rel="noopener noreferrer"
              className={buttonVariants({ size: "default" })}
            >
              <ExternalLink data-icon="inline-start" />
              Open Session
            </a>
          ) : active ? (
            <Button type="button" variant="secondary" disabled focusableWhenDisabled>
              <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
              Starting container…
            </Button>
          ) : null}
          {canCancel && active && <CancelJobControl job={job} label="Stop Session" />}
        </div>
      </div>

      {task?.reclaim_deadline_at != null && (
        <ReclaimCountdownBanner
          deadlineAt={task.reclaim_deadline_at}
          hostLabel={task.host ? hostLabel(task.host) : undefined}
        />
      )}
    </section>
  )
}

function distributedGpuSummary(task: Task, host: Host | undefined): string {
  if (task.payload.engine !== "distributed") return "—"
  if (!task.payload.use_gpu) return "CPU only"
  if (task.payload.whole_host) {
    const count = host?.spec.gpus.length ?? 0
    if (count > 1) return `All ${count} GPUs (${host?.spec.gpus[0]?.name ?? "GPU"})`
    if (count === 1) return host?.spec.gpus[0]?.name ?? "1 GPU"
    return "All GPUs"
  }
  if (task.gpu_index != null) {
    const gpu = host?.spec.gpus.find((g) => g.index === task.gpu_index)
    return gpu ? `GPU ${task.gpu_index} · ${gpu.name}` : `GPU ${task.gpu_index}`
  }
  return "GPU"
}

function DistributedGangSection({
  job,
  tasks,
  selectedTaskId,
  onSelect,
  hostLabel,
  getHost,
}: {
  job: Job
  tasks: readonly Task[]
  selectedTaskId: TaskId | null
  onSelect: (id: TaskId) => void
  hostLabel: (id: HostId) => string
  getHost: (id: HostId) => Host | undefined
}) {
  if (job.spec.engine !== "distributed") return null

  const rankTasks = [...tasks]
    .filter((t): t is Task & { payload: Extract<Task["payload"], { engine: "distributed" }> } => t.payload.engine === "distributed")
    .sort((a, b) => a.payload.node_rank - b.payload.node_rank)

  const masterTask = rankTasks.find((t) => t.payload.node_rank === 0) ?? rankTasks[0]
  const masterAddr = masterTask?.payload.master_addr?.trim() || ""
  const masterPort = masterTask?.payload.master_port ?? job.spec.master_port
  const worldSize = masterTask?.payload.world_size ?? job.spec.nodes
  const rendezvous = masterAddr ? `${masterAddr}:${masterPort}` : `Pending gang placement (:${masterPort})`

  return (
    <Section
      title={`Distributed Gang (${worldSize} ${worldSize === 1 ? "node" : "nodes"})`}
      action={
        <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <span className="inline-flex items-center gap-1.5 rounded-md bg-muted/60 px-2 py-1 font-mono text-[11px] text-foreground ring-1 ring-border ring-inset">
            <Network aria-hidden className="size-3.5 text-fuchsia-500" />
            MASTER_ADDR:MASTER_PORT = {rendezvous}
          </span>
          <span className="rounded-md bg-muted/60 px-2 py-1 font-mono text-[11px] ring-1 ring-border ring-inset tabular">
            WORLD_SIZE = {worldSize}
          </span>
        </div>
      }
    >
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
        {rankTasks.map((task) => {
          const rank = task.payload.node_rank
          const isMaster = rank === 0
          const selected = task.id === selectedTaskId
          const host = task.host ? getHost(task.host) : undefined
          const pct = taskProgressPct(task)
          const progressText = taskProgressText(task)

          return (
            <div
              key={task.id}
              role="button"
              tabIndex={0}
              aria-pressed={selected}
              onClick={() => onSelect(task.id)}
              onKeyDown={(event) => {
                if (event.key === "Enter" || event.key === " ") {
                  event.preventDefault()
                  onSelect(task.id)
                }
              }}
              className={cn(
                "flex cursor-pointer flex-col gap-2.5 rounded-xl bg-card p-3.5 text-left ring-1 transition-all outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
                selected
                  ? "bg-brand/6 ring-brand/60"
                  : isMaster
                    ? "ring-fuchsia-500/30 hover:ring-fuchsia-500/50"
                    : "ring-foreground/10 hover:ring-foreground/25",
              )}
            >
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5">
                  <span className="text-xs font-semibold tracking-tight">
                    {isMaster ? "Rank 0 (Master)" : `Rank ${rank}`}
                  </span>
                  {isMaster && (
                    <span className="rounded bg-fuchsia-500/15 px-1.5 py-0.5 text-[10px] font-semibold text-fuchsia-700 dark:text-fuchsia-300">
                      Master
                    </span>
                  )}
                </div>
                <TaskStatusBadge status={task.status} className="h-5 px-2 text-[11px]" />
              </div>

              <div className="flex flex-col gap-1 text-xs text-muted-foreground">
                <div className="flex items-center gap-1.5">
                  <Server aria-hidden className="size-3.5 shrink-0" />
                  {task.host ? (
                    <Link
                      to={`/hosts/${task.host}`}
                      onClick={(event) => event.stopPropagation()}
                      className="truncate font-medium text-foreground underline-offset-2 hover:underline"
                    >
                      {hostLabel(task.host)}
                    </Link>
                  ) : (
                    <span>Unassigned (waiting for gang)</span>
                  )}
                </div>
                <div className="flex items-center gap-1.5">
                  <Cpu aria-hidden className="size-3.5 shrink-0" />
                  <span className="truncate">{distributedGpuSummary(task, host)}</span>
                </div>
              </div>

              <div className="flex items-center gap-2 pt-0.5">
                <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-muted">
                  <div
                    className={cn(
                      "h-full rounded-full transition-[width] duration-300",
                      task.status === "succeeded"
                        ? "bg-status-idle"
                        : task.status === "failed"
                          ? "bg-destructive"
                          : task.status === "cancelled"
                            ? "bg-muted-foreground"
                            : "bg-brand",
                    )}
                    style={{ width: `${pct}%` }}
                  />
                </div>
                <span className="text-[11px] font-medium text-muted-foreground tabular">{progressText}</span>
              </div>

              {task.reclaim_deadline_at != null && (
                <ReclaimCountdownBanner
                  deadlineAt={task.reclaim_deadline_at}
                  hostLabel={task.host ? hostLabel(task.host) : undefined}
                />
              )}

              {task.error && (
                <p className="truncate text-[11px] text-destructive" title={task.error}>
                  {task.error}
                </p>
              )}
            </div>
          )
        })}
      </div>
    </Section>
  )
}

function TaskTable({
  tasks,
  selectedTaskId,
  onSelect,
  hostLabel,
}: {
  tasks: readonly Task[]
  selectedTaskId: TaskId | null
  onSelect: (id: TaskId) => void
  hostLabel: (id: HostId) => string
}) {
  const frameBased = tasks.some((t) => taskHasFrames(t.payload))

  return (
    <div className="overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10">
      <div className="overflow-x-auto">
        <table className="w-full min-w-[680px] border-collapse text-left text-xs">
          <thead>
            <tr className="border-b bg-muted/40 text-[11px] font-medium tracking-wide text-muted-foreground uppercase">
              <th className="py-2.5 pr-3 pl-4">Task</th>
              <th className="px-3 py-2.5">{frameBased ? "Frames" : "Slice"}</th>
              <th className="px-3 py-2.5">Status</th>
              <th className="px-3 py-2.5">Host / GPU</th>
              <th className="px-3 py-2.5">Attempt</th>
              <th className="px-3 py-2.5">Progress</th>
              <th className="py-2.5 pr-4 pl-3">Error</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-border/70">
            {tasks.map((task) => {
              const selected = task.id === selectedTaskId
              const pct = taskProgressPct(task)
              const progressText = taskProgressText(task)
              const failedHosts = task.failed_on.map(hostLabel)
              const wholeHost = taskReservesWholeHost(task.payload)

              return (
                <tr
                  key={task.id}
                  onClick={() => onSelect(task.id)}
                  className={cn(
                    "cursor-pointer transition-colors",
                    selected ? "bg-brand/8" : "hover:bg-muted/40",
                  )}
                >
                  <td className="py-2.5 pr-3 pl-4 font-mono font-medium whitespace-nowrap">
                    <button
                      type="button"
                      onClick={(event) => {
                        event.stopPropagation()
                        onSelect(task.id)
                      }}
                      aria-pressed={selected}
                      className={cn(
                        "inline-flex items-center gap-1.5 rounded px-1.5 py-0.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring",
                        selected && "bg-brand/15 text-brand",
                      )}
                    >
                      #{task.index}
                    </button>
                  </td>
                  <td className="px-3 py-2.5 font-mono whitespace-nowrap tabular">
                    {taskPayloadLabel(task.payload)}
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <TaskStatusBadge status={task.status} className="h-5 px-2 text-[11px]" />
                      {task.endpoint_url && (
                        <a
                          href={task.endpoint_url}
                          target="_blank"
                          rel="noopener noreferrer"
                          onClick={(event) => event.stopPropagation()}
                          className="inline-flex items-center gap-1 rounded bg-teal-500/12 px-1.5 py-0.5 text-[10px] font-medium text-teal-700 ring-1 ring-teal-500/25 ring-inset hover:bg-teal-500/20 dark:text-teal-300"
                        >
                          <ExternalLink aria-hidden className="size-2.5" />
                          Open
                        </a>
                      )}
                      {task.reclaim_deadline_at != null && (
                        <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[10px] font-semibold text-amber-800 ring-1 ring-amber-500/35 ring-inset dark:text-amber-200">
                          Reclaiming
                        </span>
                      )}
                    </div>
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap">
                    {task.host ? (
                      <div className="flex flex-wrap items-center gap-1.5">
                        <Link
                          to={`/hosts/${task.host}`}
                          onClick={(event) => event.stopPropagation()}
                          className="font-medium text-foreground underline-offset-2 hover:underline"
                        >
                          {hostLabel(task.host)}
                        </Link>
                        {wholeHost ? (
                          <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                            All GPUs
                          </span>
                        ) : task.gpu_index != null ? (
                          <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                            GPU {task.gpu_index}
                          </span>
                        ) : null}
                      </div>
                    ) : (
                      <span className="text-muted-foreground">—</span>
                    )}
                    {failedHosts.length > 0 && (
                      <p
                        className="mt-0.5 flex items-center gap-1 text-[11px] text-status-paused-fg"
                        title={`Failed on: ${failedHosts.join(", ")}`}
                      >
                        <RotateCcw aria-hidden className="size-3 shrink-0" />
                        retried after {failedHosts.join(", ")}
                      </p>
                    )}
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap tabular text-muted-foreground">
                    {task.attempt}/{task.max_attempts}
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap">
                    <div className="flex min-w-28 items-center gap-2">
                      <div className="h-1.5 w-16 overflow-hidden rounded-full bg-muted">
                        <div
                          className={cn(
                            "h-full rounded-full transition-[width] duration-300",
                            task.status === "succeeded"
                              ? "bg-status-idle"
                              : task.status === "failed"
                                ? "bg-destructive"
                                : task.status === "cancelled"
                                  ? "bg-muted-foreground"
                                  : "bg-brand",
                          )}
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                      <span className="tabular text-muted-foreground">{progressText}</span>
                    </div>
                  </td>
                  <td className="max-w-xs py-2.5 pr-4 pl-3">
                    {task.error ? (
                      <span className="block truncate text-destructive" title={task.error}>
                        {task.error}
                      </span>
                    ) : (
                      <span className="text-muted-foreground">—</span>
                    )}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </div>
  )
}

function logLineTone(line: string): string {
  if (/\b(error|failed|illegal address|out of memory)\b/i.test(line)) return "text-red-400"
  if (/\bsaved:/i.test(line) || /\bsucceeded\b/i.test(line)) return "text-emerald-400"
  return "text-zinc-200"
}

function TaskLogPanel({
  task,
  hostLabel,
  isSample = false,
}: {
  task: Task | null
  hostLabel: (id: HostId) => string
  isSample?: boolean
}) {
  const { jobs, ensureTaskLog } = useDashboard()
  const [follow, setFollow] = useState(true)
  const scrollerRef = useRef<HTMLDivElement>(null)

  const logEntry = task && !isSample ? jobs.taskLogs.get(task.id) : undefined
  const lines = logEntry?.lines ?? []

  useEffect(() => {
    if (!task || isSample) return
    ensureTaskLog(task.id)
  }, [task?.id, task?.attempt, isSample, ensureTaskLog, task])

  useEffect(() => {
    if (!follow || !scrollerRef.current) return
    scrollerRef.current.scrollTop = scrollerRef.current.scrollHeight
  }, [lines.length, follow, task?.id])

  const onScroll = () => {
    const el = scrollerRef.current
    if (!el) return
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 28
    setFollow(atBottom)
  }

  return (
    <Section
      title="Task log"
      action={
        task && (
          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span className="font-mono font-medium text-foreground">Task #{task.index}</span>
            <TaskStatusBadge status={task.status} className="h-5 px-2 text-[11px]" />
            {task.host && <span>{hostLabel(task.host)}</span>}
            <span className="tabular">
              {lines.length} {lines.length === 1 ? "line" : "lines"}
            </span>
            <Button
              type="button"
              variant={follow ? "secondary" : "outline"}
              size="xs"
              onClick={() => {
                setFollow(true)
                if (scrollerRef.current) {
                  scrollerRef.current.scrollTop = scrollerRef.current.scrollHeight
                }
              }}
            >
              Follow
            </Button>
          </div>
        )
      }
    >
      <div className="overflow-hidden rounded-xl bg-zinc-950 text-zinc-100 ring-1 ring-foreground/15">
        {!task ? (
          <div className="flex items-center gap-2 px-4 py-8 text-xs text-zinc-400">
            <Terminal aria-hidden className="size-4" />
            Select a task above to inspect its live output.
          </div>
        ) : logEntry?.loading && lines.length === 0 ? (
          <div className="flex items-center gap-2 px-4 py-8 text-xs text-zinc-400">
            <LoaderCircle aria-hidden className="size-4 animate-spin motion-reduce:animate-none" />
            Loading log for task #{task.index}…
          </div>
        ) : lines.length === 0 ? (
          <div className="flex items-center gap-2 px-4 py-8 text-xs text-zinc-400">
            <Terminal aria-hidden className="size-4" />
            {task.status === "queued"
              ? "Waiting for a host to start this task…"
              : "No log lines recorded for this attempt yet."}
          </div>
        ) : (
          <div
            ref={scrollerRef}
            onScroll={onScroll}
            className="max-h-72 overflow-y-auto px-4 py-3 font-mono text-xs leading-5"
          >
            {lines.map((line, index) => (
              <div key={index} className={cn("whitespace-pre-wrap [overflow-wrap:anywhere]", logLineTone(line))}>
                {line}
              </div>
            ))}
          </div>
        )}
      </div>
    </Section>
  )
}

function TextArtifactRow({ artifact }: { artifact: Artifact }) {
  const [expanded, setExpanded] = useState(false)
  const [loading, setLoading] = useState(false)
  const [content, setContent] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const fileName = artifactFileName(artifact.rel_path)

  const toggleExpand = () => {
    const next = !expanded
    setExpanded(next)
    if (next && content === null && !loading) {
      setLoading(true)
      setError(null)
      fetch(blobUrl(artifact, "inline"))
        .then((res) => {
          if (!res.ok) throw new Error(`HTTP ${res.status}`)
          return res.text()
        })
        .then((raw) => {
          const text =
            raw.length > MAX_INLINE_TEXT_CHARS
              ? `${raw.slice(0, MAX_INLINE_TEXT_CHARS)}\n\n… (truncated preview; download for full file)`
              : raw
          setContent(text)
          setLoading(false)
        })
        .catch((err: unknown) => {
          setError(err instanceof Error ? err.message : String(err))
          setLoading(false)
        })
    }
  }

  return (
    <div className="overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10">
      <div className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5">
        <div className="flex min-w-0 items-center gap-2.5">
          <div className="grid size-8 shrink-0 place-items-center rounded-lg bg-muted text-muted-foreground">
            <FileText aria-hidden className="size-4" />
          </div>
          <div className="min-w-0">
            <p className="truncate font-mono text-xs font-medium">{artifact.rel_path}</p>
            <p className="text-[11px] text-muted-foreground tabular">
              {artifactExt(artifact.rel_path)} · {formatBytes(artifact.size_bytes)}
            </p>
          </div>
        </div>
        <div className="flex items-center gap-1.5">
          <Button type="button" variant="outline" size="xs" onClick={toggleExpand} aria-expanded={expanded}>
            {expanded ? <ChevronUp data-icon="inline-start" /> : <ChevronDown data-icon="inline-start" />}
            {expanded ? "Hide preview" : "Preview"}
          </Button>
          <a
            href={blobUrl(artifact, "download")}
            download={fileName}
            aria-label={`Download ${fileName}`}
            className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
          >
            <Download />
          </a>
        </div>
      </div>

      {expanded && (
        <div className="border-t bg-zinc-950 px-4 py-3 text-zinc-100">
          {loading ? (
            <div className="flex items-center gap-2 py-2 text-xs text-zinc-400">
              <LoaderCircle aria-hidden className="size-3.5 animate-spin motion-reduce:animate-none" />
              Loading {fileName}…
            </div>
          ) : error ? (
            <p className="text-xs text-red-400">Couldn&apos;t preview file: {error}</p>
          ) : (
            <pre className="max-h-80 overflow-auto font-mono text-xs leading-5 whitespace-pre-wrap [overflow-wrap:anywhere] text-zinc-200">
              {content}
            </pre>
          )}
        </div>
      )}
    </div>
  )
}

function FrameLightbox({
  artifacts,
  index,
  onIndexChange,
  onClose,
}: {
  artifacts: readonly Artifact[]
  index: number | null
  onIndexChange: (next: number) => void
  onClose: () => void
}) {
  const open = index !== null && artifacts[index] !== undefined
  const artifact = index !== null ? artifacts[index] : undefined
  const total = artifacts.length

  const goPrev = useCallback(() => {
    if (index === null || total <= 1) return
    onIndexChange((index - 1 + total) % total)
  }, [index, total, onIndexChange])

  const goNext = useCallback(() => {
    if (index === null || total <= 1) return
    onIndexChange((index + 1) % total)
  }, [index, total, onIndexChange])

  useEffect(() => {
    if (!open) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "ArrowLeft") goPrev()
      else if (event.key === "ArrowRight") goNext()
    }
    window.addEventListener("keydown", onKeyDown)
    return () => window.removeEventListener("keydown", onKeyDown)
  }, [open, goPrev, goNext])

  return (
    <Dialog.Root open={open} onOpenChange={(nextOpen) => !nextOpen && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/80 backdrop-blur-xs transition-opacity data-ending-style:opacity-0 data-starting-style:opacity-0" />
        <Dialog.Popup className="fixed inset-4 z-50 m-auto flex max-h-[92vh] max-w-5xl flex-col overflow-hidden rounded-2xl bg-card text-card-foreground shadow-2xl ring-1 ring-foreground/15 outline-none sm:inset-8">
          {artifact && index !== null && (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2 border-b px-4 py-3">
                <div className="min-w-0">
                  <Dialog.Title className="truncate text-sm font-semibold">
                    {artifactTitle(artifact)}
                  </Dialog.Title>
                  <Dialog.Description className="truncate text-xs text-muted-foreground tabular">
                    {artifact.rel_path} · {formatBytes(artifact.size_bytes)} · {index + 1} / {total}
                  </Dialog.Description>
                </div>
                <div className="flex items-center gap-1.5">
                  <a
                    href={blobUrl(artifact, "download")}
                    download={artifactFileName(artifact.rel_path)}
                    className={buttonVariants({ variant: "outline", size: "sm" })}
                  >
                    <Download data-icon="inline-start" />
                    Download
                  </a>
                  <Dialog.Close render={<Button variant="ghost" size="icon-sm" aria-label="Close preview" />}>
                    <X />
                  </Dialog.Close>
                </div>
              </div>

              <div className="relative flex min-h-0 flex-1 items-center justify-center bg-zinc-950/90 p-4">
                {total > 1 && (
                  <Button
                    type="button"
                    variant="secondary"
                    size="icon"
                    onClick={goPrev}
                    aria-label="Previous output"
                    className="absolute left-3 z-10 rounded-full opacity-90 shadow-md"
                  >
                    <ChevronLeft />
                  </Button>
                )}

                {isPreviewableImage(artifact.rel_path) ? (
                  <img
                    src={blobUrl(artifact, "inline")}
                    alt={artifactTitle(artifact)}
                    className="max-h-[70vh] max-w-full rounded-lg object-contain"
                  />
                ) : isPreviewableVideo(artifact.rel_path) ? (
                  <video
                    src={blobUrl(artifact, "inline")}
                    controls
                    playsInline
                    className="max-h-[70vh] max-w-full rounded-lg"
                  />
                ) : (
                  <div className="flex flex-col items-center gap-3 rounded-xl bg-card/90 px-8 py-10 text-center">
                    <FileImage aria-hidden className="size-10 text-muted-foreground" />
                    <div className="space-y-1">
                      <p className="text-sm font-semibold">{artifactFileName(artifact.rel_path)}</p>
                      <p className="text-xs text-muted-foreground">
                        {artifactExt(artifact.rel_path)} files cannot be previewed in the browser. Download to open locally.
                      </p>
                    </div>
                    <a
                      href={blobUrl(artifact, "download")}
                      download={artifactFileName(artifact.rel_path)}
                      className={buttonVariants({ size: "sm" })}
                    >
                      <Download data-icon="inline-start" />
                      Download {artifactExt(artifact.rel_path)}
                    </a>
                  </div>
                )}

                {total > 1 && (
                  <Button
                    type="button"
                    variant="secondary"
                    size="icon"
                    onClick={goNext}
                    aria-label="Next output"
                    className="absolute right-3 z-10 rounded-full opacity-90 shadow-md"
                  >
                    <ChevronRight />
                  </Button>
                )}
              </div>
            </>
          )}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}

function ArtifactsSection({
  job,
  artifacts,
}: {
  job: Job
  artifacts: readonly Artifact[]
}) {
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null)

  const videoArtifacts = useMemo(
    () => artifacts.filter((a) => isPreviewableVideo(a.rel_path)),
    [artifacts],
  )
  const textArtifacts = useMemo(
    () => artifacts.filter((a) => isPreviewableText(a.rel_path)),
    [artifacts],
  )
  const gridArtifacts = useMemo(
    () => artifacts.filter((a) => !isPreviewableVideo(a.rel_path) && !isPreviewableText(a.rel_path)),
    [artifacts],
  )

  const sectionTitle =
    job.frames_total > 0 && videoArtifacts.length === 0 && textArtifacts.length === 0
      ? `Rendered frames${artifacts.length > 0 ? ` (${artifacts.length})` : ""}`
      : `Outputs${artifacts.length > 0 ? ` (${artifacts.length})` : ""}`

  return (
    <Section
      title={sectionTitle}
      action={
        artifacts.length > 0 && (
          <a
            href={`/api/jobs/${encodeURIComponent(job.id)}/outputs.zip`}
            download
            className={buttonVariants({ variant: "outline", size: "sm" })}
          >
            <Download data-icon="inline-start" />
            Download all (.zip)
          </a>
        )
      }
    >
      {artifacts.length === 0 ? (
        <div className="rounded-xl bg-card px-4 py-10 text-center text-sm text-muted-foreground ring-1 ring-foreground/10">
          {isJobActive(job.status)
            ? "Outputs will appear here as tasks finish."
            : "No output artifacts were produced for this job."}
        </div>
      ) : (
        <div className="flex flex-col gap-4">
          {/* Inline video players (.mp4 / .webm) */}
          {videoArtifacts.length > 0 && (
            <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
              {videoArtifacts.map((artifact) => {
                const fileName = artifactFileName(artifact.rel_path)
                return (
                  <div
                    key={`${artifact.task_id}-${artifact.rel_path}`}
                    className="overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10"
                  >
                    <div className="bg-zinc-950">
                      <video
                        controls
                        playsInline
                        preload="metadata"
                        src={blobUrl(artifact, "inline")}
                        className="aspect-video w-full"
                      />
                    </div>
                    <div className="flex items-center justify-between gap-2 px-3.5 py-2.5">
                      <div className="flex min-w-0 items-center gap-2">
                        <Film aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                        <div className="min-w-0">
                          <p className="truncate text-xs font-medium">{fileName}</p>
                          <p className="truncate text-[11px] text-muted-foreground tabular">
                            {artifact.rel_path} · {formatBytes(artifact.size_bytes)}
                          </p>
                        </div>
                      </div>
                      <a
                        href={blobUrl(artifact, "download")}
                        download={fileName}
                        className={buttonVariants({ variant: "outline", size: "xs" })}
                      >
                        <Download data-icon="inline-start" />
                        Download
                      </a>
                    </div>
                  </div>
                )
              })}
            </div>
          )}

          {/* Expandable text / JSON / CSV / log previews */}
          {textArtifacts.length > 0 && (
            <div className="flex flex-col gap-2">
              {textArtifacts.map((artifact) => (
                <TextArtifactRow key={`${artifact.task_id}-${artifact.rel_path}`} artifact={artifact} />
              ))}
            </div>
          )}

          {/* Image gallery & other file tiles */}
          {gridArtifacts.length > 0 && (
            <div className="grid grid-cols-1 gap-3 min-[420px]:grid-cols-2 sm:grid-cols-3 lg:grid-cols-4">
              {gridArtifacts.map((artifact, index) => {
                const previewable = isPreviewableImage(artifact.rel_path)
                const fileName = artifactFileName(artifact.rel_path)
                const label = artifactTitle(artifact)
                return (
                  <div
                    key={`${artifact.task_id}-${artifact.rel_path}`}
                    className="group/frame flex flex-col overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10 transition-shadow hover:ring-foreground/20"
                  >
                    {previewable ? (
                      <button
                        type="button"
                        onClick={() => setLightboxIndex(index)}
                        aria-label={`Enlarge ${label}`}
                        className="relative aspect-video w-full overflow-hidden bg-muted outline-none focus-visible:ring-3 focus-visible:ring-ring/50"
                      >
                        <img
                          src={blobUrl(artifact, "inline")}
                          alt={label}
                          loading="lazy"
                          className="size-full object-cover transition-transform duration-200 group-hover/frame:scale-[1.03]"
                        />
                        <span
                          aria-hidden
                          className="absolute right-2 bottom-2 grid size-7 place-items-center rounded-md bg-black/60 text-white opacity-0 transition-opacity group-hover/frame:opacity-100"
                        >
                          <Maximize2 className="size-3.5" />
                        </span>
                      </button>
                    ) : (
                      <button
                        type="button"
                        onClick={() => setLightboxIndex(index)}
                        aria-label={`Inspect ${fileName}`}
                        className="flex aspect-video w-full flex-col items-center justify-center gap-2 bg-muted/60 px-3 text-center transition-colors outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50"
                      >
                        <FileImage aria-hidden className="size-7 text-muted-foreground" />
                        <span className="rounded-full bg-background px-2 py-0.5 font-mono text-[11px] font-semibold ring-1 ring-border">
                          {artifactExt(artifact.rel_path)}
                        </span>
                      </button>
                    )}

                    <div className="flex items-center justify-between gap-2 px-3 py-2">
                      <div className="min-w-0">
                        <p className="truncate text-xs font-medium">{label}</p>
                        <p className="truncate text-[11px] text-muted-foreground tabular">
                          {formatBytes(artifact.size_bytes)}
                        </p>
                      </div>
                      <a
                        href={blobUrl(artifact, "download")}
                        download={fileName}
                        aria-label={`Download ${fileName}`}
                        className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
                      >
                        <Download />
                      </a>
                    </div>
                  </div>
                )
              })}
            </div>
          )}
        </div>
      )}

      <FrameLightbox
        artifacts={gridArtifacts}
        index={lightboxIndex}
        onIndexChange={setLightboxIndex}
        onClose={() => setLightboxIndex(null)}
      />
    </Section>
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
  const effectiveSelectedId =
    selectedId && tasks.some((t) => t.id === selectedId) ? selectedId : defaultTaskId(tasks)
  const selectedTask = tasks.find((t) => t.id === effectiveSelectedId) ?? null

  const progress = useMemo(() => jobProgress(job, tasks), [job, tasks])
  const detailParts = useMemo(() => jobSpecDetailParts(job.spec), [job.spec])
  const duration = job.finished_at != null ? formatDuration(job.finished_at - job.created_at) : null
  const reclaimDeadline = useMemo(() => earliestReclaimDeadline(tasks), [tasks])
  const reclaimingTask = useMemo(
    () => tasks.find((t) => t.reclaim_deadline_at != null && t.reclaim_deadline_at === reclaimDeadline),
    [tasks, reclaimDeadline],
  )
  const sessionTask = useMemo(
    () => (job.spec.engine === "session" ? tasks.find((t) => t.payload.engine === "session") : undefined),
    [job.spec.engine, tasks],
  )

  return (
    <div className="flex flex-col gap-6">
      {/* Top-level Soft-Reclaim Countdown Banner (shown for any workload with an active reclaim deadline) */}
      {reclaimDeadline != null && job.spec.engine !== "session" && (
        <ReclaimCountdownBanner
          deadlineAt={reclaimDeadline}
          hostLabel={reclaimingTask?.host ? hostLabel(reclaimingTask.host) : undefined}
        />
      )}

      {/* Header */}
      <div className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
        <div className="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2.5">
              <h1 className="truncate text-2xl font-semibold tracking-tight">{job.name}</h1>
              <WorkloadBadge engine={job.spec.engine} />
              <JobStatusBadge status={job.status} />
            </div>
            <p className="mt-1.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-sm text-muted-foreground">
              <span className="font-medium text-foreground/85">{job.submitter}</span>
              {detailParts.map((part) => (
                <Fragment key={part}>
                  <span aria-hidden>·</span>
                  <span className="tabular">{part}</span>
                </Fragment>
              ))}
              <span aria-hidden>·</span>
              <span><CreatedAge at={job.created_at} /></span>
              {duration && (
                <>
                  <span aria-hidden>·</span>
                  <span className="tabular">{duration}</span>
                </>
              )}
            </p>
          </div>

          <div className="flex flex-wrap items-start gap-2">
            {artifacts.length > 0 && (
              <a
                href={`/api/jobs/${encodeURIComponent(job.id)}/outputs.zip`}
                download
                className={buttonVariants({ variant: "outline" })}
              >
                <Download data-icon="inline-start" />
                Download all
              </a>
            )}
            {canCancel && job.spec.engine !== "session" && <CancelJobControl job={job} />}
          </div>
        </div>

        <Progress
          value={progress.pct}
          getAriaValueText={() => progress.ariaText}
          className={cn(
            "gap-1.5 [&_[data-slot=progress-track]]:h-2",
            job.status === "succeeded"
              ? "[&_[data-slot=progress-indicator]]:bg-status-idle"
              : job.status === "failed"
                ? "[&_[data-slot=progress-indicator]]:bg-destructive"
                : job.status === "cancelled"
                  ? "[&_[data-slot=progress-indicator]]:bg-muted-foreground"
                  : "[&_[data-slot=progress-indicator]]:bg-brand",
          )}
        >
          <span className="text-xs font-medium text-muted-foreground tabular">
            {job.frames_total > 0
              ? `${progress.label} · ${job.tasks_succeeded} / ${job.tasks_total} tasks succeeded`
              : job.spec.engine === "session"
                ? progress.label
                : `${progress.label} succeeded`}
          </span>
          <span className="ml-auto text-xs font-semibold tabular">{progress.pct}%</span>
        </Progress>

        {job.error && (
          <div
            role="alert"
            className="flex items-start gap-2 rounded-lg bg-destructive/10 px-3 py-2.5 text-xs text-destructive ring-1 ring-destructive/25 ring-inset"
          >
            <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
            <span className="min-w-0 [overflow-wrap:anywhere]">{job.error}</span>
          </div>
        )}
      </div>

      {/* Interactive Session controls */}
      {job.spec.engine === "session" && (
        <SessionControlPanel
          job={job}
          task={sessionTask}
          host={sessionTask?.host ? getHost(sessionTask.host) : undefined}
          hostLabel={hostLabel}
          canCancel={canCancel}
        />
      )}

      {/* Distributed Gang topology & per-rank cards */}
      {job.spec.engine === "distributed" && (
        <DistributedGangSection
          job={job}
          tasks={tasks}
          selectedTaskId={effectiveSelectedId}
          onSelect={setSelectedId}
          hostLabel={hostLabel}
          getHost={getHost}
        />
      )}

      {/* Tasks */}
      <Section
        title={`Tasks (${tasks.length})`}
        action={<span className="text-xs text-muted-foreground">Click a task to stream its log</span>}
      >
        <TaskTable
          tasks={tasks}
          selectedTaskId={effectiveSelectedId}
          onSelect={setSelectedId}
          hostLabel={hostLabel}
        />
      </Section>

      {/* Live log */}
      <TaskLogPanel task={selectedTask} hostLabel={hostLabel} isSample={detail === sampleJobDetail} />

      {/* Outputs & artifacts */}
      <ArtifactsSection job={job} artifacts={artifacts} />
    </div>
  )
}

function NotFound() {
  return (
    <div className="mx-auto flex max-w-md flex-col items-center gap-4 py-16 text-center">
      <div className="grid size-14 place-items-center rounded-2xl bg-muted text-muted-foreground">
        <SearchX className="size-7" aria-hidden />
      </div>
      <div className="space-y-2">
        <h1 className="text-2xl font-semibold tracking-tight">Job not found</h1>
        <p className="text-sm text-muted-foreground">
          The coordinator doesn&apos;t have this job. Jobs older than 7 days are pruned.
        </p>
      </div>
      <Link to="/jobs" className={buttonVariants({ variant: "outline" })}>
        Back to jobs
      </Link>
    </div>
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
        className="inline-flex w-fit items-center gap-1.5 rounded-md text-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50"
      >
        <ArrowLeft className="size-4" aria-hidden /> All jobs
      </Link>

      {block ? (
        <CoordinatorError block={block} onRetry={retryNow} />
      ) : currentFetch?.notFound ? (
        <NotFound />
      ) : currentFetch?.error ? (
        <div role="alert" className="mx-auto flex max-w-md flex-col items-center gap-4 py-16 text-center">
          <div className="grid size-14 place-items-center rounded-2xl bg-destructive/10 text-destructive ring-1 ring-destructive/25 ring-inset">
            <TriangleAlert className="size-7" aria-hidden />
          </div>
          <div className="space-y-1">
            <h1 className="text-xl font-semibold tracking-tight">Couldn&apos;t load job</h1>
            <p className="text-sm text-muted-foreground">{currentFetch.error}</p>
          </div>
          <Button onClick={() => setRefetchNonce((n) => n + 1)}>Retry</Button>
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
