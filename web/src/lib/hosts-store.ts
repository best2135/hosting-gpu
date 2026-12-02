import type { BrowserEvent } from "@/gen/BrowserEvent"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import type { Telemetry } from "@/gen/Telemetry"

export const RING_SIZE = 120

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

function pushToRing(ring: readonly Telemetry[], sample: Telemetry): readonly Telemetry[] {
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
        event.hosts.map(({ host, recent }) => [host.id, { host, ring: recent.slice(-RING_SIZE) }]),
      )
    case "host_upserted": {
      const next = new Map(hosts ?? [])
      next.set(event.host.id, { host: event.host, ring: next.get(event.host.id)?.ring ?? [] })
      return next
    }
    case "host_telemetry": {
      const entry = hosts?.get(event.host_id)
      if (!hosts || !entry) return hosts
      const next = new Map(hosts)
      next.set(event.host_id, { host: entry.host, ring: pushToRing(entry.ring, event.sample) })
      return next
    }
  }
}

export function dashboardReducer(state: DashboardState, action: DashboardAction): DashboardState {
  switch (action.type) {
    case "event":
      return { ...state, hosts: applyEvent(state.hosts, action.event) }
    case "connection":
      return { ...state, connection: action.connection }
  }
}
