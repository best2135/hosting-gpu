import { ArrowLeft, ArrowUpRight, FilePen } from "lucide-react"
import { useMemo, useRef, useState, type FormEvent } from "react"
import { Link, useNavigate, useSearchParams } from "react-router"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { Field } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import type { HostId } from "@/gen/HostId"
import { JobSubmitError, submitJob, type InputBlobCandidate, type UploadProgress } from "@/lib/upload"
import { hostMismatchReasons, WORKLOAD_META, type WorkloadEngine } from "@/lib/workloads"
import { FileDropzone } from "./file-dropzone"
import { BlenderForm } from "./forms/blender-form"
import { ContainerForm } from "./forms/container-form"
import { DistributedForm } from "./forms/distributed-form"
import { ScriptForm } from "./forms/script-form"
import { SessionForm } from "./forms/session-form"
import { UnityForm } from "./forms/unity-form"
import { UnrealForm } from "./forms/unreal-form"
import { PresetPicker } from "./fields"
import { WorkloadPicker } from "./workload-picker"
import {
  baseName,
  buildJobSpec,
  tasksPerGpuFor,
  engineError,
  filesError,
  isBlendPath,
  matchQueryFor,
  mergeCandidates,
  parseWholeNumber,
  parseWorkloadParam,
  summaryRows,
  taskCountFor,
  type Drafts,
} from "./model"
import { PreflightRail, type HostEligibility, type TargetMode } from "./preflight-rail"
import {
  containerFromPreset,
  CONTAINER_PRESETS,
  distributedFromPreset,
  DISTRIBUTED_PRESETS,
  DROPZONE_COPY,
  initialDrafts,
  NAME_PLACEHOLDER,
  scriptFromPreset,
  SCRIPT_PRESETS,
  sessionFromPreset,
  SESSION_PRESETS,
} from "./presets"

const STATUS_ORDER = { idle: 0, busy: 1, paused: 2, offline: 3 } as const

function initialJobName(engine: WorkloadEngine): string {
  if (engine === "session") return SESSION_PRESETS[0].jobName
  if (engine === "distributed") return DISTRIBUTED_PRESETS[0].jobName
  return ""
}

function submitLabel(engine: WorkloadEngine): string {
  if (engine === "session") return "Launch interactive session"
  if (engine === "distributed") return "Launch multi-node cluster"
  return `Submit ${WORKLOAD_META[engine].shortLabel} job`
}

