import assert from "node:assert/strict"
import { test } from "node:test"
import type { Host } from "../src/gen/Host.ts"
import type { Job } from "../src/gen/Job.ts"
import { fleetStats } from "../src/lib/fleet.ts"
import type { HostEntry } from "../src/lib/hosts-store.ts"
import { hostMatchesWorkload, hostMismatchReasons, type HostMatchQuery } from "../src/lib/workloads.ts"
import { host as baseHost, sample } from "./fixtures.ts"

const GiB = 1024 ** 3

function gpu(index: number, vramGb: number, cuda: string | null): Host["spec"]["gpus"][number] {
  return {
    index,
    uuid: `g${index}`,
    name: `GPU ${index}`,
    vendor: "nvidia",
    vram_bytes: vramGb * GiB,
    driver_version: "560",
    cuda_version: cuda,
    power_limit_w: 300,
  }
}

function makeHost(id: string, spec: Partial<Host["spec"]>, status: Host["status"] = "idle"): Host {
  const h = baseHost(id, status)
  return { ...h, spec: { ...h.spec, ...spec } }
}

const docker = { docker: true, docker_gpu: false, ffmpeg: false, python: null, tailscale_ip: null, shell: true, powershell: false }
const dockerGpu = { ...docker, docker_gpu: true }

function codes(host: Host, query: HostMatchQuery): string[] {
  return hostMismatchReasons(host, query).map((r) => r.code)
}

test("hostMismatchReasons explains engine and version misses", () => {
  const ue = makeHost("ue", {
    engines: [{ engine: "unreal", version: "5.4.2", path: "/ue", source: "detected" }],
    gpus: [gpu(0, 24, "12.6")],
  })
  assert.deepEqual(codes(ue, { engine: "blender" }), ["engine_missing"])
  assert.deepEqual(codes(ue, { engine: "unreal", engineVersion: "5.5" }), ["engine_version"])
  assert.equal(hostMismatchReasons(ue, { engine: "unreal", engineVersion: "5.5" })[0].label, "No Unreal Engine 5.5 install")
  assert.deepEqual(codes(ue, { engine: "unreal", engineVersion: null }), [])
})

test("hostMismatchReasons explains Docker, GPU, VRAM, and CUDA misses", () => {
  const container = (overrides: Partial<Extract<HostMatchQuery, { engine: "container" }>> = {}): HostMatchQuery => ({
    engine: "container",
    useGpu: true,
    minVramBytes: 0,
    minCuda: null,
    wholeHost: false,
    ...overrides,
  })
  assert.deepEqual(codes(makeHost("a", {}), container()), ["no_docker"])
  assert.deepEqual(codes(makeHost("b", { capabilities: docker }), container()), ["no_docker_gpu"])
  assert.deepEqual(codes(makeHost("c", { capabilities: dockerGpu }), container()), ["no_gpu"])

  const mixed = makeHost("d", { capabilities: dockerGpu, gpus: [gpu(0, 24, "12.2"), gpu(1, 8, "12.6")] })
  assert.deepEqual(codes(mixed, container({ minVramBytes: 32 * GiB })), ["insufficient_vram"])
  assert.deepEqual(codes(mixed, container({ minCuda: "12.8" })), ["cuda_too_old"])
  assert.deepEqual(codes(mixed, container({ minVramBytes: 16 * GiB, minCuda: "12.4" })), ["no_single_gpu"])
  assert.deepEqual(codes(mixed, container({ minVramBytes: 16 * GiB, wholeHost: true })), ["insufficient_vram"])
  assert.deepEqual(codes(mixed, container({ minVramBytes: 8 * GiB })), [])

  // CPU-only command jobs match anywhere; Docker is not required for scripts.
  assert.deepEqual(codes(makeHost("e", {}), { engine: "command", minVramBytes: 0, minCuda: null, wholeHost: false }), [])
})

