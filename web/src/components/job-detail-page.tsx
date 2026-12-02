import { Dialog } from "@base-ui/react/dialog"
import {
  ArrowLeft,
  ChevronLeft,
  ChevronRight,
  Download,
  FileImage,
  LoaderCircle,
  Maximize2,
  RotateCcw,
  SearchX,
  Terminal,
  TriangleAlert,
  X,
  XCircle,
} from "lucide-react"
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { Link, useParams } from "react-router"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { JobStatusBadge, TaskStatusBadge } from "@/components/job-status-badge"
import { Button, buttonVariants } from "@/components/ui/button"
import { Progress } from "@/components/ui/progress"
import type { Artifact } from "@/gen/Artifact"
import type { HostId } from "@/gen/HostId"
import type { Job } from "@/gen/Job"
import type { JobDetail } from "@/gen/JobDetail"
import type { Task } from "@/gen/Task"
import type { TaskId } from "@/gen/TaskId"
import { cancelJob, fetchJobDetail, HttpError } from "@/lib/api"
import { formatAgo, formatBytes, formatDuration } from "@/lib/format"
import { artifactFileName, formatFrameRange, isPreviewableImage } from "@/lib/frames"
import { isJobActive, tasksForJob } from "@/lib/jobs-store"
import { sampleJobDetail } from "@/lib/samples"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"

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

