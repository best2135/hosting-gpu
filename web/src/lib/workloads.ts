import type { Host } from "../gen/Host.ts"
import type { Job } from "../gen/Job.ts"
import type { JobSpec } from "../gen/JobSpec.ts"
import type { SessionRuntime } from "../gen/SessionRuntime.ts"
import type { Task } from "../gen/Task.ts"
import type { TaskPayload } from "../gen/TaskPayload.ts"
import { engineVersionMatches } from "./engines.ts"
import { formatBytes } from "./format.ts"
import { formatFrameRange } from "./frames.ts"

export type WorkloadEngine = JobSpec["engine"]

export const SESSION_RUNTIME_META: Record<
  SessionRuntime,
  { label: string; shortLabel: string; defaultPort: number }
> = {
  jupyter: { label: "JupyterLab", shortLabel: "JupyterLab", defaultPort: 8888 },
  comfy_ui: { label: "ComfyUI", shortLabel: "ComfyUI", defaultPort: 8188 },
  vllm: { label: "vLLM OpenAI Server", shortLabel: "vLLM", defaultPort: 8000 },
  custom: { label: "Custom Web Container", shortLabel: "Custom Web", defaultPort: 8080 },
}

/** Stateless HTTP runtimes that can run as several replicas behind one swarm URL. */
export function swarmable(runtime: SessionRuntime): boolean {
  return runtime === "vllm" || runtime === "custom"
}

/** Coordinator path that spreads requests across a session's replicas, or null for a single session. */
export function swarmPath(job: Job): string | null {
  return job.spec.engine === "session" && (job.spec.replicas ?? 1) > 1 ? `/swarms/${job.id}/` : null
}

export function sessionRuntimeLabel(runtime: SessionRuntime): string {
  return SESSION_RUNTIME_META[runtime].shortLabel
}

export const WORKLOAD_META: Record<
  WorkloadEngine,
  { label: string; shortLabel: string; activeVerb: string; emptyWaitLabel: string }
> = {
  blender: {
    label: "Blender",
    shortLabel: "Blender",
    activeVerb: "Rendering",
    emptyWaitLabel: "an available Blender host",
  },
  command: {
    label: "Script",
    shortLabel: "Script",
    activeVerb: "Running",
    emptyWaitLabel: "a matching host",
  },
  powershell: {
    label: "PowerShell",
    shortLabel: "PowerShell",
    activeVerb: "Running",
    emptyWaitLabel: "a Windows PowerShell host",
  },
  container: {
    label: "Container",
    shortLabel: "Container",
    activeVerb: "Running",
    emptyWaitLabel: "a matching Docker host",
  },
  unreal: {
    label: "Unreal Engine 5",
    shortLabel: "UE5",
    activeVerb: "Rendering",
    emptyWaitLabel: "an available UE5 host",
  },
  unity: {
    label: "Unity",
    shortLabel: "Unity",
    activeVerb: "Building",
    emptyWaitLabel: "an available Unity host",
  },
  session: {
    label: "Interactive Session",
    shortLabel: "Session",
    activeVerb: "Serving",
    emptyWaitLabel: "a matching Docker host",
  },
  distributed: {
    label: "Multi-Node Cluster",
    shortLabel: "Cluster",
    activeVerb: "Training",
    emptyWaitLabel: "matching Docker hosts",
  },
}

export function taskHasFrames(
  payload: TaskPayload,
): payload is Extract<TaskPayload, { engine: "blender" | "unreal" }> {
  return payload.engine === "blender" || payload.engine === "unreal"
}

export function taskPayloadLabel(payload: TaskPayload): string {
  switch (payload.engine) {
    case "blender":
    case "unreal":
      return formatFrameRange(payload.frames)
    case "command":
    case "powershell":
    case "container":
      return `Task ${payload.task_index + 1}/${payload.task_count}`
    case "unity":
      return payload.build_target ? payload.build_target : "Batch"
    case "session":
      return `${sessionRuntimeLabel(payload.runtime)} :${payload.port}`
    case "distributed":
      return payload.node_rank === 0
        ? `Rank 0/${payload.world_size} (Master)`
        : `Rank ${payload.node_rank}/${payload.world_size}`
  }
}

