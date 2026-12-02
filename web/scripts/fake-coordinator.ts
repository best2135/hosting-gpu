import { readFile } from "node:fs/promises"
import { createServer } from "node:http"
import type { IncomingMessage, ServerResponse } from "node:http"
import path from "node:path"
import { parseArgs } from "node:util"
import { WebSocket, WebSocketServer } from "ws"
import type { BrowserEvent } from "../src/gen/BrowserEvent.ts"
import type { EngineInstall } from "../src/gen/EngineInstall.ts"
import type { GpuSpec } from "../src/gen/GpuSpec.ts"
import type { Host } from "../src/gen/Host.ts"
import type { HostSpec } from "../src/gen/HostSpec.ts"
import type { HostWithRecent } from "../src/gen/HostWithRecent.ts"
import type { Me } from "../src/gen/Me.ts"
import type { Telemetry } from "../src/gen/Telemetry.ts"
import type { TelemetryRollup } from "../src/gen/TelemetryRollup.ts"

const second = 1_000
const minute = 60 * second
const GiB = 1024 ** 3
const recentLimit = 120

function clamp(value: number, min: number, max: number) {
  return Math.min(max, Math.max(min, value))
}

const { values: options } = parseArgs({
  options: {
    port: { type: "string", default: "7420" },
    login: { type: "string", default: "dhruv@github" },
    hosts: { type: "string", default: "10" },
    stable: { type: "boolean" },
    "web-dir": { type: "string" },
    /** Answer every /api route with 401, as the real coordinator does for a caller Tailscale can't name. */
    anonymous: { type: "boolean" },
  },
})

function integerFlag(flag: string, raw: string, min: number, max: number) {
  const value = Number(raw)
  if (!/^\d+$/.test(raw) || !Number.isInteger(value) || value < min || value > max) {
    throw new Error(`--${flag} must be an integer from ${min} to ${max}`)
  }
  return value
}

const port = integerFlag("port", options.port, 1, 65_535)
const hostCount = integerFlag("hosts", options.hosts, 0, 10)
const login = options.login
const loginName = login.split("@")[0] || login
const me: Me = { login, display_name: loginName.charAt(0).toUpperCase() + loginName.slice(1) }

type GpuModel = Omit<GpuSpec, "index" | "uuid">

function nvidia(name: string, vramGiB: number, powerLimit: number, driver = "570.133.07"): GpuModel {
  return {
    name: `NVIDIA GeForce ${name}`, vendor: "nvidia", vram_bytes: vramGiB * GiB,
    driver_version: driver, cuda_version: "12.8", power_limit_w: powerLimit,
  }
}

const rtx4090 = nvidia("RTX 4090", 24, 450)
const rtx4080 = nvidia("RTX 4080 SUPER", 16, 320)
const rtx3090 = nvidia("RTX 3090", 24, 350)
const rtx3080 = nvidia("RTX 3080", 10, 320)
const rtx3060 = nvidia("RTX 3060", 12, 170)
const a4000 = { ...nvidia("RTX A4000", 16, 140), name: "NVIDIA RTX A4000" }
const m3Max: GpuModel = {
  name: "Apple M3 Max (40-core GPU)", vendor: "apple", vram_bytes: 64 * GiB,
  driver_version: "Metal 3", cuda_version: null, power_limit_w: null,
}
const rx7900: GpuModel = {
  name: "AMD Radeon RX 7900 XTX", vendor: "amd", vram_bytes: 24 * GiB,
  driver_version: "Mesa 25.0.3", cuda_version: null, power_limit_w: 355,
}

const ubuntu = { os: "Ubuntu 24.04.2 LTS", kernel: "6.8.0-57-generic" }
const fedora = { os: "Fedora Linux 42", kernel: "6.14.5-300.fc42.x86_64" }
const windows = { os: "Windows 11 Pro 24H2", kernel: "10.0.26100" }
const macOS = { os: "macOS Sequoia 15.4", kernel: "Darwin 24.4.0" }

