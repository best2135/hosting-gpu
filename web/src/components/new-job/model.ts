import type { CyclesDevice } from "../../gen/CyclesDevice.ts"
import type { EnvVar } from "../../gen/EnvVar.ts"
import type { JobSpec } from "../../gen/JobSpec.ts"
import type { SessionRuntime } from "../../gen/SessionRuntime.ts"
import { formatBytes } from "../../lib/format.ts"
import { chunkFrames, isSafeRelPath, parseFrames } from "../../lib/frames.ts"
import type { InputBlobCandidate, UploadProgress } from "../../lib/upload.ts"
import {
  parseCudaVersion,
  parseShellArgs,
  swarmable,
  type HostMatchQuery,
  type WorkloadEngine,
} from "../../lib/workloads.ts"

/**
 * The New Job form keeps one string-typed draft per workload so switching tabs never loses
 * input. Everything here is pure: drafts in, validation / JobSpec / host query out.
 */

export const GiB = 1024 ** 3

export type EnvRow = { id: number; key: string; value: string }

export type GpuConstraintsDraft = { minVramGb: string; minCuda: string; wholeHost: boolean }

export type VideoDraft = { encode: boolean; fps: string; crf: string }

export type BlenderDraft = {
  blendFile: string
  pythonScript: string
  scene: string
  frames: string
  chunk: string
  format: string
  device: CyclesDevice
  renderEngine: string
  samples: string
  resWidth: string
  resHeight: string
  video: VideoDraft
}

export type ScriptDraft = { script: string; tasks: string; perGpu: string; env: EnvRow[]; gpu: GpuConstraintsDraft }

export type ContainerDraft = {
  image: string
  command: string
  tasks: string
  perGpu: string
  env: EnvRow[]
  useGpu: boolean
  gpu: GpuConstraintsDraft
}

export type SessionDraft = {
  runtime: SessionRuntime
  image: string
  port: string
  command: string
  persistWorkspace: boolean
  useGpu: boolean
  replicas: string
  env: EnvRow[]
  gpu: GpuConstraintsDraft
}

export type DistributedDraft = {
  image: string
  command: string
  nodes: string
  masterPort: string
  useGpu: boolean
  env: EnvRow[]
  gpu: GpuConstraintsDraft
}

export type UnrealDraft = {
  projectFile: string
  map: string
  sequence: string
  config: string
  version: string
  frames: string
  chunk: string
  video: VideoDraft
}

export type UnityDraft = {
  projectDir: string
  executeMethod: string
  buildTarget: string
  version: string
  extraArgs: string
  noGraphics: boolean
  tasks: string
  perGpu: string
}

export type Drafts = {
  blender: BlenderDraft
  command: ScriptDraft
  container: ContainerDraft
  session: SessionDraft
  distributed: DistributedDraft
  unreal: UnrealDraft
  unity: UnityDraft
}

export type DraftFormProps<D> = { draft: D; patch: (next: Partial<D>) => void; disabled: boolean }

export type WorkloadTab = { id: WorkloadEngine; label: string; subtitle: string }

export const WORKLOAD_GROUPS: ReadonlyArray<{ id: string; label: string; tabs: readonly WorkloadTab[] }> = [
  {
    id: "compute",
    label: "AI & Compute",
    tabs: [
      { id: "session", label: "Interactive Session", subtitle: "Jupyter · ComfyUI" },
      { id: "container", label: "Container / AI", subtitle: "Docker GPU batch" },
      { id: "command", label: "Script", subtitle: "Shell & Python" },
      { id: "distributed", label: "Multi-Node Cluster", subtitle: "Gang DDP / NCCL" },
    ],
  },
  {
    id: "render",
    label: "3D & Rendering",
    tabs: [
      { id: "blender", label: "Blender", subtitle: "Cycles / EEVEE" },
      { id: "unreal", label: "Unreal Engine 5", subtitle: "MRQ frames" },
      { id: "unity", label: "Unity", subtitle: "Batchmode builds" },
    ],
  },
]

export function parseWorkloadParam(raw: string | null): WorkloadEngine | null {
  if (!raw) return null
  for (const group of WORKLOAD_GROUPS) {
    const tab = group.tabs.find((t) => t.id === raw)
    if (tab) return tab.id
  }
  return null
}

export const DOCKER_ENGINES = ["container", "session", "distributed"] as const
export type GpuEngine = "command" | (typeof DOCKER_ENGINES)[number]