export function NewJobPage() {
  const dashboard = useDashboard()
  const { hosts, retryNow } = dashboard
  const navigate = useNavigate()
  const [searchParams, setSearchParams] = useSearchParams()
  const engine = parseWorkloadParam(searchParams.get("tab") ?? searchParams.get("engine")) ?? "blender"
  const abortRef = useRef<AbortController | null>(null)

  const [drafts, setDrafts] = useState<Drafts>(initialDrafts)
  const [name, setName] = useState(() => initialJobName(engine))
  const [autoName, setAutoName] = useState(() => initialJobName(engine))
  const [files, setFiles] = useState<InputBlobCandidate[]>([])
  const [targetMode, setTargetMode] = useState<TargetMode>("any")
  const [selectedHosts, setSelectedHosts] = useState<HostId[]>([])
  const [touched, setTouched] = useState(false)
  const [uploadProgress, setUploadProgress] = useState<UploadProgress | null>(null)
  const [submitError, setSubmitError] = useState<string | null>(null)
  const busy = uploadProgress !== null

  const patch =
    <E extends WorkloadEngine>(target: E) =>
    (next: Partial<Drafts[E]>) =>
      setDrafts((current) => ({ ...current, [target]: { ...current[target], ...next } }))

  const selectEngine = (next: WorkloadEngine) => {
    setSearchParams(
      (params) => {
        params.set("tab", next)
        params.delete("engine")
        return params
      },
      { replace: true },
    )
    setTouched(false)
    setSubmitError(null)
  }

  const suggestName = (suggested: string) => {
    if (name.trim() === "" || name === autoName) {
      setName(suggested)
      setAutoName(suggested)
    }
  }

  const applyPreset = (jobName: string, apply: () => void) => {
    apply()
    setName(jobName)
    setAutoName(jobName)
    setSubmitError(null)
  }

  const handleAddFiles = (added: InputBlobCandidate[]) => {
    setSubmitError(null)
    const next = mergeCandidates(files, added)
    setFiles(next)

    const blends = next.filter((f) => isBlendPath(f.relPath))
    const blendFile = drafts.blender.blendFile
    if (blends.length > 0 && (!blendFile || !blends.some((c) => c.relPath === blendFile))) {
      patch("blender")({ blendFile: blends[0].relPath })
      if (engine === "blender") suggestName(baseName(blends[0].relPath))
    }

    const uproject = next.find((f) => f.relPath.toLowerCase().endsWith(".uproject"))
    if (uproject && !drafts.unreal.projectFile.trim()) {
      patch("unreal")({ projectFile: uproject.relPath })
      if (engine === "unreal") suggestName(baseName(uproject.relPath))
    }

    if (engine !== "blender" && added.length > 0 && name.trim() === "") suggestName(baseName(added[0].relPath))
  }

  const handleRemoveFile = (relPath: string) => {
    const next = files.filter((f) => f.relPath !== relPath)
    setFiles(next)
    if (drafts.blender.blendFile === relPath) {
      patch("blender")({ blendFile: next.find((f) => isBlendPath(f.relPath))?.relPath ?? "" })
    }
    if (drafts.blender.pythonScript === relPath) patch("blender")({ pythonScript: "" })
  }

  const handleClearFiles = () => {
    setFiles([])
    patch("blender")({ blendFile: "", pythonScript: "" })
  }

  const matchQuery = useMemo(() => matchQueryFor(engine, drafts), [engine, drafts])

  const eligibility = useMemo<HostEligibility[]>(() => {
    if (!hosts) return []
    return [...hosts.values()]
      .map((entry) => entry.host)
      .filter((host) => host.status !== "offline")
      .map((host) => ({ host, reasons: hostMismatchReasons(host, matchQuery) }))
      .sort(
        (a, b) =>
          Number(a.reasons.length > 0) - Number(b.reasons.length > 0) ||
          STATUS_ORDER[a.host.status] - STATUS_ORDER[b.host.status] ||
          a.host.spec.hostname.localeCompare(b.host.spec.hostname),
      )
  }, [hosts, matchQuery])

  const matchingIds = useMemo(
    () => new Set(eligibility.filter((e) => e.reasons.length === 0).map((e) => e.host.id)),
    [eligibility],
  )
  const effectiveSelectedHosts = selectedHosts.filter((id) => matchingIds.has(id))
  const readyMatchingCount = eligibility.filter((e) => e.reasons.length === 0 && e.host.status !== "paused").length
  const distNodes = engine === "distributed" ? parseWholeNumber(drafts.distributed.nodes, 1, 64) : null

  const nameError = name.trim().length === 0 ? "Enter a job name." : null
  const fileProblem = filesError(engine, files)
  const configProblem = engineError(engine, drafts)
  const hostsError =
    targetMode === "specific" && effectiveSelectedHosts.length === 0
      ? "Select at least one matching host, or switch to Any host."
      : targetMode === "specific" && distNodes !== null && effectiveSelectedHosts.length < distNodes
        ? `Select at least ${distNodes} matching hosts for a ${distNodes}-node cluster, or switch to Any matching host.`
        : null
  const canSubmit = !nameError && !fileProblem && !configProblem && !hostsError && !busy
  const taskCount = taskCountFor(engine, drafts)

  const toggleHost = (id: HostId) =>
    setSelectedHosts((current) => (current.includes(id) ? current.filter((item) => item !== id) : [...current, id]))

  const cancelUpload = () => {
    abortRef.current?.abort()
    abortRef.current = null
    setUploadProgress(null)
  }

  const onSubmit = async (event: FormEvent) => {
    event.preventDefault()
    setTouched(true)
    setSubmitError(null)
    if (!canSubmit) return

    const controller = new AbortController()
    abortRef.current = controller
    try {
      const { job } = await submitJob(
        {
          name: name.trim(),
          spec: buildJobSpec(engine, drafts),
          files,
          targetHosts: targetMode === "specific" ? effectiveSelectedHosts : [],
          tasksPerGpu: tasksPerGpuFor(engine, drafts),
        },
        { signal: controller.signal, onProgress: setUploadProgress },
      )
      abortRef.current = null
      navigate(`/jobs/${job.id}`)
    } catch (error: unknown) {
      abortRef.current = null
      setUploadProgress(null)
      if (error instanceof DOMException && error.name === "AbortError") return
      setSubmitError(error instanceof JobSubmitError ? error.reason : error instanceof Error ? error.message : String(error))
    }
  }

  const block = coordinatorBlock(dashboard)
  if (block) return <CoordinatorError block={block} onRetry={retryNow} />

  const dropzoneCopy = DROPZONE_COPY[engine]
  const dropzone = (
    <FileDropzone
      title={dropzoneCopy.title}
      hint={dropzoneCopy.hint}
      accept={dropzoneCopy.accept}
      required={engine === "blender"}
      files={files}
      busy={busy}
      error={touched ? fileProblem : null}
      onAddFiles={handleAddFiles}
      onRemoveFile={handleRemoveFile}
      onClearAll={handleClearFiles}
    />
  )

  const settings = (() => {
    switch (engine) {
      case "blender":
        return <BlenderForm draft={drafts.blender} patch={patch("blender")} disabled={busy} files={files} taskCount={taskCount} />
      case "command":
        return <ScriptForm draft={drafts.command} patch={patch("command")} disabled={busy} />
      case "container":
        return <ContainerForm draft={drafts.container} patch={patch("container")} disabled={busy} />
      case "session":
        return <SessionForm draft={drafts.session} patch={patch("session")} disabled={busy} />
      case "distributed":
        return (
          <DistributedForm
            draft={drafts.distributed}
            patch={patch("distributed")}
            disabled={busy}
            readyHosts={readyMatchingCount}
          />
        )
      case "unreal":
        return <UnrealForm draft={drafts.unreal} patch={patch("unreal")} disabled={busy} taskCount={taskCount} />
      case "unity":
        return <UnityForm draft={drafts.unity} patch={patch("unity")} disabled={busy} />
    }
  })()

  const presets = (() => {
    switch (engine) {
      case "command":
        return (
          <PresetPicker
            presets={SCRIPT_PRESETS}
            disabled={busy}
            onApply={(p) => applyPreset(p.jobName, () => patch("command")(scriptFromPreset(p)))}
          />
        )
      case "container":
        return (
          <PresetPicker
            presets={CONTAINER_PRESETS}
            disabled={busy}
            onApply={(p) => applyPreset(p.jobName, () => patch("container")(containerFromPreset(p)))}
          />
        )
      case "session":
        return (
          <PresetPicker
            presets={SESSION_PRESETS}
            disabled={busy}
            onApply={(p) => applyPreset(p.jobName, () => patch("session")(sessionFromPreset(p)))}
          />
        )
      case "distributed":
        return (
          <PresetPicker
            presets={DISTRIBUTED_PRESETS}
            disabled={busy}
            onApply={(p) => applyPreset(p.jobName, () => patch("distributed")(distributedFromPreset(p)))}
          />
        )
      default:
        return null
    }
  })()

  const errors = [
    touched ? nameError : null,
    touched ? fileProblem : null,
    touched ? configProblem : null,
    touched ? hostsError : null,
    submitError,
  ].filter((error): error is string => error !== null)

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div className="flex flex-col gap-1.5">
          <Link
            to="/jobs"
            className="inline-flex w-fit items-center gap-1 rounded-md text-xs font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/40"
          >
            <ArrowLeft aria-hidden className="size-3.5" />
            Jobs
          </Link>
          <h1 className="text-2xl font-semibold tracking-tight">New job</h1>
          <p className="text-sm text-muted-foreground">Pick a workload, configure it, and dispatch it across the farm.</p>
        </div>
        <Link
          to="/connectors"
          className="inline-flex items-center gap-1 text-xs font-medium text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
        >
          Submit from Blender, Unity, or UE5
          <ArrowUpRight aria-hidden className="size-3.5" />
        </Link>
      </div>

      <WorkloadPicker engine={engine} onChange={selectEngine} disabled={busy} />

      <form onSubmit={onSubmit} noValidate className="grid grid-cols-1 items-start gap-6 lg:grid-cols-[minmax(0,1fr)_21rem]">
        <div className="flex min-w-0 flex-col gap-4">
          <SectionCard title="Job" icon={<FilePen />}>
            <Field label="Name" htmlFor="job-name" error={touched ? nameError : null}>
              <Input
                id="job-name"
                value={name}
                disabled={busy}
                placeholder={NAME_PLACEHOLDER[engine]}
                aria-invalid={touched && Boolean(nameError)}
                onChange={(event) => setName(event.target.value)}
              />
            </Field>
            {presets}
          </SectionCard>
          {engine === "blender" ? (
            <>
              {dropzone}
              {settings}
            </>
          ) : (
            <>
              {settings}
              {dropzone}
            </>
          )}
        </div>

        <PreflightRail
          engine={engine}
          eligibility={eligibility}
          nodesNeeded={distNodes}
          targetMode={targetMode}
          onTargetModeChange={setTargetMode}
          selectedHosts={effectiveSelectedHosts}
          onToggleHost={toggleHost}
          taskCount={taskCount}
          files={files}
          summary={summaryRows(engine, drafts)}
          errors={errors}
          uploadProgress={uploadProgress}
          onCancelUpload={cancelUpload}
          submitLabel={submitLabel(engine)}
        />
      </form>
    </div>
  )
}