const blender: EngineInstall = { engine: "blender", version: "4.5.1", path: "/opt/blender-4.5.1/blender" }
const unreal: EngineInstall = { engine: "unreal", version: "5.5.4", path: "/opt/UnrealEngine/Engine/Binaries/Linux/UnrealEditor" }
const unity: EngineInstall = { engine: "unity", version: "6000.0.42f1", path: "/opt/Unity/Hub/Editor/6000.0.42f1/Editor/Unity" }
const windowsBlender: EngineInstall = {
  engine: "blender", version: "4.3.2", path: "C:/Program Files/Blender Foundation/Blender 4.3/blender.exe",
}
const windowsUnreal: EngineInstall = {
  engine: "unreal", version: "5.4.4", path: "C:/Program Files/Epic Games/UE_5.4/Engine/Binaries/Win64/UnrealEditor.exe",
}
const macBlender: EngineInstall = {
  engine: "blender", version: "4.4.3", path: "/Applications/Blender.app/Contents/MacOS/Blender",
}
const macUnity: EngineInstall = {
  engine: "unity", version: "6000.0.40f1", path: "/Applications/Unity/Hub/Editor/6000.0.40f1/Unity.app/Contents/MacOS/Unity",
}

function cpu(model: string, physical_cores: number, threads: number, max_mhz: number): HostSpec["cpu"] {
  return { model, physical_cores, threads, max_mhz }
}

function disk(mount: string, sizeGiB: number): HostSpec["disks"][number] {
  return { mount, total_bytes: sizeGiB * GiB }
}

type FleetEntry = {
  id: Host["id"]
  owner: Host["owner"]
  spec: Omit<HostSpec, "agent_version" | "ram_bytes" | "gpus">
  ramGiB: number
  gpus: GpuModel[]
  status?: Host["status"]
}

const otherOwners = ["maya@github", "alex@github", "nina@github", "sam@github"]
  .filter((owner) => owner !== me.login)
const [ownerA, ownerB, ownerC] = otherOwners

const fleet: FleetEntry[] = [
  {
    id: "d711a2df-de8c-4eef-9c56-5e267ca32e11", owner: me.login, ramGiB: 128, gpus: [rtx4090],
    spec: {
      ...ubuntu, hostname: "atlas", cpu: cpu("AMD Ryzen 9 7950X", 16, 32, 5700),
      disks: [disk("/", 1024), disk("/renders", 4096)], engines: [blender, unreal],
    },
  },
  {
    id: "82c6023f-61e5-4a87-a8bc-65e426c74922", owner: ownerA, ramGiB: 64, gpus: [rtx4080], status: "busy",
    spec: {
      ...windows, hostname: "ember", cpu: cpu("Intel Core i7-14700K", 20, 28, 5600),
      disks: [disk("C:/", 1024), disk("D:/", 2048)], engines: [windowsBlender, windowsUnreal],
    },
  },
  {
    id: "18f745c8-9901-44c0-bae0-476103a86933", owner: me.login, ramGiB: 256, gpus: [rtx3090, rtx3090],
    spec: {
      ...ubuntu, hostname: "twin-peaks", cpu: cpu("AMD Threadripper PRO 5975WX", 32, 64, 4500),
      disks: [disk("/", 512), disk("/renders", 8192)], engines: [blender, unreal, unity],
    },
  },
  {
    id: "981cd889-1a10-4e99-9424-b99eb151d244", owner: ownerB, ramGiB: 64, gpus: [m3Max],
    spec: {
      ...macOS, hostname: "juniper", cpu: cpu("Apple M3 Max", 16, 16, 4050),
      disks: [disk("/", 2048)], engines: [macBlender, macUnity],
    },
  },
  {
    id: "e35ee021-3674-4d23-9fb4-da7c46742a55", owner: ownerC, ramGiB: 64, gpus: [rx7900],
    spec: {
      ...fedora, hostname: "redwood", cpu: cpu("AMD Ryzen 9 7900X", 12, 24, 5600),
      disks: [disk("/", 2048), disk("/scratch", 2048)], engines: [blender, unity],
    },
  },
  {
    id: "3dab9184-ac6e-4644-8fb4-20c14545c566", owner: me.login, ramGiB: 32, gpus: [rtx3060], status: "paused",
    spec: {
      ...ubuntu, hostname: "sparrow", cpu: cpu("AMD Ryzen 5 5600X", 6, 12, 4600),
      disks: [disk("/", 512), disk("/renders", 1024)], engines: [blender],
    },
  },
  {
    id: "c22c3fd5-ccf2-4ab3-9efc-fbeda44ae777", owner: ownerA, ramGiB: 32, gpus: [rtx3080],
    spec: {
      ...windows, hostname: "kestrel", cpu: cpu("Intel Core i9-10900K", 10, 20, 5300),
      disks: [disk("C:/", 1024)], engines: [windowsBlender, windowsUnreal],
    },
  },
  {
    id: "73f4b944-d156-43ed-a9f1-689b06cb4888", owner: ownerB, ramGiB: 96, gpus: [a4000],
    spec: {
      ...ubuntu, hostname: "forge", cpu: cpu("Intel Xeon W-2245", 8, 16, 4700),
      disks: [disk("/", 1024), disk("/projects", 4096)], engines: [blender, unreal],
    },
  },
  {
    id: "b7163bd5-141b-438e-b850-f9323c154499", owner: ownerC, ramGiB: 48, gpus: [rtx4080],
    spec: {
      ...fedora, hostname: "mistral", cpu: cpu("AMD Ryzen 7 7700X", 8, 16, 5400),
      disks: [disk("/", 2048)], engines: [blender, unity],
    },
  },
  {
    id: "508ed26a-fa39-4002-a551-4714addd3baa", owner: ownerC, ramGiB: 32, gpus: [rtx3060], status: "offline",
    spec: {
      ...windows, hostname: "waypoint", cpu: cpu("Intel Core i5-12600K", 10, 16, 4900),
      disks: [disk("C:/", 512), disk("D:/", 2048)], engines: [windowsBlender],
    },
  },
]