export function isGpuEngine(engine: WorkloadEngine): engine is GpuEngine {
  return engine === "command" || engine === "container" || engine === "session" || engine === "distributed"
}

/** A whole number in `[min, max]`, written with digits only (no sign, exponent, or decimal). */
export function parseWholeNumber(raw: string, min: number, max = Number.MAX_SAFE_INTEGER): number | null {
  const trimmed = raw.trim()
  if (!/^\d+$/.test(trimmed)) return null
  const value = Number(trimmed)
  return Number.isInteger(value) && value >= min && value <= max ? value : null
}

export function parseVideoFps(raw: string): number | null {
  return parseWholeNumber(raw, 1, 240)
}

export function parseVideoCrf(raw: string): number | null {
  return parseWholeNumber(raw, 0, 51)
}

export function videoError(video: VideoDraft): string | null {
  if (!video.encode) return null
  if (parseVideoFps(video.fps) === null) return "MP4 framerate must be a whole number between 1 and 240 fps."
  if (parseVideoCrf(video.crf) === null) return "MP4 CRF quality must be a whole number between 0 (lossless) and 51."
  return null
}

export function videoSummary(video: VideoDraft): string {
  return `MP4 · ${parseVideoFps(video.fps) ?? 24} fps · CRF ${parseVideoCrf(video.crf) ?? 18}`
}

export type ParsedGpuConstraints = {
  vramValid: boolean
  cudaValid: boolean
  minVramBytes: number
  /** The CUDA floor used for host matching; null when blank or malformed. */
  minCuda: string | null
}

export function parseGpuConstraints(gpu: GpuConstraintsDraft): ParsedGpuConstraints {
  const vramRaw = gpu.minVramGb.trim()
  const vramGb = vramRaw === "" ? 0 : Number(vramRaw)
  const vramValid = vramRaw === "" || (Number.isFinite(vramGb) && vramGb >= 0)
  const cudaRaw = gpu.minCuda.trim()
  const cudaValid = cudaRaw === "" || parseCudaVersion(cudaRaw) !== null
  return {
    vramValid,
    cudaValid,
    minVramBytes: vramValid && vramGb > 0 ? Math.round(vramGb * GiB) : 0,
    minCuda: cudaValid && cudaRaw ? cudaRaw : null,
  }
}

export function gpuConstraintsSummary(gpu: GpuConstraintsDraft): string | null {
  const parsed = parseGpuConstraints(gpu)
  const parts = [
    parsed.minVramBytes > 0 ? `≥${formatBytes(parsed.minVramBytes, 0)} VRAM` : null,
    gpu.minCuda.trim() ? `CUDA ≥${gpu.minCuda.trim()}` : null,
    gpu.wholeHost ? "whole host" : null,
  ].filter((part): part is string => part !== null)
  return parts.length > 0 ? parts.join(" · ") : null
}

export function envRowsError(rows: readonly EnvRow[]): string | null {
  const bad = rows.some(
    (r) => (r.key.trim().length === 0 && r.value.length > 0) || r.key.includes("=") || r.key.includes("\0"),
  )
  return bad ? "Environment variable keys must be non-empty and cannot contain '='." : null
}

export function isEnvKeyInvalid(key: string): boolean {
  return key.length > 0 && (key.includes("=") || key.includes("\0"))
}

function toEnvVars(rows: readonly EnvRow[]): EnvVar[] {
  return rows.filter((r) => r.key.trim().length > 0).map((r) => ({ key: r.key.trim(), value: r.value }))
}

function dockerImageError(image: string): string | null {
  const trimmed = image.trim()
  return !trimmed || /\s/.test(trimmed) ? "Enter a valid Docker image name (no spaces)." : null
}

function gpuError(gpu: GpuConstraintsDraft, env: readonly EnvRow[]): string | null {
  const parsed = parseGpuConstraints(gpu)
  if (!parsed.vramValid) return "Min VRAM must be 0 or greater."
  if (!parsed.cudaValid) return "Min CUDA must look like 12.0 or 12.6."
  return envRowsError(env)
}

export type BlenderParsed = {
  frames: ReturnType<typeof parseFrames>
  chunk: number | null
  samples: number | null
  samplesValid: boolean
  resolution: [number, number] | null
  resolutionValid: boolean
}

