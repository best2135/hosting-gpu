import type { Host } from "../gen/Host.ts"
import type { Job } from "../gen/Job.ts"
import type { JobSpec } from "../gen/JobSpec.ts"
import type { Task } from "../gen/Task.ts"
import type { TaskPayload } from "../gen/TaskPayload.ts"
import { formatBytes } from "./format.ts"
import { formatFrameRange } from "./frames.ts"

export type WorkloadEngine = JobSpec["engine"]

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
    case "container":
      return `Task ${payload.task_index + 1}/${payload.task_count}`
    case "unity":
      return payload.build_target ? payload.build_target : "Batch"
  }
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
  const unit = total === 1 ? "task" : "tasks"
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
    case "command": {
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
    case "command": {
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
  | { engine: "command"; minVramBytes: number; minCuda: string | null; wholeHost: boolean }
  | { engine: "container"; useGpu: boolean; minVramBytes: number; minCuda: string | null; wholeHost: boolean }
  | { engine: "unreal"; engineVersion: string | null }
  | { engine: "unity"; engineVersion: string | null }

/**
 * Mirrors the Phase 3 coordinator scheduling eligibility rules (`docs/phase-3-api.md` §3):
 * engine installs + version prefix, Docker / Docker GPU capabilities, VRAM, semantic CUDA,
 * whole-host GPU checks, and CPU-only fallback.
 */
export function hostMatchesWorkload(host: Host, query: HostMatchQuery): boolean {
  const { engines, gpus, capabilities } = host.spec

  switch (query.engine) {
    case "blender":
      return engines.some((install) => install.engine === "blender")

    case "unreal": {
      const prefix = query.engineVersion?.trim() || null
      return engines.some(
        (install) => install.engine === "unreal" && (!prefix || install.version.startsWith(prefix)),
      )
    }

    case "unity": {
      const prefix = query.engineVersion?.trim() || null
      return engines.some(
        (install) => install.engine === "unity" && (!prefix || install.version.startsWith(prefix)),
      )
    }

    case "command":
    case "container": {
      if (query.engine === "container") {
        if (!capabilities?.docker) return false
        if (query.useGpu && !capabilities?.docker_gpu) return false
      }

      const minCuda = query.minCuda?.trim() || null
      const needsGpu =
        query.minVramBytes > 0 ||
        minCuda !== null ||
        query.wholeHost ||
        (query.engine === "container" && query.useGpu)

      if (!needsGpu) {
        // CPU-only fallback: matches hosts with or without GPUs.
        return true
      }

      if (gpus.length === 0) return false

      const gpuMatches = (gpu: Host["spec"]["gpus"][number]) =>
        gpu.vram_bytes >= query.minVramBytes && (!minCuda || compareCudaVersion(gpu.cuda_version, minCuda))

      if (query.wholeHost) {
        return gpus.every(gpuMatches)
      }
      return gpus.some(gpuMatches)
    }
  }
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