type SimulatedHost = {
  view: HostWithRecent
  seed: number
  burstSeconds: number
}

function liveSample(state: SimulatedHost, at: number): Telemetry {
  const { host, recent } = state.view
  const previous = recent.at(-1)
  const paused = host.status === "paused"
  if (paused) {
    state.burstSeconds = 0
  } else if (state.burstSeconds > 0) {
    state.burstSeconds--
  } else if (Math.random() < 0.028) {
    state.burstSeconds = 12 + Math.floor(Math.random() * 46)
  }

  const gpus = host.spec.gpus.map((gpu, index) => {
    const prior = previous?.gpus[index]
    const target = paused ? 3 : host.status === "busy" ? 94 : state.burstSeconds > 0 ? 96 : 18 + state.seed * 2
    const util = clamp((prior?.util_pct ?? target) * 0.82 + target * 0.18 + Math.random() * 12 - 6, 0, 100)
    const temp = clamp((prior?.temp_c ?? 40) * 0.92 + (37 + util * 0.48) * 0.08, 35, 85)
    const powerLimit = gpu.power_limit_w

    return {
      index: gpu.index,
      util_pct: Math.round(util),
      vram_used_bytes: Math.round(gpu.vram_bytes * (0.06 + util * 0.0085)),
      temp_c: Math.round(temp * 10) / 10,
      power_w: powerLimit === null ? null : Math.round(powerLimit * (0.07 + util * 0.0092)),
      sm_clock_mhz: Math.round(300 + util * 23),
      mem_clock_mhz: Math.round(400 + util * 19),
      fan_pct: gpu.vendor === "apple" ? null : Math.round(clamp((temp - 38) * 1.65, 0, 100)),
    }
  })
  const load = Math.max(...gpus.map((gpu) => gpu.util_pct)) / 100
  const diskBytes = host.spec.disks.reduce((total, disk) => total + disk.total_bytes, 0)
  const diskFree = previous?.disk_free_bytes ?? diskBytes * (0.28 + state.seed * 0.035)

  return {
    at, gpus,
    cpu_util_pct: Math.round(3 + load * 72 + Math.random() * 8),
    ram_used_bytes: Math.round(host.spec.ram_bytes * (0.16 + load * 0.64 + Math.random() * 0.04)),
    disk_free_bytes: Math.round(clamp(diskFree - load * Math.random() * 4_000_000, diskBytes * 0.12, diskBytes)),
    net_rx_bytes_per_s: Math.round(10_000 + load * Math.random() * 24_000_000),
    net_tx_bytes_per_s: Math.round(4_000 + load * Math.random() * 8_000_000),
  }
}

const boot = Date.now()
const states = new Map(fleet.slice(0, hostCount).map((entry, index) => {
  const status = entry.status ?? "idle"
  const host: Host = {
    id: entry.id, owner: entry.owner, status,
    last_seen: status === "offline" ? boot - 180 * minute : boot,
    spec: {
      ...entry.spec, agent_version: "0.1.0", ram_bytes: entry.ramGiB * GiB,
      gpus: entry.gpus.map((gpu, index) => ({
        ...gpu, index, uuid: `9${entry.id.slice(1, -1)}${index}`,
      })),
    },
  }
  const state: SimulatedHost = { view: { host, recent: [] }, seed: index + 1, burstSeconds: 0 }
  for (let age = recentLimit - 1; age >= 0; age--) {
    state.view.recent.push(liveSample(state, host.last_seen - age * second))
  }
  return [host.id, state]
}))

