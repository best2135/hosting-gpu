import type { BrowserEvent } from "@/gen/BrowserEvent"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import type { JobDetail } from "@/gen/JobDetail"
import type { TaskId } from "@/gen/TaskId"
import type { Telemetry } from "@/gen/Telemetry"
import { initialJobsState, jobsReducer, type JobsState } from "./jobs-store.ts"
import { servicesReducer, type ServicesMap } from "./services.ts"

export const RING_SIZE = 120
/** A sample this much older than the latest means the agent's clock went back, not a late delivery. */
export const CLOCK_RESET_MS = 60_000
/** An online host sends a sample every second. This long without one means its readings are stale. */
export const SILENT_AFTER_MS = 5_000

export type HostEntry = {
  host: Host
  /** Oldest first, at most RING_SIZE samples. */
  ring: readonly Telemetry[]
  /** Browser clock when the last new sample arrived, or when the host came online. */
  heardAt: number
}

export type Connection =
  | { state: "connecting" }
  | { state: "live" }
  | { state: "reconnecting"; attempt: number; retryAt: number }

export type DashboardState = {
  /** Null until the first snapshot arrives. */
  hosts: ReadonlyMap<HostId, HostEntry> | null
  jobs: JobsState
  /** Null until the first snapshot arrives. */
  services: ServicesMap | null
  connection: Connection
}

export type DashboardAction =
  | { type: "event"; event: BrowserEvent; receivedAt: number }
  | { type: "connection"; connection: Connection }
  | { type: "job_detail_loaded"; detail: JobDetail }
  | { type: "task_log_loading"; taskId: TaskId }
  | { type: "task_log_loaded"; taskId: TaskId; lines: readonly string[] }
  | { type: "task_log_error"; taskId: TaskId }

export const initialDashboardState: DashboardState = {
  hosts: null,
  jobs: initialJobsState,
  services: null,
  connection: { state: "connecting" },
}

/** Appends a newer sample. Returns `ring` itself for a late or duplicate one. */
function pushToRing(ring: readonly Telemetry[], sample: Telemetry): readonly Telemetry[] {
  const latest = ring.at(-1)
  if (latest && sample.at <= latest.at) {
    return latest.at - sample.at > CLOCK_RESET_MS ? [sample] : ring
  }
  const kept = ring.length >= RING_SIZE ? ring.slice(ring.length - RING_SIZE + 1) : ring
  return [...kept, sample]
}

function applyEvent(
  hosts: ReadonlyMap<HostId, HostEntry> | null,
  event: BrowserEvent,
  receivedAt: number,
): ReadonlyMap<HostId, HostEntry> | null {
  switch (event.type) {
    case "snapshot":
      return new Map(
        event.hosts.map(({ host, recent }) => [
          host.id,
          { host, ring: recent.reduce(pushToRing, hosts?.get(host.id)?.ring ?? []), heardAt: receivedAt },
        ]),
      )
    case "host_upserted": {
      const next = new Map(hosts ?? [])
      const previous = next.get(event.host.id)
      const wasOnline = previous !== undefined && previous.host.status !== "offline"
      next.set(event.host.id, {
        host: event.host,
        ring: previous?.ring ?? [],
        heardAt: wasOnline ? previous.heardAt : receivedAt,
      })
      return next
    }
    case "host_telemetry": {
      const entry = hosts?.get(event.host_id)
      if (!hosts || !entry) return hosts
      // A frame proves the host is alive even when its sample is dropped as late,
      // so an agent clock that stepped back does not make a healthy host look silent.
      const ring = pushToRing(entry.ring, event.sample)
      const next = new Map(hosts)
      next.set(event.host_id, { host: entry.host, ring, heardAt: receivedAt })
      return next
    }
    default:
      // Job events are handled by the jobs store.
      return hosts
  }
}

const NO_HOSTS: ReadonlySet<HostId> = new Set()

/** Online hosts with no new sample for SILENT_AFTER_MS. Offline hosts send nothing by design. */
export function silentHosts(hosts: ReadonlyMap<HostId, HostEntry> | null, now: number): ReadonlySet<HostId> {
  if (!hosts) return NO_HOSTS
  const silent = new Set<HostId>()
  for (const [id, entry] of hosts) {
    if (entry.host.status !== "offline" && now - entry.heardAt > SILENT_AFTER_MS) silent.add(id)
  }
  return silent.size === 0 ? NO_HOSTS : silent
}

export function dashboardReducer(state: DashboardState, action: DashboardAction): DashboardState {
  switch (action.type) {
    case "event": {
      const hosts = applyEvent(state.hosts, action.event, action.receivedAt)
      const jobs = jobsReducer(state.jobs, { type: "event", event: action.event })
      const services = servicesReducer(state.services, action.event)
      return hosts === state.hosts && jobs === state.jobs && services === state.services
        ? state
        : { ...state, hosts, jobs, services }
    }
    case "connection":
      return { ...state, connection: action.connection }
    case "job_detail_loaded":
    case "task_log_loading":
    case "task_log_loaded":
    case "task_log_error": {
      const jobs = jobsReducer(state.jobs, action)
      return jobs === state.jobs ? state : { ...state, jobs }
    }
  }
}