export function taskReservesWholeHost(payload: TaskPayload): boolean {
  switch (payload.engine) {
    case "command":
    case "powershell":
    case "container":
    case "session":
    case "distributed":
      return payload.whole_host
    case "blender":
    case "unreal":
    case "unity":
      return false
  }
}

export function sessionGpuDescription(task: Task, host: Host | undefined): string {
  if (task.payload.engine !== "session") return "GPU"
  if (!task.payload.use_gpu) return "CPU only"
  if (taskReservesWholeHost(task.payload)) {
    const count = host?.spec.gpus.length ?? 0
    if (count > 1) return `All ${count} GPUs`
    return host?.spec.gpus[0]?.name ?? "All GPUs"
  }
  if (task.gpu_index != null) {
    const gpu = host?.spec.gpus.find((g) => g.index === task.gpu_index)
    return gpu ? `GPU ${task.gpu_index} · ${gpu.name}` : `GPU ${task.gpu_index}`
  }
  return "GPU"
}

export function reclaimRemainingSeconds(
  deadlineAt: number | null | undefined,
  now = Date.now(),
): number | null {
  if (deadlineAt == null) return null
  return Math.max(0, Math.ceil((deadlineAt - now) / 1000))
}

export function formatReclaimCountdown(deadlineAt: number, now = Date.now()): string {
  const seconds = reclaimRemainingSeconds(deadlineAt, now) ?? 0
  return `Host owner is reclaiming GPU in ${seconds}s — save your work to /workspace!`
}

export function earliestReclaimDeadline(tasks: readonly Task[]): number | null {
  let earliest: number | null = null
  for (const task of tasks) {
    if (task.reclaim_deadline_at != null && (earliest === null || task.reclaim_deadline_at < earliest)) {
      earliest = task.reclaim_deadline_at
    }
  }
  return earliest
}

export function taskProgressPct(task: Task): number {
  if (task.status === "succeeded") return 100
  if (taskHasFrames(task.payload)) {
    const total = task.payload.frames.length
    if (total === 0) return 0
    const fraction =
      task.frames_done + (task.status === "running" && task.frame_progress != null ? task.frame_progress : 0)
    return Math.min(100, Math.max(0, Math.round((fraction / total) * 100)))
  }
  if (task.status === "running" && task.frame_progress != null) {
    return Math.min(100, Math.max(0, Math.round(task.frame_progress * 100)))
  }
  return 0
}

export function taskProgressText(task: Task): string {
  if (taskHasFrames(task.payload)) {
    const total = task.payload.frames.length
    const suffix =
      task.status === "running" && task.frame_progress != null
        ? ` (${Math.round(task.frame_progress * 100)}%)`
        : ""
    return `${task.frames_done}/${total}${suffix}`
  }
  if (task.payload.engine === "session" && (task.status === "running" || task.status === "assigned")) {
    if (task.reclaim_deadline_at != null) return "Reclaiming"
    return task.endpoint_url ? "Ready" : "Starting…"
  }
  if (task.status === "succeeded") return "100%"
  if (task.status === "running") {
    return task.frame_progress != null ? `${Math.round(task.frame_progress * 100)}%` : "Running"
  }
  if (task.status === "assigned") return "Starting"
  if (task.status === "failed") return "Failed"
  if (task.status === "cancelled") return "Cancelled"
  return "Queued"
}