function noise(seed: number, index: number) {
  const mixed = Math.imul(index ^ Math.imul(seed, 0x9e3779b9), 0x85ebca6b)
  return ((mixed ^ (mixed >>> 13)) >>> 0) / 2 ** 32
}

function history({ view: { host }, seed }: SimulatedHost, minutes: number): TelemetryRollup[] {
  const end = Math.floor(Date.now() / minute)
  return Array.from({ length: minutes }, (_, index) => {
    const at = end - minutes + 1 + index
    const hour = ((at + 330 + (seed % 5 - 2) * 45) % 1440) / 60
    const daylight = clamp(Math.sin(Math.PI * (hour - 7) / 17), 0, 1)
    const blockLength = 35 + (seed % 4) * 17
    const block = (at + seed * 13) / blockLength
    const burst = noise(seed, Math.floor(block)) > 0.48
      ? clamp(Math.sin(Math.PI * (block % 1)) * 2, 0, 1)
      : 0
    const workload = 4 + noise(seed + 11, at) * 6 + daylight * (12 + 78 * burst)
    return {
      minute: at * minute,
      cpu_util_avg: Math.round(4 + workload * 0.74 + noise(seed + 23, at) * 6),
      ram_used_max: Math.round(host.spec.ram_bytes * (0.2 + workload * 0.0065)),
      gpus: host.spec.gpus.map((gpu) => {
        const util = clamp(workload * (1 - gpu.index * 0.07) + noise(seed + gpu.index + 37, at) * 6, 0, 100)
        return {
          index: gpu.index,
          util_avg: Math.round(util),
          vram_used_max: Math.round(gpu.vram_bytes * (0.09 + util * 0.0085)),
          temp_max: Math.round(37 + util * 0.48),
          power_avg: gpu.power_limit_w === null ? null : Math.round(gpu.power_limit_w * (0.07 + util * 0.0092)),
        }
      }),
    }
  })
}

function hostsWithRecent(): HostWithRecent[] {
  return Array.from(states.values(), ({ view }) => view)
}

function json(response: ServerResponse, status: number, data: unknown) {
  response.writeHead(status, { "Content-Type": "application/json" })
  response.end(JSON.stringify(data))
}

async function readPaused(request: IncomingMessage): Promise<boolean | undefined> {
  try {
    request.setEncoding("utf8")
    let body = ""
    for await (const chunk of request.iterator({ destroyOnReturn: false })) {
      body += chunk
      if (body.length > 1024) {
        request.resume()
        return undefined
      }
    }
    const payload: unknown = JSON.parse(body)
    if (typeof payload === "object" && payload !== null && "paused" in payload && typeof payload.paused === "boolean") {
      return payload.paused
    }
  } catch {
    return undefined
  }
}

/**
 * Dev-only stall: `kill -USR2 <pid>` toggles it. While stalled, browser sockets stay open but
 * receive nothing, not even a new connection's snapshot, as a hung coordinator or proxy would.
 */
let stalled = false
const awaitingSnapshot = new Set<WebSocket>()

function sendSnapshot(client: WebSocket) {
  const snapshot: BrowserEvent = { type: "snapshot", hosts: hostsWithRecent(), jobs: [] }
  client.send(JSON.stringify(snapshot))
}

process.on("SIGUSR2", () => {
  stalled = !stalled
  console.log(stalled ? "Stalled: browser sockets get no frames (SIGUSR2 resumes)" : "Resumed browser frames")
  if (stalled) return
  for (const client of awaitingSnapshot) {
    if (client.readyState === WebSocket.OPEN) sendSnapshot(client)
  }
  awaitingSnapshot.clear()
})

function broadcast(event: BrowserEvent) {
  if (stalled) return
  const frame = JSON.stringify(event)
  for (const socket of events.clients) {
    if (socket.readyState === WebSocket.OPEN && !awaitingSnapshot.has(socket)) socket.send(frame)
  }
}

function setStatus(host: Host, status: Host["status"]) {
  host.status = status
  host.last_seen = Date.now()
  broadcast({ type: "host_upserted", host })
}

