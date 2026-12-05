import assert from "node:assert/strict"
import { test } from "node:test"
import type { Service } from "../src/gen/Service.ts"
import { serviceCounts, servicesReducer, sortedServices, splitLogTimestamp } from "../src/lib/services.ts"

function service(id: string, overrides: Partial<Service> = {}): Service {
  return {
    id,
    name: id,
    owner: "me@dev",
    host: "h1",
    spec: { image: "node:22-alpine", command: [], env: [], inputs: [], use_gpu: false, persist_data: false },
    running: true,
    revision: 1,
    created_at: 0,
    updated_at: 0,
    state: "running",
    restart_count: 0,
    exit_code: null,
    started_at: 1,
    error: null,
    ...overrides,
  }
}

test("a snapshot replaces services and an older coordinator's snapshot has none", () => {
  const first = servicesReducer(null, { type: "snapshot", hosts: [], jobs: [], active_tasks: [], services: [service("b"), service("a")] })
  assert.deepEqual(sortedServices(first)?.map((s) => s.id), ["a", "b"])
  const old = servicesReducer(first, { type: "snapshot", hosts: [], jobs: [], active_tasks: [] })
  assert.equal(old?.size, 0)
})

test("upserts replace a service and removals drop it", () => {
  let state = servicesReducer(null, { type: "snapshot", hosts: [], jobs: [], active_tasks: [], services: [service("a")] })
  state = servicesReducer(state, { type: "service_upserted", service: service("a", { state: "restarting", restart_count: 2 }) })
  assert.equal(state?.get("a")?.restart_count, 2)
  const same = servicesReducer(state, { type: "service_removed", id: "zzz" })
  assert.equal(same, state)
  state = servicesReducer(state, { type: "service_removed", id: "a" })
  assert.equal(state?.size, 0)
})

test("counts running services and wanted ones that are not", () => {
  const counts = serviceCounts([
    service("a"),
    service("b", { state: "host_paused" }),
    service("c", { state: "stopped", running: false }),
  ])
  assert.deepEqual(counts, { running: 1, attention: 1 })
})

test("splits docker timestamps off log lines", () => {
  assert.deepEqual(splitLogTimestamp("2026-12-05T14:19:49.514908192Z boot #3"), { at: Date.UTC(2026, 11, 5, 14, 19, 49), text: "boot #3" })
  assert.deepEqual(splitLogTimestamp("plain"), { at: null, text: "plain" })
})