export function jobProgress(
  job: Job,
  tasks?: readonly Task[],
): { pct: number; label: string; shortLabel: string; ariaText: string } {
  if (job.frames_total > 0) {
    const pct = Math.min(100, Math.max(0, Math.round((job.frames_done / job.frames_total) * 100)))
    const unit = job.frames_total === 1 ? "frame" : "frames"
    return {
      pct,
      label: `${job.frames_done} / ${job.frames_total} ${unit}`,
      shortLabel: `${job.frames_done}/${job.frames_total}`,
      ariaText: `${job.frames_done} of ${job.frames_total} ${unit}`,
    }
  }

  if (job.spec.engine === "session" && job.status === "running") {
    const sessionTask = tasks?.find((t) => t.payload.engine === "session")
    if (sessionTask?.reclaim_deadline_at != null) {
      return {
        pct: 100,
        label: "Reclaiming GPU",
        shortLabel: "Reclaiming",
        ariaText: "Interactive session reclaiming GPU",
      }
    }
    if (sessionTask?.endpoint_url) {
      return {
        pct: 100,
        label: "Session ready",
        shortLabel: "Ready",
        ariaText: "Interactive session ready",
      }
    }
    return {
      pct: 35,
      label: "Starting container…",
      shortLabel: "Starting",
      ariaText: "Interactive session starting container",
    }
  }

  const total = Math.max(0, job.tasks_total)
  const succeeded = Math.min(total, Math.max(0, job.tasks_succeeded))
  let partial = 0
  if (tasks && tasks.length > 0) {
    for (const task of tasks) {
      if (task.status === "running" && task.frame_progress != null) {
        partial += Math.min(1, Math.max(0, task.frame_progress))
      }
    }
  }

  const pct =
    job.status === "succeeded"
      ? 100
      : total > 0
        ? Math.min(100, Math.max(0, Math.round(((succeeded + partial) / total) * 100)))
        : 0
  const unit =
    job.spec.engine === "distributed"
      ? total === 1
        ? "node"
        : "nodes"
      : total === 1
        ? "task"
        : "tasks"
  return {
    pct,
    label: `${succeeded} / ${total} ${unit}`,
    shortLabel: `${succeeded}/${total} ${unit}`,
    ariaText: `${succeeded} of ${total} ${unit} (${pct}%)`,
  }
}

function videoSummaryTag(fps: number | null, crf: number | null): string {
  return `MP4 (${fps ?? 24} fps · CRF ${crf ?? 18})`
}

function videoDetailTag(fps: number | null, crf: number | null): string {
  return `Encode MP4 (${fps ?? 24} fps · CRF ${crf ?? 18})`
}

export function jobSpecSummaryParts(spec: JobSpec): string[] {
  switch (spec.engine) {
    case "blender": {
      const parts = [spec.format, spec.device.toUpperCase(), `frames ${spec.frames}`]
      if (spec.render_engine) parts.push(spec.render_engine === "BLENDER_EEVEE" ? "EEVEE" : spec.render_engine)
      if (spec.samples != null) parts.push(`${spec.samples} samples`)
      if (spec.resolution) parts.push(`${spec.resolution[0]}×${spec.resolution[1]}`)
      if (spec.encode_video) parts.push(videoSummaryTag(spec.video_fps, spec.video_crf))
      return parts
    }
    case "command":
    case "powershell": {
      const parts = [spec.tasks === 1 ? "1 task" : `${spec.tasks} tasks`]
      if (spec.whole_host) parts.push("whole host")
      if (spec.min_vram_bytes > 0) parts.push(`≥${formatBytes(spec.min_vram_bytes, 0)} VRAM`)
      if (spec.min_cuda) parts.push(`CUDA ≥${spec.min_cuda}`)
      return parts
    }
    case "container": {
      const parts = [spec.image, spec.use_gpu ? "GPU" : "CPU"]
      if (spec.tasks > 1) parts.push(`${spec.tasks} tasks`)
      if (spec.whole_host) parts.push("whole host")
      if (spec.min_vram_bytes > 0) parts.push(`≥${formatBytes(spec.min_vram_bytes, 0)} VRAM`)
      if (spec.min_cuda) parts.push(`CUDA ≥${spec.min_cuda}`)
      return parts
    }
    case "unreal": {
      const parts = [`frames ${spec.frames}`]
      if (spec.engine_version) parts.push(`UE ${spec.engine_version}`)
      parts.push(spec.sequence.split("/").pop() || spec.sequence)
      if (spec.encode_video) parts.push(videoSummaryTag(spec.video_fps, spec.video_crf))
      return parts
    }
    case "unity": {
      const parts = [spec.execute_method]
      if (spec.build_target) parts.push(spec.build_target)
      if (spec.engine_version) parts.push(`Unity ${spec.engine_version}`)
      if (spec.no_graphics) parts.push("No graphics")
      return parts
    }
    case "session": {
      const parts = [sessionRuntimeLabel(spec.runtime), spec.image, `:${spec.port}`, spec.use_gpu ? "GPU" : "CPU"]
      if ((spec.replicas ?? 1) > 1) parts.push(`${spec.replicas} replicas`)
      if (spec.persist_workspace) parts.push("/workspace")
      if (spec.whole_host) parts.push("whole host")
      if (spec.min_vram_bytes > 0) parts.push(`≥${formatBytes(spec.min_vram_bytes, 0)} VRAM`)
      if (spec.min_cuda) parts.push(`CUDA ≥${spec.min_cuda}`)
      return parts
    }
    case "distributed": {
      const parts = [spec.nodes === 1 ? "1 node" : `${spec.nodes} nodes`, spec.image, spec.use_gpu ? "GPU" : "CPU"]
      if (spec.whole_host) parts.push("whole host")
      if (spec.min_vram_bytes > 0) parts.push(`≥${formatBytes(spec.min_vram_bytes, 0)} VRAM`)
      if (spec.min_cuda) parts.push(`CUDA ≥${spec.min_cuda}`)
      return parts
    }
  }
}