const address = `http://127.0.0.1:${port}`
const server = createServer(async (request, response) => {
  response.on("finish", () => console.log(`${request.method} ${request.url} ${response.statusCode}`))
  const url = URL.parse(request.url ?? "/", address)
  if (url === null) return json(response, 400, { error: "Invalid URL" })

  const { pathname, searchParams } = url
  if (options.anonymous && pathname.startsWith("/api/")) {
    response.writeHead(401, { "Content-Type": "text/plain" }).end("caller is not a known tailnet user")
    return
  }
  if (request.method === "GET" && pathname === "/api/me") return json(response, 200, me)
  if (request.method === "GET" && pathname === "/api/hosts") return json(response, 200, hostsWithRecent())

  const route = /^\/api\/hosts\/([^/]+)\/(history|pause)$/.exec(pathname)
  if (route) {
    const [, id, action] = route
    const state = states.get(id)
    if (request.method === "GET" && action === "history") {
      if (!state) return json(response, 404, { error: "Unknown host" })
      const raw = searchParams.get("minutes")?.trim()
      const minutes = raw ? Number(raw) : 60
      return json(response, 200, history(state, clamp(Number.isNaN(minutes) ? 60 : Math.trunc(minutes), 1, 10_080)))
    }

    if (request.method === "POST" && action === "pause") {
      if (!state) return json(response, 404, { error: "Unknown host" })
      const { host } = state.view
      if (host.owner !== me.login) return json(response, 403, { error: "Host belongs to another user" })
      const paused = await readPaused(request)
      if (paused === undefined) return json(response, 400, { error: "Expected a boolean paused field" })
      if (host.status === "offline") return json(response, 409, { error: "Host is offline" })
      // Like the real coordinator: 202 once the agent is asked, the status change when it confirms.
      setTimeout(() => {
        if (host.status !== "offline") setStatus(host, paused ? "paused" : "idle")
      }, second)
      response.writeHead(202).end()
      return
    }
  }

  if (request.method === "GET" && webDir && !pathname.startsWith("/api/")) return serveStatic(response, pathname)
  json(response, 404, { error: "Unknown route" })
})

const webDir = options["web-dir"] && path.resolve(options["web-dir"])
const contentTypes: Record<string, string> = {
  ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml",
  ".woff2": "font/woff2", ".png": "image/png", ".json": "application/json",
}

/** Serves a built `web/dist` like the real coordinator's `--web-dir`, with index.html for client routes. */
async function serveStatic(response: ServerResponse, pathname: string) {
  if (!webDir) return
  const file = path.join(webDir, path.normalize(decodeURIComponent(pathname)))
  const target = file.startsWith(webDir + path.sep) && path.extname(file) ? file : path.join(webDir, "index.html")
  try {
    const body = await readFile(target)
    response.writeHead(200, { "Content-Type": contentTypes[path.extname(target)] ?? "application/octet-stream" })
    response.end(body)
  } catch {
    json(response, 404, { error: "Not found" })
  }
}

const events = new WebSocketServer({ noServer: true })

server.on("upgrade", (request, socket, head) => {
  if (options.anonymous) {
    console.log(`GET ${request.url} 401`)
    socket.end("HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n")
    return
  }
  if (URL.parse(request.url ?? "/", address)?.pathname !== "/api/events") {
    console.log(`GET ${request.url} 404`)
    socket.end("HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n")
    return
  }

  events.handleUpgrade(request, socket, head, (client) => {
    console.log("WS /api/events connected")
    client.on("close", () => {
      awaitingSnapshot.delete(client)
      console.log("WS /api/events disconnected")
    })
    client.on("error", () => client.terminate())
    if (stalled) awaitingSnapshot.add(client)
    else sendSnapshot(client)
  })
})

setInterval(() => {
  const now = Date.now()
  for (const state of states.values()) {
    const { host, recent } = state.view
    if (host.status === "offline") continue
    const sample = liveSample(state, now)
    recent.push(sample)
    if (recent.length > recentLimit) recent.shift()
    host.last_seen = sample.at
    broadcast({ type: "host_telemetry", host_id: host.id, sample })
  }
}, second)

if (!options.stable) {
  setInterval(() => {
    const candidates = Array.from(states.values(), ({ view }) => view.host)
      .filter((host) => host.status === "idle")
    const host = candidates[Math.floor(Math.random() * candidates.length)]
    if (!host) return
    setStatus(host, "offline")
    setTimeout(() => setStatus(host, "idle"), 20 * second)
  }, 45 * second)
}

server.listen(port, "127.0.0.1", () => {
  console.log(`Fake coordinator listening on ${address} (${states.size} hosts, ${me.login})`)
})