export function parseBlender(draft: BlenderDraft): BlenderParsed {
  const samplesRaw = draft.samples.trim()
  const samples = samplesRaw === "" ? null : parseWholeNumber(samplesRaw, 1)
  const bothEmpty = draft.resWidth.trim() === "" && draft.resHeight.trim() === ""
  const w = parseWholeNumber(draft.resWidth, 1)
  const h = parseWholeNumber(draft.resHeight, 1)
  return {
    frames: parseFrames(draft.frames),
    chunk: parseWholeNumber(draft.chunk, 1),
    samples,
    samplesValid: samplesRaw === "" || samples !== null,
    resolution: !bothEmpty && w !== null && h !== null ? [w, h] : null,
    resolutionValid: bothEmpty || (w !== null && h !== null),
  }
}

/** The first problem blocking submission for the active workload, in field order. */
export function engineError(engine: WorkloadEngine, drafts: Drafts): string | null {
  switch (engine) {
    case "blender": {
      const draft = drafts.blender
      const parsed = parseBlender(draft)
      if (!parsed.frames.ok) return parsed.frames.error
      if (parsed.chunk === null) return "Chunk size must be a whole number of at least 1."
      if (!parsed.samplesValid) return "Samples override must be a positive whole number."
      if (!parsed.resolutionValid) return "Enter both width and height as positive integers, or leave both blank."
      if (!draft.blendFile) return "Select a .blend file."
      return videoError(draft.video)
    }
    case "command": {
      const draft = drafts.command
      if (!draft.script.trim()) return "Enter a shell script to execute."
      if (parseWholeNumber(draft.tasks, 1, 1000) === null) return "Tasks must be a whole number between 1 and 1000."
      return (draft.gpu.wholeHost ? null : perGpuError(draft.perGpu)) ?? gpuError(draft.gpu, draft.env)
    }
    case "container": {
      const draft = drafts.container
      const imageError = dockerImageError(draft.image)
      if (imageError) return imageError
      if (parseWholeNumber(draft.tasks, 1, 1000) === null) return "Tasks must be a whole number between 1 and 1000."
      return (draft.gpu.wholeHost ? null : perGpuError(draft.perGpu)) ?? gpuError(draft.gpu, draft.env)
    }
    case "session": {
      const draft = drafts.session
      const imageError = dockerImageError(draft.image)
      if (imageError) return imageError
      if (parseWholeNumber(draft.port, 1, 65535) === null) {
        return "Container port must be a whole number between 1 and 65535."
      }
      if (sessionReplicas(draft) === null) return `Replicas must be 1–${MAX_SESSION_REPLICAS}.`
      return gpuError(draft.gpu, draft.env)
    }
    case "distributed": {
      const draft = drafts.distributed
      const imageError = dockerImageError(draft.image)
      if (imageError) return imageError
      if (parseWholeNumber(draft.nodes, 1, 64) === null) return "Node count must be a whole number between 1 and 64."
      if (parseWholeNumber(draft.masterPort, 1, 65535) === null) {
        return "Master port must be a whole number between 1 and 65535."
      }
      return gpuError(draft.gpu, draft.env)
    }
    case "unreal": {
      const draft = drafts.unreal
      if (!draft.projectFile.trim()) return "Enter the .uproject path."
      if (!draft.map.trim()) return "Enter a Map path (e.g. /Game/Maps/MainLevel)."
      if (!draft.sequence.trim()) return "Enter a Level Sequence path."
      if (!draft.config.trim()) return "Enter a MoviePipelineConfig path."
      const frames = parseFrames(draft.frames)
      if (!frames.ok) return frames.error
      if (parseWholeNumber(draft.chunk, 1) === null) return "Chunk size must be a whole number of at least 1."
      return videoError(draft.video)
    }
    case "unity": {
      const draft = drafts.unity
      const dir = draft.projectDir.trim()
      if (!dir || (dir !== "." && !isSafeRelPath(dir))) return "Project dir must be '.' or a safe relative path."
      if (!draft.executeMethod.trim()) return "Enter an -executeMethod (e.g. BuildScript.PerformBuild)."
      if (parseWholeNumber(draft.tasks, 1, MAX_UNITY_TASKS) === null) return `Parallel tasks must be 1–${MAX_UNITY_TASKS}.`
      return perGpuError(draft.perGpu)
    }
  }
}

export function filesError(engine: WorkloadEngine, files: readonly InputBlobCandidate[]): string | null {
  const unsafe = files.find((f) => !isSafeRelPath(f.relPath))
  if (unsafe) return `Unsafe file path: ${unsafe.relPath}`
  if (engine === "blender" && !files.some((f) => isBlendPath(f.relPath))) return "Add at least one .blend file to render."
  return null
}

