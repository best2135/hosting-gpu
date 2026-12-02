import type { GpuRollup } from "@/gen/GpuRollup"
import type { GpuTelemetry } from "@/gen/GpuTelemetry"
import type { HostSpec } from "@/gen/HostSpec"
import type { Telemetry } from "@/gen/Telemetry"
import type { TelemetryRollup } from "@/gen/TelemetryRollup"
import { formatBytes, formatPct, formatTemp, formatWatts } from "@/lib/format"

export type Row = { at: number } & Record<string, number | null>
export type Series = { key: string; label: string }

const SERIES_COLORS = ["var(--brand)", "var(--status-busy)", "var(--status-idle)", "var(--status-paused)"] as const

export function seriesColor(index: number, muted = false): string {
  return muted ? "var(--muted-foreground)" : SERIES_COLORS[index % SERIES_COLORS.length]
}

export type MetricId = "gpu_util" | "vram" | "temp" | "power" | "cpu" | "ram"

export type Metric = {
  id: MetricId
  title: string
  format: (value: number) => string
  /** Axis labels, coarser than `format` so they fit on one line. */
  tick: (value: number) => string
  domain: (spec: HostSpec) => [number, number | "auto"]
  perGpu: boolean
  live: (gpu: GpuTelemetry | undefined, sample: Telemetry) => number | null
  history: (gpu: GpuRollup | undefined, rollup: TelemetryRollup) => number | null
  /** How a history bucket merges minutes: average for rates, max for peaks. */
  merge: "avg" | "max"
}

export const METRICS: readonly Metric[] = [
  {
    id: "gpu_util",
    title: "GPU utilization",
    format: formatPct,
    tick: formatPct,
    domain: () => [0, 100],
    perGpu: true,
    live: (gpu) => gpu?.util_pct ?? null,
    history: (gpu) => gpu?.util_avg ?? null,
    merge: "avg",
  },
  {
    id: "vram",
    title: "VRAM used",
    format: (v) => formatBytes(v),
    tick: (v) => formatBytes(v, 0),
    domain: (spec) => {
      const maxVram = Math.max(...spec.gpus.map((g) => g.vram_bytes), 0)
      return [0, maxVram > 0 ? maxVram : "auto"]
    },
    perGpu: true,
    live: (gpu) => gpu?.vram_used_bytes ?? null,
    history: (gpu) => gpu?.vram_used_max ?? null,
    merge: "max",
  },
  {
    id: "temp",
    title: "GPU temperature",
    format: formatTemp,
    tick: formatTemp,
    domain: () => [20, "auto"],
    perGpu: true,
    live: (gpu) => gpu?.temp_c ?? null,
    history: (gpu) => gpu?.temp_max ?? null,
    merge: "max",
  },
  {
    id: "power",
    title: "GPU power",
    format: formatWatts,
    tick: formatWatts,
    domain: (spec) => {
      const maxPower = Math.max(...spec.gpus.map((g) => g.power_limit_w ?? 0), 0)
      return [0, maxPower > 0 ? maxPower : "auto"]
    },
    perGpu: true,
    live: (gpu) => gpu?.power_w ?? null,
    history: (gpu) => gpu?.power_avg ?? null,
    merge: "avg",
  },
  {
    id: "cpu",
    title: "CPU utilization",
    format: formatPct,
    tick: formatPct,
    domain: () => [0, 100],
    perGpu: false,
    live: (_, sample) => sample.cpu_util_pct,
    history: (_, rollup) => rollup.cpu_util_avg,
    merge: "avg",
  },
  {
    id: "ram",
    title: "RAM used",
    format: (v) => formatBytes(v),
    tick: (v) => formatBytes(v, 0),
    domain: (spec) => [0, spec.ram_bytes],
    perGpu: false,
    live: (_, sample) => sample.ram_used_bytes,
    history: (_, rollup) => rollup.ram_used_max,
    merge: "max",
  },
]

export function seriesFor(metric: Metric, spec: HostSpec): Series[] {
  if (!metric.perGpu) return [{ key: "v0", label: metric.title }]
  return spec.gpus.map((gpu) => ({ key: `v${gpu.index}`, label: spec.gpus.length > 1 ? `GPU ${gpu.index}` : gpu.name }))
}

export function liveRows(metric: Metric, ring: readonly Telemetry[]): Row[] {
  return ring.map((sample) => {
    const row: Row = { at: sample.at }
    if (metric.perGpu) {
      for (const gpu of sample.gpus) row[`v${gpu.index}`] = metric.live(gpu, sample)
    } else {
      row.v0 = metric.live(undefined, sample)
    }
    return row
  })
}

const MAX_HISTORY_POINTS = 360
const MINUTE_MS = 60_000

/**
 * Rollups placed on a fixed time grid of at most MAX_HISTORY_POINTS buckets
 * covering the last `minutes`. Buckets with no rollup stay null, so offline
 * stretches draw as gaps instead of straight lines.
 */
export function historyRows(metric: Metric, rollups: readonly TelemetryRollup[], minutes: number, now: number): Row[] {
  const bucketMs = Math.ceil(minutes / MAX_HISTORY_POINTS) * MINUTE_MS
  const end = Math.floor(now / MINUTE_MS) * MINUTE_MS
  const start = end - minutes * MINUTE_MS
  const count = Math.ceil((end - start) / bucketMs) + 1
  const buckets = Array.from({ length: count }, () => new Map<string, number[]>())

  for (const rollup of rollups) {
    const index = Math.floor((rollup.minute - start) / bucketMs)
    if (index < 0 || index >= count) continue
    const entries: [string, number | null][] = metric.perGpu
      ? rollup.gpus.map((gpu) => [`v${gpu.index}`, metric.history(gpu, rollup)])
      : [["v0", metric.history(undefined, rollup)]]
    for (const [key, value] of entries) {
      if (value == null) continue
      const list = buckets[index].get(key)
      if (list) list.push(value)
      else buckets[index].set(key, [value])
    }
  }

  return buckets.map((values, index) => {
    const row: Row = { at: start + index * bucketMs }
    for (const [key, list] of values) {
      row[key] = metric.merge === "max" ? Math.max(...list) : list.reduce((a, b) => a + b, 0) / list.length
    }
    return row
  })
}
