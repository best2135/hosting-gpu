import assert from "node:assert/strict"
import { test } from "node:test"
import type { BrowserEvent } from "../src/gen/BrowserEvent.ts"
import { dashboardReducer, initialDashboardState, RING_SIZE, type DashboardState } from "../src/lib/hosts-store.ts"
import { host, sample } from "./fixtures.ts"

function apply(state: DashboardState, ...events: BrowserEvent[]): DashboardState {
  return events.reduce((s, event) => dashboardReducer(s, { type: "event", event, receivedAt: 0 }), state)
}

function telemetry(at: number, id = "a"): BrowserEvent {
  return { type: "host_telemetry", host_id: id, sample: sample(at) }
}

function ringOf(state: DashboardState, id = "a"): number[] {
  return state.hosts?.get(id)?.ring.map((s) => s.at) ?? []
}

const start = apply(initialDashboardState, { type: "snapshot", hosts: [{ host: host("a"), recent: [sample(1_000), sample(2_000)] }], jobs: [], active_tasks: [] })

test("a newer delta appends", () => {
  assert.deepEqual(ringOf(apply(start, telemetry(3_000))), [1_000, 2_000, 3_000])
})

test("a duplicate or late delta is dropped from the ring", () => {
  assert.deepEqual(ringOf(apply(start, telemetry(2_000))), [1_000, 2_000])
  assert.deepEqual(ringOf(apply(start, telemetry(1_500))), [1_000, 2_000])
  assert.deepEqual(ringOf(apply(start, telemetry(3_000), telemetry(2_500), telemetry(4_000))), [1_000, 2_000, 3_000, 4_000])
})

test("a clock jump back of more than a minute restarts the ring", () => {
  const jumped = apply(start, telemetry(2_000 - 61_000), telemetry(2_000 - 60_000))
  assert.deepEqual(ringOf(jumped), [2_000 - 61_000, 2_000 - 60_000])
})

test("a jump back of exactly a minute is still a late sample", () => {
  assert.deepEqual(ringOf(apply(start, telemetry(2_000 - 60_000))), [1_000, 2_000])
})

test("a snapshot keeps newer samples already held and appends only newer ones", () => {
  const held = apply(start, telemetry(3_000))
  const resnapshot = apply(held, {
    type: "snapshot",
    hosts: [{ host: host("a"), recent: [sample(2_000), sample(3_000), sample(4_000), sample(3_500), sample(4_000), sample(5_000)] }],
    jobs: [],
    active_tasks: [],
  })
  assert.deepEqual(ringOf(resnapshot), [1_000, 2_000, 3_000, 4_000, 5_000])
})

test("a snapshot with out-of-order samples for a new host keeps only the increasing run", () => {
  const state = apply(initialDashboardState, {
    type: "snapshot",
    hosts: [{ host: host("b"), recent: [sample(1_000), sample(3_000), sample(2_000), sample(3_000), sample(4_000)] }],
    jobs: [],
    active_tasks: [],
  })
  assert.deepEqual(ringOf(state, "b"), [1_000, 3_000, 4_000])
})

test("the ring holds at most RING_SIZE samples", () => {
  const events = Array.from({ length: RING_SIZE + 5 }, (_, i) => telemetry(3_000 + i * 1_000))
  const ring = ringOf(apply(start, ...events))
  assert.equal(ring.length, RING_SIZE)
  assert.equal(ring.at(-1), 3_000 + (RING_SIZE + 4) * 1_000)
})
