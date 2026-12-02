import type { Job } from "@/gen/Job"
import type { HostEntry } from "./hosts-store.ts"

export type FleetStats = {
  hostsTotal: number
  hostsOnline: number
  hostsBusy: number
  hostsPaused: number
  gpusOnline: number
  /** GPUs on online hosts whose latest sample shows meaningful utilization. */
  gpusInUse: number
  vramTotal: number
  vramUsed: number
  jobsRunning: number
  jobsQueued: number
}

const IN_USE_UTIL_PCT = 10

export function fleetStats(entries: readonly HostEntry[], jobs: Iterable<Job> | null): FleetStats {
  const stats: FleetStats = {
    hostsTotal: entries.length,
    hostsOnline: 0,
    hostsBusy: 0,
    hostsPaused: 0,
    gpusOnline: 0,
    gpusInUse: 0,
    vramTotal: 0,
    vramUsed: 0,
    jobsRunning: 0,
    jobsQueued: 0,
  }
  for (const { host, ring } of entries) {
    if (host.status === "offline") continue
    stats.hostsOnline += 1
    if (host.status === "busy") stats.hostsBusy += 1
    if (host.status === "paused") stats.hostsPaused += 1
    stats.gpusOnline += host.spec.gpus.length
    stats.vramTotal += host.spec.gpus.reduce((sum, gpu) => sum + gpu.vram_bytes, 0)
    const latest = ring.at(-1)
    if (latest) {
      stats.gpusInUse += latest.gpus.filter((gpu) => gpu.util_pct >= IN_USE_UTIL_PCT).length
      stats.vramUsed += latest.gpus.reduce((sum, gpu) => sum + gpu.vram_used_bytes, 0)
    }
  }
  for (const job of jobs ?? []) {
    if (job.status === "running") stats.jobsRunning += 1
    else if (job.status === "queued") stats.jobsQueued += 1
  }
  return stats
}