export function jobSpecDetailParts(spec: JobSpec): string[] {
  switch (spec.engine) {
    case "blender": {
      const parts = [`${spec.format} · ${spec.device.toUpperCase()}`]
      if (spec.scene) parts.push(`Scene ${spec.scene}`)
      if (spec.render_engine) parts.push(spec.render_engine === "BLENDER_EEVEE" ? "EEVEE" : spec.render_engine)
      if (spec.samples != null) parts.push(`${spec.samples} samples`)
      if (spec.resolution) parts.push(`${spec.resolution[0]}×${spec.resolution[1]}`)
      if (spec.python_script) parts.push(`--python ${spec.python_script}`)
      parts.push(`frames ${spec.frames} (chunk ${spec.chunk_size})`)
      if (spec.encode_video) parts.push(videoDetailTag(spec.video_fps, spec.video_crf))
      return parts
    }
    case "command":
    case "powershell": {
      const parts = [`${spec.tasks} ${spec.tasks === 1 ? "task" : "tasks"}`]
      if (spec.whole_host) parts.push("Whole host (all GPUs)")
      if (spec.min_vram_bytes > 0) parts.push(`Min VRAM ${formatBytes(spec.min_vram_bytes, 0)}`)
      if (spec.min_cuda) parts.push(`Min CUDA ${spec.min_cuda}`)
      if (spec.env.length > 0) parts.push(`${spec.env.length} env ${spec.env.length === 1 ? "var" : "vars"}`)
      return parts
    }
    case "container": {
      const parts = [spec.image, spec.use_gpu ? "GPU enabled" : "CPU only"]
      parts.push(`${spec.tasks} ${spec.tasks === 1 ? "task" : "tasks"}`)
      if (spec.whole_host) parts.push("Whole host (all GPUs)")
      if (spec.min_vram_bytes > 0) parts.push(`Min VRAM ${formatBytes(spec.min_vram_bytes, 0)}`)
      if (spec.min_cuda) parts.push(`Min CUDA ${spec.min_cuda}`)
      return parts
    }
    case "unreal": {
      const parts = [spec.project_file, `Map ${spec.map}`, `Seq ${spec.sequence}`, `frames ${spec.frames} (chunk ${spec.chunk_size})`]
      if (spec.engine_version) parts.push(`UE ${spec.engine_version}`)
      if (spec.encode_video) parts.push(videoDetailTag(spec.video_fps, spec.video_crf))
      return parts
    }
    case "unity": {
      const parts = [`-executeMethod ${spec.execute_method}`]
      if (spec.build_target) parts.push(`Target ${spec.build_target}`)
      if (spec.engine_version) parts.push(`Unity ${spec.engine_version}`)
      if (spec.project_dir !== ".") parts.push(`Dir ${spec.project_dir}`)
      if (spec.no_graphics) parts.push("No graphics (-nographics)")
      return parts
    }
    case "session": {
      const parts = [sessionRuntimeLabel(spec.runtime), spec.image, `Port ${spec.port}`, spec.use_gpu ? "GPU enabled" : "CPU only"]
      if ((spec.replicas ?? 1) > 1) parts.push(`${spec.replicas} replicas behind one swarm URL`)
      if (spec.persist_workspace) parts.push("Persistent /workspace")
      if (spec.whole_host) parts.push("Whole host (all GPUs)")
      if (spec.min_vram_bytes > 0) parts.push(`Min VRAM ${formatBytes(spec.min_vram_bytes, 0)}`)
      if (spec.min_cuda) parts.push(`Min CUDA ${spec.min_cuda}`)
      return parts
    }
    case "distributed": {
      const parts = [
        `${spec.nodes} ${spec.nodes === 1 ? "node" : "nodes"} (gang)`,
        `Master port ${spec.master_port}`,
        spec.image,
        spec.use_gpu ? "GPU enabled" : "CPU only",
      ]
      if (spec.whole_host) parts.push("Whole host (all GPUs)")
      if (spec.min_vram_bytes > 0) parts.push(`Min VRAM ${formatBytes(spec.min_vram_bytes, 0)}`)
      if (spec.min_cuda) parts.push(`Min CUDA ${spec.min_cuda}`)
      return parts
    }
  }
}