export function isBlendPath(relPath: string): boolean {
  return relPath.toLowerCase().endsWith(".blend")
}

export function matchQueryFor(engine: WorkloadEngine, drafts: Drafts): HostMatchQuery {
  switch (engine) {
    case "blender":
      return { engine: "blender" }
    case "unreal":
      return { engine: "unreal", engineVersion: drafts.unreal.version.trim() || null }
    case "unity":
      return {
        engine: "unity",
        engineVersion: drafts.unity.version.trim() || null,
        noGraphics: drafts.unity.noGraphics,
      }
    case "command": {
      const gpu = parseGpuConstraints(drafts.command.gpu)
      return { engine, minVramBytes: gpu.minVramBytes, minCuda: gpu.minCuda, wholeHost: drafts.command.gpu.wholeHost }
    }
    case "container":
    case "session":
    case "distributed": {
      const draft = drafts[engine]
      const gpu = parseGpuConstraints(draft.gpu)
      return {
        engine,
        useGpu: draft.useGpu,
        minVramBytes: gpu.minVramBytes,
        minCuda: gpu.minCuda,
        wholeHost: draft.gpu.wholeHost,
      }
    }
  }
}

/** How many tasks the coordinator will create, or null while the inputs that decide it are invalid. */
export function taskCountFor(engine: WorkloadEngine, drafts: Drafts): number | null {
  switch (engine) {
    case "blender": {
      const parsed = parseBlender(drafts.blender)
      return parsed.frames.ok && parsed.chunk !== null ? chunkFrames(parsed.frames.frames, parsed.chunk).length : null
    }
    case "unreal": {
      const frames = parseFrames(drafts.unreal.frames)
      const chunk = parseWholeNumber(drafts.unreal.chunk, 1)
      return frames.ok && chunk !== null ? chunkFrames(frames.frames, chunk).length : null
    }
    case "command":
      return parseWholeNumber(drafts.command.tasks, 1, 1000)
    case "container":
      return parseWholeNumber(drafts.container.tasks, 1, 1000)
    case "distributed":
      return parseWholeNumber(drafts.distributed.nodes, 1, 64)
    case "unity":
      return parseWholeNumber(drafts.unity.tasks, 1, MAX_UNITY_TASKS)
    case "session":
      return sessionReplicas(drafts.session)
  }
}

export const MAX_UNITY_TASKS = 256
export const MAX_SESSION_REPLICAS = 64

/** Replicas the session will run. Runtimes that can't swarm always run one. */
export function sessionReplicas(draft: SessionDraft): number | null {
  return swarmable(draft.runtime) ? parseWholeNumber(draft.replicas, 1, MAX_SESSION_REPLICAS) : 1
}
export const MAX_TASKS_PER_GPU = 8

export function perGpuError(raw: string): string | null {
  return parseWholeNumber(raw, 1, MAX_TASKS_PER_GPU) === null ? `Tasks per GPU must be 1–${MAX_TASKS_PER_GPU}.` : null
}

/** How many of this job's tasks may share one GPU (or one CPU-only host). */
export function tasksPerGpuFor(engine: WorkloadEngine, drafts: Drafts): number {
  if (engine === "unity") return parseWholeNumber(drafts.unity.perGpu, 1, MAX_TASKS_PER_GPU) ?? 1
  if (engine !== "command" && engine !== "container") return 1
  // A whole-host task already takes every GPU, so it never shares one.
  if (drafts[engine].gpu.wholeHost) return 1
  return parseWholeNumber(drafts[engine].perGpu, 1, MAX_TASKS_PER_GPU) ?? 1
}

