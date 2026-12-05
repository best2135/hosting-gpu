import type { BrowserEvent } from "@/gen/BrowserEvent"
import type { CreateService } from "@/gen/CreateService"
import type { Service } from "@/gen/Service"
import type { ServiceId } from "@/gen/ServiceId"
import type { ServiceState } from "@/gen/ServiceState"
import { HttpError } from "./api.ts"

export type ServicesMap = ReadonlyMap<ServiceId, Service>

/** Null until the first snapshot. */
export function servicesReducer(services: ServicesMap | null, event: BrowserEvent): ServicesMap | null {
  switch (event.type) {
    case "snapshot":
      return new Map((event.services ?? []).map((service) => [service.id, service]))
    case "service_upserted": {
      const next = new Map(services ?? [])
      next.set(event.service.id, event.service)
      return next
    }
    case "service_removed": {
      if (!services?.has(event.id)) return services
      const next = new Map(services)
      next.delete(event.id)
      return next
    }
    default:
      return services
  }
}

/** Alphabetical, so a service keeps its place as its state changes. */
export function sortedServices(services: ServicesMap | null): Service[] | null {
  if (!services) return null
  return [...services.values()].sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id))
}

export type StateTone = "idle" | "busy" | "paused" | "offline" | "destructive"

export const SERVICE_STATE: Record<ServiceState, { label: string; tone: StateTone; pulse?: boolean }> = {
  starting: { label: "Starting", tone: "busy", pulse: true },
  running: { label: "Running", tone: "idle" },
  restarting: { label: "Restarting", tone: "destructive", pulse: true },
  stopped: { label: "Stopped", tone: "offline" },
  host_paused: { label: "Host paused", tone: "paused" },
  host_offline: { label: "Host offline", tone: "offline" },
}

export function serviceCounts(services: readonly Service[]): { running: number; attention: number } {
  let running = 0
  let attention = 0
  for (const service of services) {
    if (service.state === "running") running += 1
    else if (service.running) attention += 1
  }
  return { running, attention }
}

async function failure(response: Response): Promise<HttpError> {
  const body = (await response.text()).trim()
  return new HttpError(response, body || undefined)
}

/** Creates a service, or redeploys `id` with the new settings. */
export async function saveService(id: ServiceId | null, request: CreateService, signal?: AbortSignal): Promise<Service> {
  const response = await fetch(id ? `/api/services/${encodeURIComponent(id)}` : "/api/services", {
    method: id ? "PUT" : "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(request),
    signal,
  })
  if (!response.ok) throw await failure(response)
  return (await response.json()) as Service
}

export type ServiceAction = "start" | "stop" | "restart"

export async function serviceAction(id: ServiceId, action: ServiceAction): Promise<Service> {
  const response = await fetch(`/api/services/${encodeURIComponent(id)}/${action}`, { method: "POST" })
  if (!response.ok) throw await failure(response)
  return (await response.json()) as Service
}

export async function deleteService(id: ServiceId): Promise<void> {
  const response = await fetch(`/api/services/${encodeURIComponent(id)}`, { method: "DELETE" })
  if (!response.ok) throw await failure(response)
}

export async function fetchServiceLogs(id: ServiceId, tail: number, signal?: AbortSignal): Promise<string[]> {
  const response = await fetch(`/api/services/${encodeURIComponent(id)}/logs?tail=${tail}`, { signal })
  if (!response.ok) throw await failure(response)
  const text = await response.text()
  if (text.length === 0) return []
  const lines = text.split(/\r?\n/)
  if (lines.at(-1) === "") lines.pop()
  return lines
}

/** Docker log lines start with an RFC 3339 UTC timestamp, returned as unix ms. */
export function splitLogTimestamp(line: string): { at: number | null; text: string } {
  const match = /^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.\d+)?Z\s?(.*)$/.exec(line)
  return match ? { at: Date.parse(`${match[1]}Z`), text: match[2] } : { at: null, text: line }
}