/**
 * Semantic `major.minor` (and optional patch) comparison for CUDA version strings
 * such as `"12.6"` vs `"12.0"`. Returns false if `actual` is null or unparseable.
 */
export function parseCudaVersion(raw: string | null | undefined): [number, number] | null {
  if (!raw) return null
  const match = /^\s*(\d+)(?:\.(\d+))?/.exec(raw)
  if (!match) return null
  const major = Number(match[1])
  const minor = match[2] ? Number(match[2]) : 0
  if (!Number.isFinite(major) || !Number.isFinite(minor)) return null
  return [major, minor]
}

export function compareCudaVersion(actual: string | null, required: string): boolean {
  const a = parseCudaVersion(actual)
  const r = parseCudaVersion(required)
  if (!a || !r) return false
  if (a[0] !== r[0]) return a[0] > r[0]
  return a[1] >= r[1]
}

export type HostMatchQuery =
  | { engine: "blender" }
  | { engine: "command" | "powershell"; minVramBytes: number; minCuda: string | null; wholeHost: boolean }
  | { engine: "container"; useGpu: boolean; minVramBytes: number; minCuda: string | null; wholeHost: boolean }
  | { engine: "session"; useGpu: boolean; minVramBytes: number; minCuda: string | null; wholeHost: boolean }
  | { engine: "distributed"; useGpu: boolean; minVramBytes: number; minCuda: string | null; wholeHost: boolean }
  | { engine: "unreal"; engineVersion: string | null }
  | { engine: "unity"; engineVersion: string | null; noGraphics: boolean }

export type HostMismatchCode =
  | "engine_missing"
  | "engine_version"
  | "no_docker"
  | "no_docker_gpu"
  | "no_gpu"
  | "no_shell"
  | "no_powershell"
  | "insufficient_vram"
  | "cuda_too_old"
  | "no_single_gpu"

export type HostMismatch = { code: HostMismatchCode; label: string }

const ENGINE_INSTALL_LABEL = { blender: "Blender", unreal: "Unreal Engine", unity: "Unity" } as const

/** Scripts run under `sh`, which Windows lacks unless Git for Windows is installed. */
export const NO_SHELL_LABEL = "No sh for scripts (install Git for Windows)"

/**
 * Why `host` cannot run `query`, mirroring the Phase 3/4 coordinator scheduling rules:
 * engine installs + version prefix, a GPU for engine jobs (except Unity with -nographics),
 * Docker / Docker GPU capabilities, VRAM, semantic CUDA, whole-host GPU checks, and
 * CPU-only fallback. An empty list means the host is eligible.
 */