/** Builds the wire spec. Only call once `engineError` returns null. */
export function buildJobSpec(engine: WorkloadEngine, drafts: Drafts): JobSpec {
  switch (engine) {
    case "blender": {
      const draft = drafts.blender
      const parsed = parseBlender(draft)
      return {
        engine: "blender",
        blend_file: draft.blendFile,
        scene: draft.scene.trim() || null,
        frames: draft.frames.trim(),
        chunk_size: parsed.chunk ?? 1,
        format: draft.format,
        device: draft.device,
        render_engine: draft.renderEngine === "DEFAULT" ? null : draft.renderEngine,
        samples: parsed.samples,
        resolution: parsed.resolution,
        python_script: draft.pythonScript || null,
        encode_video: draft.video.encode,
        video_fps: draft.video.encode ? parseVideoFps(draft.video.fps) : null,
        video_crf: draft.video.encode ? parseVideoCrf(draft.video.crf) : null,
      }
    }
    case "command": {
      const draft = drafts.command
      return {
        engine: "command",
        script: draft.script,
        env: toEnvVars(draft.env),
        tasks: parseWholeNumber(draft.tasks, 1, 1000) ?? 1,
        min_vram_bytes: parseGpuConstraints(draft.gpu).minVramBytes,
        min_cuda: draft.gpu.minCuda.trim() || null,
        whole_host: draft.gpu.wholeHost,
      }
    }
    case "container": {
      const draft = drafts.container
      return {
        engine: "container",
        image: draft.image.trim(),
        command: parseShellArgs(draft.command),
        env: toEnvVars(draft.env),
        tasks: parseWholeNumber(draft.tasks, 1, 1000) ?? 1,
        use_gpu: draft.useGpu,
        min_vram_bytes: parseGpuConstraints(draft.gpu).minVramBytes,
        min_cuda: draft.gpu.minCuda.trim() || null,
        whole_host: draft.gpu.wholeHost,
      }
    }
    case "session": {
      const draft = drafts.session
      return {
        engine: "session",
        runtime: draft.runtime,
        image: draft.image.trim(),
        command: parseShellArgs(draft.command),
        env: toEnvVars(draft.env),
        port: parseWholeNumber(draft.port, 1, 65535) ?? 0,
        persist_workspace: draft.persistWorkspace,
        use_gpu: draft.useGpu,
        min_vram_bytes: parseGpuConstraints(draft.gpu).minVramBytes,
        min_cuda: draft.gpu.minCuda.trim() || null,
        whole_host: draft.gpu.wholeHost,
        replicas: sessionReplicas(draft) ?? 1,
      }
    }
    case "distributed": {
      const draft = drafts.distributed
      return {
        engine: "distributed",
        image: draft.image.trim(),
        command: parseShellArgs(draft.command),
        env: toEnvVars(draft.env),
        nodes: parseWholeNumber(draft.nodes, 1, 64) ?? 1,
        master_port: parseWholeNumber(draft.masterPort, 1, 65535) ?? 0,
        use_gpu: draft.useGpu,
        min_vram_bytes: parseGpuConstraints(draft.gpu).minVramBytes,
        min_cuda: draft.gpu.minCuda.trim() || null,
        whole_host: draft.gpu.wholeHost,
      }
    }
    case "unreal": {
      const draft = drafts.unreal
      return {
        engine: "unreal",
        project_file: draft.projectFile.trim(),
        map: draft.map.trim(),
        sequence: draft.sequence.trim(),
        config: draft.config.trim(),
        engine_version: draft.version.trim() || null,
        frames: draft.frames.trim(),
        chunk_size: parseWholeNumber(draft.chunk, 1) ?? 1,
        encode_video: draft.video.encode,
        video_fps: draft.video.encode ? parseVideoFps(draft.video.fps) : null,
        video_crf: draft.video.encode ? parseVideoCrf(draft.video.crf) : null,
      }
    }
    case "unity": {
      const draft = drafts.unity
      return {
        engine: "unity",
        task_count: parseWholeNumber(draft.tasks, 1, MAX_UNITY_TASKS) ?? 1,
        project_dir: draft.projectDir.trim() || ".",
        execute_method: draft.executeMethod.trim(),
        build_target: draft.buildTarget.trim() || null,
        engine_version: draft.version.trim() || null,
        extra_args: parseShellArgs(draft.extraArgs),
        no_graphics: draft.noGraphics,
      }
    }
  }
}

