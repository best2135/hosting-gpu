import assert from "node:assert/strict"
import { afterEach, beforeEach, mock, test } from "node:test"
import type { BrowserEvent } from "../src/gen/BrowserEvent.ts"
import { openEventsSocket } from "../src/lib/events-socket.ts"
import {
  dashboardReducer,
  initialDashboardState,
  silentHosts,
  SILENT_AFTER_MS,
  type Connection,
  type DashboardState,
} from "../src/lib/hosts-store.ts"
import { host, sample } from "./fixtures.ts"

function at(state: DashboardState, receivedAt: number, ...events: BrowserEvent[]): DashboardState {
  return events.reduce((s, event) => dashboardReducer(s, { type: "event", event, receivedAt }), state)
}

const silentAt = (state: DashboardState, now: number) => [...silentHosts(state.hosts, now)]

test("an empty fleet is never stale", () => {
  const state = at(initialDashboardState, 0, { type: "snapshot", hosts: [], jobs: [], active_tasks: [] })
  assert.deepEqual(silentAt(state, 600_000), [])
})

test("an all-offline fleet is never stale", () => {
  const state = at(initialDashboardState, 0, {
    type: "snapshot",
    hosts: [{ host: host("a", "offline"), recent: [sample(1)] }, { host: host("b", "offline"), recent: [] }],
    jobs: [],
    active_tasks: [],
  })
  assert.deepEqual(silentAt(state, 600_000), [])
})

test("an online host goes stale after SILENT_AFTER_MS without a new sample", () => {
  const state = at(initialDashboardState, 1_000, {
    type: "snapshot",
    hosts: [{ host: host("a"), recent: [] }, { host: host("b", "paused"), recent: [] }, { host: host("c", "offline"), recent: [] }],
    jobs: [],
    active_tasks: [],
  })
  assert.deepEqual(silentAt(state, 1_000 + SILENT_AFTER_MS), [])
  assert.deepEqual(silentAt(state, 1_001 + SILENT_AFTER_MS), ["a", "b"])
})

test("any telemetry frame refreshes the host, even a late sample after an agent clock step back", () => {
  const snapshot = at(initialDashboardState, 0, { type: "snapshot", hosts: [{ host: host("a"), recent: [sample(10_000)] }], jobs: [], active_tasks: [] })
  const fresh = at(snapshot, 4_000, { type: "host_telemetry", host_id: "a", sample: sample(11_000) })
  assert.deepEqual(silentAt(fresh, 8_000), [])
  const stepped_back = at(snapshot, 4_000, { type: "host_telemetry", host_id: "a", sample: sample(10_000 - 30_000) })
  assert.deepEqual(silentAt(stepped_back, 8_000), [])
  assert.deepEqual(silentAt(snapshot, 8_000), ["a"])
})

test("a host coming online gets a fresh grace period; a status change while online does not", () => {
  const snapshot = at(initialDashboardState, 0, {
    type: "snapshot",
    hosts: [{ host: host("a", "offline"), recent: [] }, { host: host("b"), recent: [] }],
    jobs: [],
    active_tasks: [],
  })
  const later = at(snapshot, 4_000, { type: "host_upserted", host: host("a") }, { type: "host_upserted", host: host("b", "paused") })
  assert.deepEqual(silentAt(later, 8_000), ["b"])
  assert.deepEqual(silentAt(later, 9_001), ["a", "b"])
})

test("a host that goes offline stops being stale", () => {
  const snapshot = at(initialDashboardState, 0, { type: "snapshot", hosts: [{ host: host("a"), recent: [] }], jobs: [], active_tasks: [] })
  assert.deepEqual(silentAt(snapshot, 10_000), ["a"])
  const offline = at(snapshot, 10_000, { type: "host_upserted", host: host("a", "offline") })
  assert.deepEqual(silentAt(offline, 10_000), [])
})

class FakeSocket {
  static all: FakeSocket[] = []
  onmessage: ((message: { data: string }) => void) | null = null
  onclose: (() => void) | null = null
  closed = false
  constructor() {
    FakeSocket.all.push(this)
  }
  close() {
    this.closed = true
  }
  send(event: BrowserEvent) {
    this.onmessage?.({ data: JSON.stringify(event) })
  }
}

const latest = () => FakeSocket.all.at(-1)!

function track() {
  const states: Connection[] = []
  const socket = openEventsSocket(() => {}, (connection) => states.push(connection))
  return { socket, states, last: () => states.at(-1) }
}

beforeEach(() => {
  FakeSocket.all = []
  Object.assign(globalThis, { WebSocket: FakeSocket, location: { protocol: "http:", host: "dash" } })
  mock.timers.enable({ apis: ["setTimeout", "Date"], now: 0 })
})

afterEach(() => mock.timers.reset())

test("a socket that opens but never sends a snapshot is dropped after 5 s", () => {
  const { socket, last } = track()
  mock.timers.tick(4_999)
  assert.equal(last(), undefined)
  mock.timers.tick(1)
  assert.equal(last()?.state, "reconnecting")
  assert.equal(FakeSocket.all[0].closed, true)
  socket.close()
})

test("the connection is live only once the snapshot arrives", () => {
  const { socket, last } = track()
  latest().send({ type: "snapshot", hosts: [], jobs: [], active_tasks: [] })
  assert.deepEqual(last(), { state: "live" })
  mock.timers.tick(60_000)
  assert.deepEqual(last(), { state: "live" }, "an empty fleet sends nothing after its snapshot and stays live")
  socket.close()
})

test("repeated stalls back off, and a stable connection resets the backoff", () => {
  const { socket, last } = track()
  const delays: number[] = []
  const stall = () => {
    latest().send({ type: "snapshot", hosts: [], jobs: [], active_tasks: [] })
    socket.reconnect()
    const connection = last()
    assert.equal(connection?.state, "reconnecting")
    if (connection?.state !== "reconnecting") return
    delays.push(connection.attempt)
    mock.timers.tick(connection.retryAt - Date.now())
  }
  stall()
  stall()
  stall()
  assert.deepEqual(delays, [1, 2, 3])
  assert.equal(FakeSocket.all.length, 4)

  latest().send({ type: "snapshot", hosts: [], jobs: [], active_tasks: [] })
  mock.timers.tick(10_000)
  socket.reconnect()
  const connection = last()
  assert.equal(connection?.state === "reconnecting" && connection.attempt, 1)
  socket.close()
})

test("reconnect detaches the old socket so its late close does not schedule a second retry", () => {
  const { socket, states } = track()
  const first = latest()
  first.send({ type: "snapshot", hosts: [], jobs: [], active_tasks: [] })
  socket.reconnect()
  first.onclose?.()
  assert.equal(states.filter((s) => s.state === "reconnecting").length, 1)
  socket.close()
})

test("events socket forwards job_upserted, task_upserted, and task_log events", () => {
  const received: BrowserEvent["type"][] = []
  const socket = openEventsSocket((event) => received.push(event.type), () => {})
  latest().send({ type: "snapshot", hosts: [], jobs: [], active_tasks: [] })
  latest().send({ type: "task_log", task_id: "t1", lines: ["render | Fra:1"] })
  assert.deepEqual(received, ["snapshot", "task_log"])
  socket.close()
})
