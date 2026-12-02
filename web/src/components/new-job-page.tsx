import {
  ArrowLeft,
  Check,
  FileBox,
  LoaderCircle,
  TriangleAlert,
  Upload,
  X,
} from "lucide-react"
import { useMemo, useRef, useState, type DragEvent, type FormEvent } from "react"
import { Link, useNavigate } from "react-router"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { StatusBadge } from "@/components/status-badge"
import { Button } from "@/components/ui/button"
import { Progress } from "@/components/ui/progress"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import type { CyclesDevice } from "@/gen/CyclesDevice"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import { formatBytes } from "@/lib/format"
import { chunkFrames, isSafeRelPath, parseFrames } from "@/lib/frames"
import { gpuSummary } from "@/lib/telemetry"
import { JobSubmitError, submitBlendJob, type UploadProgress } from "@/lib/upload"
import { cn } from "@/lib/utils"

const FORMATS = [
  { id: "PNG", label: "PNG" },
  { id: "JPEG", label: "JPEG" },
  { id: "OPEN_EXR", label: "OpenEXR" },
] as const

const DEVICES: ReadonlyArray<{ id: CyclesDevice; label: string }> = [
  { id: "auto", label: "Auto" },
  { id: "optix", label: "OptiX" },
  { id: "cuda", label: "CUDA" },
  { id: "hip", label: "HIP" },
  { id: "metal", label: "Metal" },
  { id: "cpu", label: "CPU" },
]

const INPUT_CLASS =
  "h-9 w-full rounded-lg border border-input bg-background px-3 text-sm outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 dark:bg-input/30"

function hasBlender(host: Host): boolean {
  return host.spec.engines.some((engine) => engine.engine === "blender")
}

function blenderVersion(host: Host): string | null {
  return host.spec.engines.find((engine) => engine.engine === "blender")?.version ?? null
}

function progressLabel(progress: UploadProgress): { title: string; detail: string; pct: number | null } {
  switch (progress.stage) {
    case "hashing": {
      const pct = progress.total > 0 ? Math.min(100, Math.round((progress.bytes / progress.total) * 100)) : 100
      return {
        title: "Hashing file (SHA-256)…",
        detail: `${formatBytes(progress.bytes)} / ${formatBytes(progress.total)}`,
        pct,
      }
    }
    case "checking":
      return { title: "Checking coordinator blob cache…", detail: "Deduplicating input bytes", pct: null }
    case "uploading": {
      const pct = progress.total > 0 ? Math.min(100, Math.round((progress.bytes / progress.total) * 100)) : 100
      return {
        title: "Uploading .blend blob…",
        detail: `${formatBytes(progress.bytes)} / ${formatBytes(progress.total)}`,
        pct,
      }
    }
    case "submitting":
      return {
        title: "Creating render job…",
        detail: progress.skippedUpload ? "Blob already cached on coordinator" : "Scheduling tasks",
        pct: 100,
      }
  }
}