/** Engine-specific lines for the pre-flight summary, in reading order. */
export function summaryRows(engine: WorkloadEngine, drafts: Drafts): Array<[label: string, value: string]> {
  const perGpu = tasksPerGpuFor(engine, drafts)
  const sharing: Array<[string, string]> = perGpu > 1 ? [["Sharing", `Up to ${perGpu} tasks per GPU`]] : []
  const gpuLine = (gpu: GpuConstraintsDraft): Array<[string, string]> => {
    const parsed = parseGpuConstraints(gpu)
    const parts = [
      parsed.minVramBytes > 0 ? `≥${formatBytes(parsed.minVramBytes, 0)}` : null,
      gpu.minCuda.trim() ? `CUDA ≥${gpu.minCuda.trim()}` : null,
    ].filter((part): part is string => part !== null)
    return parts.length > 0 ? [["GPU floor", parts.join(" · ")]] : []
  }
  const compute = (useGpu: boolean, wholeHost: boolean, unit: string) =>
    useGpu ? (wholeHost ? `All GPUs${unit}` : `1 GPU${unit}`) : "CPU only"

  switch (engine) {
    case "blender": {
      const draft = drafts.blender
      const frames = parseFrames(draft.frames)
      const rows: Array<[string, string]> = [
        ["Frames", frames.ok ? `${frames.count} (${draft.frames.trim()})` : "Invalid"],
        ["Output", `${draft.format} · ${draft.device.toUpperCase()}`],
      ]
      if (draft.video.encode) rows.push(["Post-process", videoSummary(draft.video)])
      return rows
    }
    case "unreal":
      return drafts.unreal.video.encode ? [["Post-process", videoSummary(drafts.unreal.video)]] : []
    case "unity":
      return [["Graphics", drafts.unity.noGraphics ? "Disabled (-nographics)" : "GPU enabled"], ...sharing]
    case "command":
      return [
        ...(drafts.command.gpu.wholeHost ? [["Compute", "Whole host"] as [string, string]] : []),
        ...gpuLine(drafts.command.gpu),
        ...sharing,
      ]
    case "container": {
      const draft = drafts.container
      return [
        ["Image", draft.image.trim() || "—"],
        ["Compute", compute(draft.useGpu, draft.gpu.wholeHost, " / task")],
        ...gpuLine(draft.gpu),
        ...sharing,
      ]
    }
    case "session": {
      const draft = drafts.session
      const port = parseWholeNumber(draft.port, 1, 65535)
      const replicas = sessionReplicas(draft) ?? 1
      return [
        ["Image", `${draft.image.trim() || "—"}:${port ?? "?"}`],
        ...(replicas > 1 ? [["Swarm", `${replicas} replicas behind one URL`] as [string, string]] : []),
        ["/workspace", draft.persistWorkspace ? "Persistent" : "Ephemeral"],
        ["Compute", compute(draft.useGpu, draft.gpu.wholeHost, replicas > 1 ? " / replica" : "")],
        ...gpuLine(draft.gpu),
      ]
    }
    case "distributed": {
      const draft = drafts.distributed
      return [
        ["Rendezvous", `rank 0 :${parseWholeNumber(draft.masterPort, 1, 65535) ?? "?"}`],
        ["Image", draft.image.trim() || "—"],
        ["Compute", compute(draft.useGpu, draft.gpu.wholeHost, " / node")],
        ...gpuLine(draft.gpu),
      ]
    }
  }
}

export function fileToCandidate(file: File): InputBlobCandidate {
  const withRel = file as File & { webkitRelativePath?: string }
  const rawPath = withRel.webkitRelativePath ? withRel.webkitRelativePath : file.name
  return { file, relPath: rawPath.replace(/\\/g, "/").replace(/^\/+/, "") }
}

export function mergeCandidates(
  existing: readonly InputBlobCandidate[],
  incoming: readonly InputBlobCandidate[],
): InputBlobCandidate[] {
  const byPath = new Map<string, InputBlobCandidate>()
  for (const item of existing) byPath.set(item.relPath, item)
  for (const item of incoming) byPath.set(item.relPath, item)
  return [...byPath.values()].sort((a, b) => a.relPath.localeCompare(b.relPath))
}

export function baseName(relPath: string): string {
  return relPath.split("/").pop() || relPath
}

export function uploadStageLabel(progress: UploadProgress): { title: string; detail: string; pct: number | null } {
  switch (progress.stage) {
    case "hashing":
    case "uploading": {
      const count =
        progress.fileCount && progress.fileCount > 1 ? ` (${progress.fileIndex ?? 1}/${progress.fileCount})` : ""
      return {
        title: progress.stage === "hashing" ? `Hashing files (SHA-256)${count}…` : `Uploading missing blobs${count}…`,
        detail: `${formatBytes(progress.bytes)} / ${formatBytes(progress.total)}`,
        pct: progress.total > 0 ? Math.min(100, Math.round((progress.bytes / progress.total) * 100)) : 100,
      }
    }
    case "checking":
      return {
        title: "Checking coordinator blob cache…",
        detail:
          progress.fileCount && progress.fileCount > 1
            ? `Deduplicating ${progress.fileCount} unique blobs`
            : "Deduplicating input bytes",
        pct: null,
      }
    case "submitting":
      return {
        title: "Creating job…",
        detail: progress.skippedUpload ? "All inputs ready on coordinator" : "Scheduling tasks",
        pct: 100,
      }
  }
}