export function hostMismatchReasons(host: Host, query: HostMatchQuery): HostMismatch[] {
  const { engines, gpus, capabilities } = host.spec

  switch (query.engine) {
    case "blender":
    case "unreal":
    case "unity": {
      const name = ENGINE_INSTALL_LABEL[query.engine]
      const installs = engines.filter((install) => install.engine === query.engine)
      if (installs.length === 0) return [{ code: "engine_missing", label: `${name} not installed` }]
      const prefix = query.engine === "blender" ? null : query.engineVersion?.trim() || null
      if (prefix && !installs.some((install) => engineVersionMatches(install.version, prefix))) {
        return [{ code: "engine_version", label: `No ${name} ${prefix} install` }]
      }
      const needsGpu = query.engine !== "unity" || !query.noGraphics
      if (needsGpu && gpus.length === 0) return [{ code: "no_gpu", label: "No GPU" }]
      return []
    }

    case "command":
    case "powershell":
    case "container":
    case "session":
    case "distributed": {
      const usesDocker = "useGpu" in query
      const useGpu = usesDocker && query.useGpu
      if (usesDocker) {
        if (!capabilities?.docker) return [{ code: "no_docker", label: "Docker not installed" }]
        if (useGpu && !capabilities?.docker_gpu) {
          return [{ code: "no_docker_gpu", label: "No Docker GPU runtime (docker_gpu)" }]
        }
      }

      if (query.engine === "command" && capabilities?.shell === false) {
        return [{ code: "no_shell", label: NO_SHELL_LABEL }]
      }
      if (query.engine === "powershell" && !capabilities?.powershell) {
        return [{ code: "no_powershell", label: "Windows PowerShell unavailable" }]
      }

      const minCuda = query.minCuda?.trim() || null
      const needsGpu = query.minVramBytes > 0 || minCuda !== null || query.wholeHost || useGpu
      // CPU-only fallback: matches hosts with or without GPUs.
      if (!needsGpu) return []
      if (gpus.length === 0) return [{ code: "no_gpu", label: "No GPU" }]

      const vramOk = (gpu: Host["spec"]["gpus"][number]) => gpu.vram_bytes >= query.minVramBytes
      const cudaOk = (gpu: Host["spec"]["gpus"][number]) => !minCuda || compareCudaVersion(gpu.cuda_version, minCuda)
      const vramLabel = `VRAM below ${formatBytes(query.minVramBytes, 0)}${query.wholeHost ? " on some GPU" : ""}`
      const cudaLabel = `CUDA below ${minCuda}${query.wholeHost ? " on some GPU" : ""}`

      const reasons: HostMismatch[] = []
      if (query.wholeHost) {
        if (!gpus.every(vramOk)) reasons.push({ code: "insufficient_vram", label: vramLabel })
        if (!gpus.every(cudaOk)) reasons.push({ code: "cuda_too_old", label: cudaLabel })
        return reasons
      }
      if (gpus.some((gpu) => vramOk(gpu) && cudaOk(gpu))) return []
      if (!gpus.some(vramOk)) reasons.push({ code: "insufficient_vram", label: vramLabel })
      if (!gpus.some(cudaOk)) reasons.push({ code: "cuda_too_old", label: cudaLabel })
      if (reasons.length === 0) reasons.push({ code: "no_single_gpu", label: "No single GPU meets both VRAM and CUDA" })
      return reasons
    }
  }
}

export function hostMatchesWorkload(host: Host, query: HostMatchQuery): boolean {
  return hostMismatchReasons(host, query).length === 0
}

export function hostCapabilityPills(host: Host): Array<{ id: string; label: string }> {
  const pills: Array<{ id: string; label: string }> = []
  const caps = host.spec.capabilities
  if (!caps) return pills
  if (caps.docker_gpu) {
    pills.push({ id: "docker_gpu", label: "Docker GPU" })
  } else if (caps.docker) {
    pills.push({ id: "docker", label: "Docker" })
  }
  if (caps.ffmpeg) {
    pills.push({ id: "ffmpeg", label: "FFmpeg" })
  }
  if (caps.python) {
    const shortVer = caps.python.replace(/^Python\s+/i, "").split(".").slice(0, 2).join(".")
    pills.push({ id: "python", label: shortVer ? `Python ${shortVer}` : "Python" })
  }
  return pills
}

/** Splits a shell-style argument string respecting single and double quotes. */
export function parseShellArgs(raw: string): string[] {
  const args: string[] = []
  let current = ""
  let quote: "'" | '"' | null = null
  let escaped = false

  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i]
    if (escaped) {
      current += ch
      escaped = false
      continue
    }
    if (ch === "\\" && quote !== "'") {
      escaped = true
      continue
    }
    if (quote) {
      if (ch === quote) quote = null
      else current += ch
      continue
    }
    if (ch === "'" || ch === '"') {
      quote = ch
      continue
    }
    if (/\s/.test(ch)) {
      if (current.length > 0) {
        args.push(current)
        current = ""
      }
      continue
    }
    current += ch
  }

  if (escaped) current += "\\"
  if (current.length > 0) args.push(current)
  return args
}