export function NewJobPage() {
  const dashboard = useDashboard()
  const { hosts, retryNow } = dashboard
  const navigate = useNavigate()
  const fileInputRef = useRef<HTMLInputElement>(null)
  const abortRef = useRef<AbortController | null>(null)

  const [file, setFile] = useState<File | null>(null)
  const [autoName, setAutoName] = useState("")
  const [name, setName] = useState("")
  const [scene, setScene] = useState("")
  const [frames, setFrames] = useState("1-250")
  const [chunkSizeInput, setChunkSizeInput] = useState("10")
  const [format, setFormat] = useState<string>("PNG")
  const [device, setDevice] = useState<CyclesDevice>("auto")
  const [targetMode, setTargetMode] = useState<"any" | "specific">("any")
  const [selectedHosts, setSelectedHosts] = useState<HostId[]>([])
  const [dragging, setDragging] = useState(false)
  const [touched, setTouched] = useState(false)

  const [uploadProgress, setUploadProgress] = useState<UploadProgress | null>(null)
  const [submitError, setSubmitError] = useState<string | null>(null)

  const block = coordinatorBlock(dashboard)

  const eligibleHosts = useMemo(() => {
    if (!hosts) return []
    const order = { idle: 0, busy: 1, paused: 2, offline: 3 }
    return [...hosts.values()]
      .map((entry) => entry.host)
      .filter((host) => host.status !== "offline" && hasBlender(host))
      .sort((a, b) => order[a.status] - order[b.status] || a.spec.hostname.localeCompare(b.spec.hostname))
  }, [hosts])

  const parsedFrames = useMemo(() => parseFrames(frames), [frames])
  const chunkSize = Number(chunkSizeInput)
  const chunkSizeValid = /^\d+$/.test(chunkSizeInput.trim()) && Number.isInteger(chunkSize) && chunkSize >= 1
  const taskCount = parsedFrames.ok && chunkSizeValid ? chunkFrames(parsedFrames.frames, chunkSize).length : null

  const fileError = !file
    ? "Choose a .blend file to render."
    : !isSafeRelPath(file.name)
      ? "File name contains invalid path characters."
      : null
  const nameError = name.trim().length === 0 ? "Enter a job name." : null
  const framesError = parsedFrames.ok ? null : parsedFrames.error
  const chunkError = chunkSizeValid ? null : "Chunk size must be a whole number of at least 1."
  const hostsError = targetMode === "specific" && selectedHosts.length === 0
    ? "Select at least one host, or switch to Any available host."
    : null

  const busy = uploadProgress !== null
  const canSubmit = !fileError && !nameError && !framesError && !chunkError && !hostsError && !busy

  const pickFile = (picked: File | null) => {
    setSubmitError(null)
    setFile(picked)
    if (picked) {
      if (name.trim() === "" || name === autoName) {
        setName(picked.name)
        setAutoName(picked.name)
      }
    }
  }

  const onDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault()
    setDragging(false)
    if (busy) return
    const dropped = event.dataTransfer.files[0]
    if (dropped) pickFile(dropped)
  }

  const toggleHost = (id: HostId) => {
    setSelectedHosts((current) =>
      current.includes(id) ? current.filter((item) => item !== id) : [...current, id],
    )
  }

  const cancelUpload = () => {
    abortRef.current?.abort()
    abortRef.current = null
    setUploadProgress(null)
  }

  const onSubmit = async (event: FormEvent) => {
    event.preventDefault()
    setTouched(true)
    setSubmitError(null)
    if (!canSubmit || !file) return

    const controller = new AbortController()
    abortRef.current = controller
    try {
      const { job } = await submitBlendJob(
        {
          file,
          name: name.trim(),
          scene: scene.trim() || null,
          frames: frames.trim(),
          chunkSize,
          format,
          device,
          targetHosts: targetMode === "specific" ? selectedHosts : [],
        },
        {
          signal: controller.signal,
          onProgress: (progress) => setUploadProgress(progress),
        },
      )
      abortRef.current = null
      navigate(`/jobs/${job.id}`)
    } catch (error: unknown) {
      abortRef.current = null
      setUploadProgress(null)
      if (error instanceof DOMException && error.name === "AbortError") return
      if (error instanceof JobSubmitError) {
        setSubmitError(error.reason)
      } else {
        setSubmitError(error instanceof Error ? error.message : String(error))
      }
    }
  }

  if (block) return <CoordinatorError block={block} onRetry={retryNow} />

  const stageInfo = uploadProgress ? progressLabel(uploadProgress) : null

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-2">
        <Link
          to="/jobs"
          className="inline-flex w-fit items-center gap-1.5 text-sm text-muted-foreground transition-colors hover:text-foreground"
        >
          <ArrowLeft aria-hidden className="size-4" />
          Jobs
        </Link>
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Submit render job</h1>
          <p className="text-sm text-muted-foreground">
            Upload a Blender file, choose your frame range and chunk size, and dispatch across the farm.
          </p>
        </div>
      </div>

      <form onSubmit={onSubmit} noValidate className="grid grid-cols-1 gap-6 lg:grid-cols-3">
        <div className="flex flex-col gap-5 lg:col-span-2">
          {/* File picker */}
          <section className="flex flex-col gap-2.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
            <div className="flex items-baseline justify-between gap-2">
              <label htmlFor="blend-file" className="text-sm font-semibold tracking-tight">
                Blend file
              </label>
              <span className="text-xs text-muted-foreground">SHA-256 deduplicated</span>
            </div>

            <input
              ref={fileInputRef}
              id="blend-file"
              type="file"
              accept=".blend"
              disabled={busy}
              className="sr-only"
              onChange={(event) => {
                pickFile(event.target.files?.[0] ?? null)
                event.target.value = ""
              }}
            />

            {file ? (
              <div className="flex items-center gap-3 rounded-lg bg-muted/50 px-3.5 py-3 ring-1 ring-border ring-inset">
                <div className="grid size-10 shrink-0 place-items-center rounded-lg bg-brand/12 text-brand">
                  <FileBox aria-hidden className="size-5" />
                </div>
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm font-medium">{file.name}</p>
                  <p className="text-xs text-muted-foreground tabular">{formatBytes(file.size)}</p>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => fileInputRef.current?.click()}
                  >
                    Replace
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    disabled={busy}
                    aria-label="Remove file"
                    onClick={() => pickFile(null)}
                  >
                    <X />
                  </Button>
                </div>
              </div>
            ) : (
              <div
                onDragOver={(event) => {
                  event.preventDefault()
                  if (!busy) setDragging(true)
                }}
                onDragLeave={() => setDragging(false)}
                onDrop={onDrop}
                onClick={() => !busy && fileInputRef.current?.click()}
                role="button"
                tabIndex={0}
                onKeyDown={(event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault()
                    fileInputRef.current?.click()
                  }
                }}
                className={cn(
                  "flex cursor-pointer flex-col items-center justify-center gap-2 rounded-xl border border-dashed px-4 py-8 text-center transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
                  dragging
                    ? "border-brand bg-brand/8"
                    : touched && fileError
                      ? "border-destructive/60 bg-destructive/5"
                      : "border-border bg-muted/30 hover:border-foreground/30 hover:bg-muted/50",
                )}
              >
                <div className="grid size-10 place-items-center rounded-xl bg-muted text-muted-foreground">
                  <Upload aria-hidden className="size-5" />
                </div>
                <div className="space-y-0.5">
                  <p className="text-sm font-medium">Drop a .blend file here, or click to browse</p>
                  <p className="text-xs text-muted-foreground">
                    Pack external textures in Blender before uploading for self-contained renders.
                  </p>
                </div>
              </div>
            )}

            {touched && fileError && (
              <p role="alert" className="text-xs text-destructive">
                {fileError}
              </p>
            )}
          </section>

          {/* Render settings */}
          <section className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
            <h2 className="text-sm font-semibold tracking-tight">Render settings</h2>

            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div className="flex flex-col gap-1.5">
                <label htmlFor="job-name" className="text-xs font-medium text-muted-foreground">
                  Job name
                </label>
                <input
                  id="job-name"
                  type="text"
                  value={name}
                  disabled={busy}
                  placeholder="kitchen_interior.blend"
                  aria-invalid={touched && Boolean(nameError)}
                  onChange={(event) => setName(event.target.value)}
                  className={INPUT_CLASS}
                />
                {touched && nameError && (
                  <p role="alert" className="text-xs text-destructive">
                    {nameError}
                  </p>
                )}
              </div>

              <div className="flex flex-col gap-1.5">
                <label htmlFor="job-scene" className="text-xs font-medium text-muted-foreground">
                  Scene <span className="font-normal">(optional)</span>
                </label>
                <input
                  id="job-scene"
                  type="text"
                  value={scene}
                  disabled={busy}
                  placeholder="Active scene"
                  onChange={(event) => setScene(event.target.value)}
                  className={INPUT_CLASS}
                />
              </div>

              <div className="flex flex-col gap-1.5">
                <label htmlFor="job-frames" className="text-xs font-medium text-muted-foreground">
                  Frames
                </label>
                <input
                  id="job-frames"
                  type="text"
                  value={frames}
                  disabled={busy}
                  placeholder="1-250 or 1,5-10,20"
                  aria-invalid={Boolean(framesError)}
                  onChange={(event) => setFrames(event.target.value)}
                  className={cn(INPUT_CLASS, "font-mono")}
                />
                {framesError ? (
                  <p role="alert" className="text-xs text-destructive">
                    {framesError}
                  </p>
                ) : (
                  <p className="text-xs text-muted-foreground tabular">
                    {parsedFrames.ok ? `${parsedFrames.count} ${parsedFrames.count === 1 ? "frame" : "frames"}` : ""}
                    {taskCount !== null ? ` · ${taskCount} ${taskCount === 1 ? "task" : "tasks"}` : ""}
                  </p>
                )}
              </div>

              <div className="flex flex-col gap-1.5">
                <label htmlFor="job-chunk-size" className="text-xs font-medium text-muted-foreground">
                  Chunk size <span className="font-normal">(frames per task)</span>
                </label>
                <input
                  id="job-chunk-size"
                  type="number"
                  min={1}
                  step={1}
                  value={chunkSizeInput}
                  disabled={busy}
                  aria-invalid={Boolean(chunkError)}
                  onChange={(event) => setChunkSizeInput(event.target.value)}
                  className={cn(INPUT_CLASS, "tabular")}
                />
                {chunkError && (
                  <p role="alert" className="text-xs text-destructive">
                    {chunkError}
                  </p>
                )}
              </div>
            </div>

            <div className="flex flex-col gap-1.5">
              <span className="text-xs font-medium text-muted-foreground">Output format</span>
              <ToggleGroup
                variant="outline"
                size="sm"
                spacing={0}
                value={[format]}
                disabled={busy}
                onValueChange={(value: string[]) => {
                  if (value[0]) setFormat(value[0])
                }}
                aria-label="Output format"
                className="w-fit"
              >
                {FORMATS.map((option) => (
                  <ToggleGroupItem key={option.id} value={option.id} className="px-3">
                    {option.label}
                  </ToggleGroupItem>
                ))}
              </ToggleGroup>
            </div>

            <div className="flex flex-col gap-1.5">
              <span className="text-xs font-medium text-muted-foreground">Cycles device</span>
              <ToggleGroup
                variant="outline"
                size="sm"
                spacing={0}
                value={[device]}
                disabled={busy}
                onValueChange={(value: string[]) => {
                  const next = DEVICES.find((d) => d.id === value[0])
                  if (next) setDevice(next.id)
                }}
                aria-label="Cycles device"
                className="flex flex-wrap"
              >
                {DEVICES.map((option) => (
                  <ToggleGroupItem key={option.id} value={option.id} className="px-3">
                    {option.label}
                  </ToggleGroupItem>
                ))}
              </ToggleGroup>
              <p className="text-xs text-muted-foreground">
                Auto picks the fastest backend on each host (OptiX, CUDA, HIP, Metal, then CPU).
              </p>
            </div>
          </section>

          {/* Target hosts */}
          <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h2 className="text-sm font-semibold tracking-tight">Target hosts</h2>
              <ToggleGroup
                variant="outline"
                size="sm"
                spacing={0}
                value={[targetMode]}
                disabled={busy}
                onValueChange={(value: string[]) => {
                  if (value[0] === "any" || value[0] === "specific") setTargetMode(value[0])
                }}
                aria-label="Target host mode"
              >
                <ToggleGroupItem value="any" className="px-3">
                  Any host
                </ToggleGroupItem>
                <ToggleGroupItem value="specific" className="px-3">
                  Pick hosts
                </ToggleGroupItem>
              </ToggleGroup>
            </div>

            {targetMode === "any" ? (
              <p className="text-xs text-muted-foreground">
                Tasks dispatch to any online, unpaused host with Blender installed ({eligibleHosts.length} online now).
              </p>
            ) : eligibleHosts.length === 0 ? (
              <p className="rounded-lg bg-muted/50 px-3 py-2.5 text-xs text-muted-foreground">
                No online hosts currently list Blender. Switch to &ldquo;Any host&rdquo; to queue the job until a Blender host comes online.
              </p>
            ) : (
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {eligibleHosts.map((host) => {
                  const checked = selectedHosts.includes(host.id)
                  const version = blenderVersion(host)
                  return (
                    <button
                      key={host.id}
                      type="button"
                      disabled={busy}
                      aria-pressed={checked}
                      onClick={() => toggleHost(host.id)}
                      className={cn(
                        "flex items-center gap-3 rounded-lg p-3 text-left ring-1 transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
                        checked
                          ? "bg-brand/10 ring-brand/50"
                          : "bg-muted/30 ring-border hover:bg-muted/60",
                      )}
                    >
                      <span
                        aria-hidden
                        className={cn(
                          "grid size-4 shrink-0 place-items-center rounded border transition-colors",
                          checked ? "border-brand bg-brand text-brand-foreground" : "border-input bg-background",
                        )}
                      >
                        {checked && <Check className="size-3" />}
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-2">
                          <span className="truncate text-sm font-medium">{host.spec.hostname}</span>
                          <StatusBadge status={host.status} className="h-5 px-2 text-[11px]" />
                        </div>
                        <p className="truncate text-xs text-muted-foreground">
                          {gpuSummary(host.spec)}
                          {version ? ` · Blender ${version}` : ""}
                        </p>
                      </div>
                    </button>
                  )
                })}
              </div>
            )}

            {touched && hostsError && (
              <p role="alert" className="text-xs text-destructive">
                {hostsError}
              </p>
            )}
          </section>
        </div>

        {/* Summary & upload sidebar */}
        <div className="flex flex-col gap-4 lg:sticky lg:top-20 lg:self-start">
          <div className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 sm:p-5">
            <h2 className="text-sm font-semibold tracking-tight">Summary</h2>
            <dl className="flex flex-col gap-2 text-xs">
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">File</dt>
                <dd className="truncate font-medium">{file ? file.name : "None selected"}</dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Frames</dt>
                <dd className="font-medium tabular">
                  {parsedFrames.ok ? `${parsedFrames.count} (${frames.trim()})` : "Invalid"}
                </dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Tasks</dt>
                <dd className="font-medium tabular">{taskCount ?? "—"}</dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Format</dt>
                <dd className="font-medium">{FORMATS.find((f) => f.id === format)?.label ?? format}</dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Device</dt>
                <dd className="font-medium">{DEVICES.find((d) => d.id === device)?.label ?? device}</dd>
              </div>
              <div className="flex justify-between gap-3">
                <dt className="text-muted-foreground">Targets</dt>
                <dd className="font-medium">
                  {targetMode === "any"
                    ? "Any Blender host"
                    : `${selectedHosts.length} ${selectedHosts.length === 1 ? "host" : "hosts"}`}
                </dd>
              </div>
            </dl>

            {stageInfo && (
              <div
                role="status"
                aria-live="polite"
                className="flex flex-col gap-2 rounded-lg bg-muted/60 p-3 ring-1 ring-border ring-inset"
              >
                <div className="flex items-center gap-2 text-xs font-medium">
                  <LoaderCircle aria-hidden className="size-3.5 shrink-0 animate-spin text-brand motion-reduce:animate-none" />
                  <span>{stageInfo.title}</span>
                </div>
                <Progress
                  value={stageInfo.pct}
                  getAriaValueText={() => stageInfo.detail}
                  className="gap-1.5 [&_[data-slot=progress-indicator]]:bg-brand [&_[data-slot=progress-track]]:h-1.5"
                >
                  <span className="text-[11px] text-muted-foreground tabular">{stageInfo.detail}</span>
                  {stageInfo.pct !== null && (
                    <span className="ml-auto text-[11px] font-semibold tabular">{stageInfo.pct}%</span>
                  )}
                </Progress>
              </div>
            )}

            {submitError && (
              <div
                role="alert"
                className="flex items-start gap-2 rounded-lg bg-destructive/10 p-3 text-xs text-destructive ring-1 ring-destructive/25 ring-inset"
              >
                <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0" />
                <span className="min-w-0 [overflow-wrap:anywhere]">{submitError}</span>
              </div>
            )}

            <div className="flex flex-col gap-2">
              <Button type="submit" size="lg" disabled={busy} className="w-full">
                {busy ? (
                  <>
                    <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
                    Submitting…
                  </>
                ) : (
                  <>
                    <Upload data-icon="inline-start" />
                    Submit render job
                  </>
                )}
              </Button>
              {busy && (
                <Button type="button" variant="outline" size="sm" onClick={cancelUpload} className="w-full">
                  Cancel upload
                </Button>
              )}
            </div>
          </div>
        </div>
      </form>
    </div>
  )
}