test("engine jobs need a GPU, except Unity with -nographics", () => {
  const engines: Host["spec"]["engines"] = [
    { engine: "blender", version: "4.2", path: "/b", source: "detected" },
    { engine: "unreal", version: "5.4", path: "/ue", source: "detected" },
    { engine: "unity", version: "6000.0.1f1", path: "/u", source: "detected" },
  ]
  const cpuOnly = makeHost("cpu", { engines })
  assert.deepEqual(codes(cpuOnly, { engine: "unity", engineVersion: null, noGraphics: true }), [])
  assert.deepEqual(codes(cpuOnly, { engine: "unity", engineVersion: null, noGraphics: false }), ["no_gpu"])
  assert.deepEqual(codes(cpuOnly, { engine: "unreal", engineVersion: null }), ["no_gpu"])
  assert.deepEqual(codes(cpuOnly, { engine: "blender" }), ["no_gpu"])
  const withGpu = makeHost("gpu", { engines, gpus: [gpu(0, 8, null)] })
  assert.deepEqual(codes(withGpu, { engine: "unity", engineVersion: null, noGraphics: false }), [])
})

test("scripts need a shell, which a Windows host without Git for Windows lacks", () => {
  const command: HostMatchQuery = { engine: "command", minVramBytes: 0, minCuda: null, wholeHost: false }
  const windows = makeHost("drewy", { capabilities: { ...docker, docker: false, shell: false } })
  assert.deepEqual(codes(windows, command), ["no_shell"])
  assert.match(hostMismatchReasons(windows, command)[0].label, /Git for Windows/)
})

test("hostMatchesWorkload agrees with an empty reason list", () => {
  const h = makeHost("f", { capabilities: dockerGpu, gpus: [gpu(0, 24, "12.6")] })
  const queries: HostMatchQuery[] = [
    { engine: "session", useGpu: true, minVramBytes: 16 * GiB, minCuda: "12.0", wholeHost: false },
    { engine: "distributed", useGpu: true, minVramBytes: 32 * GiB, minCuda: null, wholeHost: true },
    { engine: "unity", engineVersion: null, noGraphics: false },
  ]
  for (const query of queries) {
    assert.equal(hostMatchesWorkload(h, query), hostMismatchReasons(h, query).length === 0)
  }
})

test("fleetStats sums online hosts, GPU use, VRAM, and job counts", () => {
  const busy = makeHost("busy", { gpus: [gpu(0, 24, "12.6"), gpu(1, 24, "12.6")] }, "busy")
  const off = makeHost("off", { gpus: [gpu(0, 48, "12.6")] }, "offline")
  const reading = {
    ...sample(1),
    gpus: [
      { index: 0, util_pct: 95, vram_used_bytes: 20 * GiB, temp_c: 70, power_w: 300, sm_clock_mhz: null, mem_clock_mhz: null, fan_pct: null },
      { index: 1, util_pct: 2, vram_used_bytes: 1 * GiB, temp_c: 40, power_w: 30, sm_clock_mhz: null, mem_clock_mhz: null, fan_pct: null },
    ],
  }
  const entries: HostEntry[] = [
    { host: busy, ring: [reading], heardAt: 0 },
    { host: off, ring: [], heardAt: 0 },
  ]
  const jobs = (["running", "queued", "succeeded"] as const).map((status) => ({ status }) as Job)
  const stats = fleetStats(entries, jobs)
  assert.equal(stats.hostsTotal, 2)
  assert.equal(stats.hostsOnline, 1)
  assert.equal(stats.hostsBusy, 1)
  assert.equal(stats.gpusOnline, 2)
  assert.equal(stats.gpusInUse, 1)
  assert.equal(stats.vramTotal, 48 * GiB)
  assert.equal(stats.vramUsed, 21 * GiB)
  assert.equal(stats.jobsRunning, 1)
  assert.equal(stats.jobsQueued, 1)
})
