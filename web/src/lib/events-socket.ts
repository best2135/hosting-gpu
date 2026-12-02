import type { BrowserEvent } from "@/gen/BrowserEvent"
import type { Connection } from "@/lib/hosts-store"

const BASE_DELAY_MS = 500
const MAX_DELAY_MS = 15_000
const EVENT_TYPES = new Set<string>(["snapshot", "host_upserted", "host_telemetry"])

function parseEvent(raw: unknown): BrowserEvent | null {
  if (typeof raw !== "string") return null
  try {
    const value: unknown = JSON.parse(raw)
    if (typeof value === "object" && value !== null && "type" in value && EVENT_TYPES.has(String(value.type))) {
      return value as BrowserEvent
    }
  } catch {
    // A malformed frame is dropped; the next snapshot or delta repairs state.
  }
  return null
}

export type EventsSocket = {
  retryNow: () => void
  close: () => void
}

/** One WebSocket to `/api/events` that reconnects with jittered exponential backoff. */
export function openEventsSocket(
  onEvent: (event: BrowserEvent) => void,
  onConnection: (connection: Connection) => void,
): EventsSocket {
  const url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/events`
  let socket: WebSocket | null = null
  let timer: ReturnType<typeof setTimeout> | undefined
  let attempt = 0
  let closed = false

  const connect = () => {
    clearTimeout(timer)
    socket = new WebSocket(url)
    socket.onopen = () => {
      attempt = 0
      onConnection({ state: "live" })
    }
    socket.onmessage = (message) => {
      const event = parseEvent(message.data)
      if (event) onEvent(event)
    }
    socket.onclose = () => {
      socket = null
      if (closed) return
      attempt += 1
      const delay = Math.min(MAX_DELAY_MS, BASE_DELAY_MS * 2 ** (attempt - 1)) * (0.75 + Math.random() * 0.5)
      onConnection({ state: "reconnecting", attempt, retryAt: Date.now() + delay })
      timer = setTimeout(connect, delay)
    }
  }

  connect()

  return {
    retryNow: () => {
      if (closed || socket) return
      onConnection({ state: "connecting" })
      connect()
    },
    close: () => {
      closed = true
      clearTimeout(timer)
      socket?.close()
    },
  }
}
