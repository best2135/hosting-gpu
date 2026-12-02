import type { HostSpec } from "@/gen/HostSpec"
import type { Telemetry } from "@/gen/Telemetry"

export function meanGpuUtil(sample: Telemetry): number | null {
  if (sample.gpus.length === 0) return null
  return sample.gpus.reduce((sum, gpu) => sum + gpu.util_pct, 0) / sample.gpus.length
}

export function totalVram(spec: HostSpec): number {
  return spec.gpus.reduce((sum, gpu) => sum + gpu.vram_bytes, 0)
}

export function usedVram(sample: Telemetry): number {
  return sample.gpus.reduce((sum, gpu) => sum + gpu.vram_used_bytes, 0)
}

export function maxGpuTemp(sample: Telemetry): number | null {
  return sample.gpus.length === 0 ? null : Math.max(...sample.gpus.map((gpu) => gpu.temp_c))
}

export function totalGpuPower(sample: Telemetry): number | null {
  const watts = sample.gpus.map((gpu) => gpu.power_w).filter((w): w is number => w != null)
  return watts.length === 0 ? null : watts.reduce((sum, w) => sum + w, 0)
}

export type SparkPoint = { at: number; util: number }

export function utilSeries(ring: readonly Telemetry[]): SparkPoint[] {
  return ring.map((sample) => ({ at: sample.at, util: meanGpuUtil(sample) ?? 0 }))
}

export function shortGpuName(name: string): string {
  return name.replace(/^NVIDIA (GeForce )?/, "")
}

export function gpuSummary(spec: HostSpec): string {
  if (spec.gpus.length === 0) return "No GPU"
  const names = spec.gpus.map((gpu) => shortGpuName(gpu.name))
  return names.every((name) => name === names[0]) && names.length > 1
    ? `${names.length}× ${names[0]}`
    : names.join(" + ")
}
