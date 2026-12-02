import type { BrowserEvent } from "@/gen/BrowserEvent"
import type { Connection } from "@/lib/hosts-store"

const BASE_DELAY_MS = 500
const MAX_DELAY_MS = 15_000
const SNAPSHOT_DEADLINE_MS = 5_000
const STABLE_AFTER_MS = 10_000
const EVENT_TYPES = new Set<string>([
  "snapshot",
  "host_upserted",
  "host_telemetry",
  "job_upserted",
  "task_upserted",
  "task_log",
])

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
  /** Drops the current connection and reconnects with backoff, for a stream that went quiet without closing. */
  reconnect: () => void
  close: () => void
}

/**
 * One WebSocket to `/api/events` that reconnects with jittered exponential backoff.
 * The connection is live once its snapshot arrives. A socket with no snapshot after
 * SNAPSHOT_DEADLINE_MS is treated as stalled. Backoff resets only after STABLE_AFTER_MS
 * live, so a stream that keeps stalling backs off instead of reconnecting in a loop.
 */
export function openEventsSocket(
  onEvent: (event: BrowserEvent, receivedAt: number) => void,
  onConnection: (connection: Connection) => void,
): EventsSocket {
  const url = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/events`
  let socket: WebSocket | null = null
  let retryTimer: ReturnType<typeof setTimeout> | undefined
  let snapshotTimer: ReturnType<typeof setTimeout> | undefined
  let stableTimer: ReturnType<typeof setTimeout> | undefined
  let attempt = 0
  let closed = false

  const drop = () => {
    clearTimeout(snapshotTimer)
    clearTimeout(stableTimer)
    if (!socket) return
    socket.onmessage = null
    socket.onclose = null
    socket.close()
    socket = null
  }

  const retryLater = () => {
    drop()
    if (closed) return
    attempt += 1
    const delay = Math.min(MAX_DELAY_MS, BASE_DELAY_MS * 2 ** (attempt - 1)) * (0.75 + Math.random() * 0.5)
    onConnection({ state: "reconnecting", attempt, retryAt: Date.now() + delay })
    retryTimer = setTimeout(connect, delay)
  }

  const connect = () => {
    clearTimeout(retryTimer)
    socket = new WebSocket(url)
    snapshotTimer = setTimeout(retryLater, SNAPSHOT_DEADLINE_MS)
    socket.onmessage = (message) => {
      const event = parseEvent(message.data)
      if (!event) return
      onEvent(event, Date.now())
      if (event.type === "snapshot") {
        clearTimeout(snapshotTimer)
        clearTimeout(stableTimer)
        stableTimer = setTimeout(() => (attempt = 0), STABLE_AFTER_MS)
        onConnection({ state: "live" })
      }
    }
    socket.onclose = retryLater
  }

  connect()

  return {
    retryNow: () => {
      if (closed || socket) return
      onConnection({ state: "connecting" })
      connect()
    },
    reconnect: () => {
      if (closed || !socket) return
      retryLater()
    },
    close: () => {
      closed = true
      clearTimeout(retryTimer)
      drop()
    },
  }
}
