import type { BrowserEvent } from "@/gen/BrowserEvent"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import type { Telemetry } from "@/gen/Telemetry"

export const RING_SIZE = 120
/** A sample this much older than the latest means the agent's clock went back, not a late delivery. */
export const CLOCK_RESET_MS = 60_000

export type HostEntry = {
  host: Host
  /** Oldest first, at most RING_SIZE samples. */
  ring: readonly Telemetry[]
}

export type Connection =
  | { state: "connecting" }
  | { state: "live" }
  | { state: "reconnecting"; attempt: number; retryAt: number }

export type DashboardState = {
  /** Null until the first snapshot arrives. */
  hosts: ReadonlyMap<HostId, HostEntry> | null
  connection: Connection
}

export type DashboardAction =
  | { type: "event"; event: BrowserEvent }
  | { type: "connection"; connection: Connection }

export const initialDashboardState: DashboardState = {
  hosts: null,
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
): ReadonlyMap<HostId, HostEntry> | null {
  switch (event.type) {
    case "snapshot":
      return new Map(
        event.hosts.map(({ host, recent }) => [
          host.id,
          { host, ring: recent.reduce(pushToRing, hosts?.get(host.id)?.ring ?? []) },
        ]),
      )
    case "host_upserted": {
      const next = new Map(hosts ?? [])
      next.set(event.host.id, { host: event.host, ring: next.get(event.host.id)?.ring ?? [] })
      return next
    }
    case "host_telemetry": {
      const entry = hosts?.get(event.host_id)
      if (!hosts || !entry) return hosts
      const ring = pushToRing(entry.ring, event.sample)
      if (ring === entry.ring) return hosts
      const next = new Map(hosts)
      next.set(event.host_id, { host: entry.host, ring })
      return next
    }
  }
}

export function dashboardReducer(state: DashboardState, action: DashboardAction): DashboardState {
  switch (action.type) {
    case "event": {
      const hosts = applyEvent(state.hosts, action.event)
      return hosts === state.hosts ? state : { ...state, hosts }
    }
    case "connection":
      return { ...state, connection: action.connection }
  }
}