function blobUrl(artifact: Artifact, download = false): string {
  const base = `/api/blobs/${encodeURIComponent(artifact.hash)}`
  if (!download) return base
  return `${base}?name=${encodeURIComponent(artifactFileName(artifact.rel_path))}`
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

function taskProgressPct(task: Task): number {
  const total = task.payload.frames.length
  if (total === 0) return task.status === "succeeded" ? 100 : 0
  if (task.status === "succeeded") return 100
  const fraction = task.frames_done + (task.status === "running" && task.frame_progress != null ? task.frame_progress : 0)
  return Math.min(100, Math.round((fraction / total) * 100))
}

function CancelJobControl({ job }: { job: Job }) {
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const active = isJobActive(job.status)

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
        ) : (
          <XCircle data-icon="inline-start" />
        )}
        {pending ? "Cancelling…" : "Cancel job"}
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
  return (
    <div className="overflow-hidden rounded-xl bg-card ring-1 ring-foreground/10">
      <div className="overflow-x-auto">
        <table className="w-full min-w-[680px] border-collapse text-left text-xs">
          <thead>
            <tr className="border-b bg-muted/40 text-[11px] font-medium tracking-wide text-muted-foreground uppercase">
              <th className="py-2.5 pr-3 pl-4">Task</th>
              <th className="px-3 py-2.5">Frames</th>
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
              const total = task.payload.frames.length
              const pct = taskProgressPct(task)
              const failedHosts = task.failed_on.map(hostLabel)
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
                    {formatFrameRange(task.payload.frames)}
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap">
                    <TaskStatusBadge status={task.status} className="h-5 px-2 text-[11px]" />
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
                        {task.gpu_index != null && (
                          <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                            GPU {task.gpu_index}
                          </span>
                        )}
                      </div>
                    ) : (
                      <span className="text-muted-foreground">—</span>
                    )}
                    {failedHosts.length > 0 && (
                      <p className="mt-0.5 flex items-center gap-1 text-[11px] text-status-paused-fg" title={`Failed on: ${failedHosts.join(", ")}`}>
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
                      <span className="tabular text-muted-foreground">
                        {task.frames_done}/{total}
                        {task.status === "running" && task.frame_progress != null
                          ? ` (${Math.round(task.frame_progress * 100)}%)`
                          : ""}
                      </span>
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
            <span className="tabular">{lines.length} {lines.length === 1 ? "line" : "lines"}</span>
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
            Select a task above to inspect its Blender output.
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
                    href={blobUrl(artifact, true)}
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
                    aria-label="Previous frame"
                    className="absolute left-3 z-10 rounded-full opacity-90 shadow-md"
                  >
                    <ChevronLeft />
                  </Button>
                )}

                {isPreviewableImage(artifact.rel_path) ? (
                  <img
                    src={blobUrl(artifact)}
                    alt={artifactTitle(artifact)}
                    className="max-h-[70vh] max-w-full rounded-lg object-contain"
                  />
                ) : (
                  <div className="flex flex-col items-center gap-3 rounded-xl bg-card/90 px-8 py-10 text-center">
                    <FileImage aria-hidden className="size-10 text-muted-foreground" />
                    <div className="space-y-1">
                      <p className="text-sm font-semibold">{artifactFileName(artifact.rel_path)}</p>
                      <p className="text-xs text-muted-foreground">
                        {artifactExt(artifact.rel_path)} files cannot be previewed in the browser. Download to open in Blender or a compositor.
                      </p>
                    </div>
                    <a
                      href={blobUrl(artifact, true)}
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
                    aria-label="Next frame"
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

function FrameGallery({
  job,
  artifacts,
}: {
  job: Job
  artifacts: readonly Artifact[]
}) {
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null)

  return (
    <Section
      title={`Rendered frames${artifacts.length > 0 ? ` (${artifacts.length})` : ""}`}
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
            ? "Rendered frames will appear here as tasks finish."
            : "No output frames were produced for this job."}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3 min-[420px]:grid-cols-2 sm:grid-cols-3 lg:grid-cols-4">
          {artifacts.map((artifact, index) => {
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
                      src={blobUrl(artifact)}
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
                    href={blobUrl(artifact, true)}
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

      <FrameLightbox
        artifacts={artifacts}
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
}: {
  detail: JobDetail
  canCancel: boolean
  hostLabel: (id: HostId) => string
}) {
  const { job, tasks, artifacts } = detail
  const [selectedId, setSelectedId] = useState<TaskId | null>(null)
  const effectiveSelectedId =
    selectedId && tasks.some((t) => t.id === selectedId) ? selectedId : defaultTaskId(tasks)
  const selectedTask = tasks.find((t) => t.id === effectiveSelectedId) ?? null

  const pct = job.frames_total > 0 ? Math.min(100, Math.round((job.frames_done / job.frames_total) * 100)) : 0
  const duration = job.finished_at != null ? formatDuration(job.finished_at - job.created_at) : null

  return (
    <div className="flex flex-col gap-6">
      {/* Header */}
      <div className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
        <div className="flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2.5">
              <h1 className="truncate text-2xl font-semibold tracking-tight">{job.name}</h1>
              <JobStatusBadge status={job.status} />
            </div>
            <p className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-sm text-muted-foreground">
              <span className="font-medium text-foreground/85">{job.submitter}</span>
              <span aria-hidden>·</span>
              <span>Blender · {job.spec.format} · {job.spec.device.toUpperCase()}</span>
              {job.spec.scene && (
                <>
                  <span aria-hidden>·</span>
                  <span>Scene {job.spec.scene}</span>
                </>
              )}
              <span aria-hidden>·</span>
              <span className="tabular">frames {job.spec.frames} (chunk {job.spec.chunk_size})</span>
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
            {canCancel && <CancelJobControl job={job} />}
          </div>
        </div>

        <Progress
          value={pct}
          getAriaValueText={() => `${job.frames_done} of ${job.frames_total} frames`}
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
            {job.frames_done} / {job.frames_total} frames · {job.tasks_succeeded} / {job.tasks_total} tasks succeeded
          </span>
          <span className="ml-auto text-xs font-semibold tabular">{pct}%</span>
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

      {/* Frame gallery */}
      <FrameGallery job={job} artifacts={artifacts} />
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

  // Refetch artifacts whenever another task in this job succeeds.
  const succeededKey = useMemo(() => {
    const succeededTaskIds = liveTasks
      .filter((t) => t.status === "succeeded")
      .map((t) => t.id)
      .sort()
      .join(",")
    return `${liveJob?.tasks_succeeded ?? 0}:${succeededTaskIds}`
  }, [liveJob?.tasks_succeeded, liveTasks])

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
    const tasks = liveTasks.length > 0 ? liveTasks : fetchedDetail.tasks
    return { job, tasks, artifacts: fetchedDetail.artifacts }
  }, [fetchedDetail, liveJob, liveTasks])

  const hostLabel = useCallback(
    (hostId: HostId) => hosts?.get(hostId)?.host.spec.hostname ?? hostId.slice(0, 8),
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
            />
          )}
        </Skeleton>
      )}
    </div>
  )
}
