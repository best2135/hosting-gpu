import { createHash, randomBytes, randomUUID } from "node:crypto"
import { readFile } from "node:fs/promises"
import { createServer } from "node:http"
import type { IncomingMessage, ServerResponse } from "node:http"
import path from "node:path"
import { parseArgs } from "node:util"
import { deflateSync } from "node:zlib"
import { WebSocket, WebSocketServer } from "ws"
import type { AgentBuild } from "../src/gen/AgentBuild.ts"
import type { AndroidBuild } from "../src/gen/AndroidBuild.ts"
import type { Artifact } from "../src/gen/Artifact.ts"
import type { BlobHash } from "../src/gen/BlobHash.ts"
import type { BlobList } from "../src/gen/BlobList.ts"
import type { BrowserEvent } from "../src/gen/BrowserEvent.ts"
import type { CoordinatorInfo } from "../src/gen/CoordinatorInfo.ts"
import type { CreateJob } from "../src/gen/CreateJob.ts"
import type { EngineInstall } from "../src/gen/EngineInstall.ts"
import type { GpuSpec } from "../src/gen/GpuSpec.ts"
import type { Host } from "../src/gen/Host.ts"
import type { HostCapabilities } from "../src/gen/HostCapabilities.ts"
import type { HostId } from "../src/gen/HostId.ts"
import type { HostSpec } from "../src/gen/HostSpec.ts"
import type { HostWithRecent } from "../src/gen/HostWithRecent.ts"
import type { ChatBot } from "../src/gen/ChatBot.ts"
import type { ChatMessage } from "../src/gen/ChatMessage.ts"
import type { ChatReaction } from "../src/gen/ChatReaction.ts"
import type { ChatState } from "../src/gen/ChatState.ts"
import { mentionsBot } from "../src/lib/chat.ts"
import type { Job } from "../src/gen/Job.ts"
import type { JobDetail } from "../src/gen/JobDetail.ts"
import type { JobId } from "../src/gen/JobId.ts"
import type { JobSpec } from "../src/gen/JobSpec.ts"
import type { Me } from "../src/gen/Me.ts"
import type { Member } from "../src/gen/Member.ts"
import type { CreateService } from "../src/gen/CreateService.ts"
import type { Service } from "../src/gen/Service.ts"
import type { Task } from "../src/gen/Task.ts"
import type { TaskId } from "../src/gen/TaskId.ts"
import type { Telemetry } from "../src/gen/Telemetry.ts"
import type { TelemetryRollup } from "../src/gen/TelemetryRollup.ts"
import { chunkFrames, isSafeRelPath, parseFrames } from "../src/lib/frames.ts"
import {
  hostMatchesWorkload,
  sessionRuntimeLabel,
  taskHasFrames,
  taskReservesWholeHost,
  type HostMatchQuery,
} from "../src/lib/workloads.ts"

const second = 1_000
const minute = 60 * second
const GiB = 1024 ** 3
const recentLimit = 120
const MAX_JSON_BYTES = 1024 * 1024
const MAX_BLOB_BYTES = 512 * 1024 * 1024

function clamp(value: number, min: number, max: number) {
  return Math.min(max, Math.max(min, value))
}

const { values: options } = parseArgs({
  options: {
    port: { type: "string", default: "7420" },
    login: { type: "string", default: "dhruv@github" },
    hosts: { type: "string", default: "10" },
    jobs: { type: "string", default: "seed" },
    "upload-delay-ms": { type: "string", default: "0" },
    stable: { type: "boolean" },
    "web-dir": { type: "string" },
    /** Answer every /api route with 401, as the real coordinator does for a caller Tailscale can't name. */
    anonymous: { type: "boolean" },
    /** Which OSes have an agent build, comma-separated, or "none" to show the build-from-source fallback. */
    "agent-builds": { type: "string", default: "linux,macos,windows" },
    /** Omit the Android APK so the Connectors page shows the unpublished fallback. */
    "no-android": { type: "boolean" },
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
const uploadDelayMs = integerFlag("upload-delay-ms", options["upload-delay-ms"], 0, 30_000)
const seedJobs = options.jobs !== "empty" && hostCount > 0
const login = options.login
const loginName = login.split("@")[0] || login
const coordinatorInfo: CoordinatorInfo = { dns_name: "renderbox.tail4f2a9c.ts.net", tailscale_ipv4: "100.101.12.7" }
const agentBuilds: AgentBuild[] = (
  [
    { target: "x86_64-unknown-linux-gnu", os: "linux", arch: "x86_64", size_bytes: 6_810_264 },
    { target: "aarch64-apple-darwin", os: "macos", arch: "aarch64", size_bytes: 7_402_112 },
    { target: "x86_64-pc-windows-msvc", os: "windows", arch: "x86_64", size_bytes: 8_115_200 },
  ] satisfies Omit<AgentBuild, "sha256">[]
)
  .filter((build) => options["agent-builds"].split(",").includes(build.os))
  .map((build) => ({ ...build, sha256: createHash("sha256").update(build.target).digest("hex") }))
const fakeApk = Buffer.from("PK\x03\x04stub-hosting-gpu-apk")
const androidBuild: AndroidBuild | null = options["no-android"]
  ? null
  : { size_bytes: 15_352_885, modified_at: Date.now() - 2 * 60 * minute, version_code: 1 }
const me: Me = { login, display_name: loginName.charAt(0).toUpperCase() + loginName.slice(1), profile_pic_url: null }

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

const blender: EngineInstall = { engine: "blender", version: "4.5.1", path: "/opt/blender-4.5.1/blender", source: "detected" }
const unreal: EngineInstall = { engine: "unreal", version: "5.5.4", path: "/opt/UnrealEngine/Engine/Binaries/Linux/UnrealEditor", source: "detected" }
const unity: EngineInstall = { engine: "unity", version: "6000.0.42f1", path: "/opt/Unity/Hub/Editor/6000.0.42f1/Editor/Unity", source: "detected" }
const windowsBlender: EngineInstall = {
  engine: "blender", version: "4.3.2", path: "C:/Program Files/Blender Foundation/Blender 4.3/blender.exe", source: "detected",
}
const windowsUnreal: EngineInstall = {
  engine: "unreal", version: "5.4.4", path: "C:/Program Files/Epic Games/UE_5.4/Engine/Binaries/Win64/UnrealEditor.exe", source: "detected",
}
const macBlender: EngineInstall = {
  engine: "blender", version: "4.4.3", path: "/Applications/Blender.app/Contents/MacOS/Blender", source: "detected",
}
const windowsCustomBlender: EngineInstall = {
  engine: "blender", version: "4.5.3", path: "D:/Tools/Blender 4.5/blender.exe", source: "custom",
}
const flagUnreal: EngineInstall = {
  engine: "unreal", version: "5.6", path: "/srv/UnrealEngine-5.6/Engine/Binaries/Linux/UnrealEditor-Cmd", source: "flag",
}
const macUnity: EngineInstall = {
  engine: "unity", version: "6000.0.40f1", path: "/Applications/Unity/Hub/Editor/6000.0.40f1/Unity.app/Contents/MacOS/Unity", source: "detected",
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
  spec: Omit<HostSpec, "agent_version" | "ram_bytes" | "gpus" | "build">
  ramGiB: number
  gpus: GpuModel[]
  status?: Host["status"]
}

const otherOwners = ["maya@github", "alex@github", "nina@github", "sam@github"]
  .filter((owner) => owner !== me.login)
const [ownerA, ownerB, ownerC] = otherOwners

function caps(overrides: Partial<HostCapabilities> = {}): HostCapabilities {
  return {
    docker: false,
    docker_gpu: false,
    ffmpeg: false,
    python: null,
    tailscale_ip: null,
    shell: true,
    powershell: false,
    ...overrides,
  }
}

const fleet: FleetEntry[] = [
  {
    id: "d711a2df-de8c-4eef-9c56-5e267ca32e11", owner: me.login, ramGiB: 128, gpus: [rtx4090],
    spec: {
      ...ubuntu, hostname: "atlas", cpu: cpu("AMD Ryzen 9 7950X", 16, 32, 5700),
      disks: [disk("/", 1024), disk("/renders", 4096)], engines: [blender, unreal],
      capabilities: caps({ docker: true, docker_gpu: true, ffmpeg: true, python: "3.12.3", tailscale_ip: "100.64.0.11" }),
    },
  },
  {
    id: "82c6023f-61e5-4a87-a8bc-65e426c74922", owner: ownerA, ramGiB: 64, gpus: [rtx4080],
    spec: {
      ...windows, hostname: "ember", cpu: cpu("Intel Core i7-14700K", 20, 28, 5600),
      disks: [disk("C:/", 1024), disk("D:/", 2048)], engines: [windowsBlender, windowsUnreal],
      capabilities: caps({ docker: false, docker_gpu: false, ffmpeg: true, python: "3.11.9", tailscale_ip: "100.64.0.12" }),
    },
  },
  {
    id: "18f745c8-9901-44c0-bae0-476103a86933", owner: me.login, ramGiB: 256, gpus: [rtx3090, rtx3090],
    spec: {
      ...ubuntu, hostname: "twin-peaks", cpu: cpu("AMD Threadripper PRO 5975WX", 32, 64, 4500),
      disks: [disk("/", 512), disk("/renders", 8192)], engines: [flagUnreal, blender, unreal, unity],
      capabilities: caps({ docker: true, docker_gpu: true, ffmpeg: true, python: "3.12.3", tailscale_ip: "100.64.0.13" }),
    },
  },
  {
    id: "981cd889-1a10-4e99-9424-b99eb151d244", owner: ownerB, ramGiB: 64, gpus: [m3Max],
    spec: {
      ...macOS, hostname: "juniper", cpu: cpu("Apple M3 Max", 16, 16, 4050),
      disks: [disk("/", 2048)], engines: [macBlender, macUnity],
      capabilities: caps({ docker: true, docker_gpu: false, ffmpeg: true, python: "3.12.4", tailscale_ip: "100.64.0.14" }),
    },
  },
  {
    id: "e35ee021-3674-4d23-9fb4-da7c46742a55", owner: ownerC, ramGiB: 64, gpus: [rx7900],
    spec: {
      ...fedora, hostname: "redwood", cpu: cpu("AMD Ryzen 9 7900X", 12, 24, 5600),
      disks: [disk("/", 2048), disk("/scratch", 2048)], engines: [blender, unity],
      capabilities: caps({ docker: true, docker_gpu: false, ffmpeg: true, python: "3.13.1", tailscale_ip: "100.64.0.15" }),
    },
  },
  {
    id: "3dab9184-ac6e-4644-8fb4-20c14545c566", owner: me.login, ramGiB: 32, gpus: [rtx3060], status: "paused",
    spec: {
      ...ubuntu, hostname: "sparrow", cpu: cpu("AMD Ryzen 5 5600X", 6, 12, 4600),
      disks: [disk("/", 512), disk("/renders", 1024)], engines: [blender],
      capabilities: caps({ docker: true, docker_gpu: true, ffmpeg: false, python: "3.12.3", tailscale_ip: "100.64.0.16" }),
    },
  },
  {
    id: "c22c3fd5-ccf2-4ab3-9efc-fbeda44ae777", owner: me.login, ramGiB: 32, gpus: [rtx3080],
    spec: {
      ...windows, hostname: "kestrel", cpu: cpu("Intel Core i9-10900K", 10, 20, 5300),
      disks: [disk("C:/", 1024)], engines: [windowsCustomBlender, windowsBlender, windowsUnreal],
      capabilities: caps({ docker: false, docker_gpu: false, ffmpeg: true, python: null, tailscale_ip: "100.64.0.17" }),
    },
  },
  {
    id: "73f4b944-d156-43ed-a9f1-689b06cb4888", owner: ownerB, ramGiB: 96, gpus: [a4000],
    spec: {
      ...ubuntu, hostname: "forge", cpu: cpu("Intel Xeon W-2245", 8, 16, 4700),
      disks: [disk("/", 1024), disk("/projects", 4096)], engines: [blender, unreal],
      capabilities: caps({ docker: true, docker_gpu: true, ffmpeg: true, python: "3.11.8", tailscale_ip: "100.64.0.18" }),
    },
  },
  {
    id: "b7163bd5-141b-438e-b850-f9323c154499", owner: ownerC, ramGiB: 48, gpus: [rtx4080],
    spec: {
      ...fedora, hostname: "mistral", cpu: cpu("AMD Ryzen 7 7700X", 8, 16, 5400),
      disks: [disk("/", 2048)], engines: [blender, unity],
      capabilities: caps({ docker: true, docker_gpu: true, ffmpeg: true, python: "3.13.1", tailscale_ip: "100.64.0.19" }),
    },
  },
  {
    id: "508ed26a-fa39-4002-a551-4714addd3baa", owner: ownerC, ramGiB: 32, gpus: [rtx3060], status: "offline",
    spec: {
      ...windows, hostname: "waypoint", cpu: cpu("Intel Core i5-12600K", 10, 16, 4900),
      disks: [disk("C:/", 512), disk("D:/", 2048)], engines: [windowsBlender],
      capabilities: caps({ docker: false, docker_gpu: false, ffmpeg: false, python: null, tailscale_ip: null }),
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
    id: entry.id, owner: entry.owner, status, update: "unknown",
    last_seen: status === "offline" ? boot - 180 * minute : boot,
    spec: {
      ...entry.spec, build: null, agent_version: "0.1.0", ram_bytes: entry.ramGiB * GiB,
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

// ---------------------------------------------------------------------------
// PNG + ZIP generators and content-addressed blob store
// ---------------------------------------------------------------------------

const CRC_TABLE = new Uint32Array(256)
for (let i = 0; i < 256; i++) {
  let c = i
  for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1)
  CRC_TABLE[i] = c >>> 0
}

function crc32(buf: Uint8Array): number {
  let c = 0xffffffff
  for (let i = 0; i < buf.length; i++) {
    c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8)
  }
  return (c ^ 0xffffffff) >>> 0
}

function pngChunk(type: string, data: Uint8Array): Buffer {
  const out = Buffer.alloc(12 + data.length)
  out.writeUInt32BE(data.length, 0)
  out.write(type, 4, 4, "ascii")
  Buffer.from(data).copy(out, 8)
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length)
  return out
}

function hslToRgb(h: number, s: number, l: number): [number, number, number] {
  const c = (1 - Math.abs(2 * l - 1)) * s
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1))
  const m = l - c / 2
  let r = 0, g = 0, b = 0
  if (h < 60) [r, g, b] = [c, x, 0]
  else if (h < 120) [r, g, b] = [x, c, 0]
  else if (h < 180) [r, g, b] = [0, c, x]
  else if (h < 240) [r, g, b] = [0, x, c]
  else if (h < 300) [r, g, b] = [x, 0, c]
  else [r, g, b] = [c, 0, x]
  return [Math.round((r + m) * 255), Math.round((g + m) * 255), Math.round((b + m) * 255)]
}

/** Generates a valid 160x90 RGB PNG with a smooth gradient colored by seed and frame number. */
function makeFramePng(seed: number, frame: number): Buffer {
  const width = 160
  const height = 90
  const hue = (seed * 67 + frame * 19) % 360
  const [r1, g1, b1] = hslToRgb(hue, 0.52, 0.24)
  const [r2, g2, b2] = hslToRgb((hue + 38) % 360, 0.65, 0.56)

  const stride = 1 + width * 3
  const raw = Buffer.alloc(stride * height)
  for (let y = 0; y < height; y++) {
    const t = y / (height - 1)
    const r = Math.round(r1 + (r2 - r1) * t)
    const g = Math.round(g1 + (g2 - g1) * t)
    const b = Math.round(b1 + (b2 - b1) * t)
    const row = y * stride
    raw[row] = 0 // filter None
    for (let x = 0; x < width; x++) {
      const px = row + 1 + x * 3
      raw[px] = r
      raw[px + 1] = g
      raw[px + 2] = b
    }
  }

  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(width, 0)
  ihdr.writeUInt32BE(height, 4)
  ihdr[8] = 8 // bit depth
  ihdr[9] = 2 // RGB
  const idat = deflateSync(raw)
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])
  return Buffer.concat([signature, pngChunk("IHDR", ihdr), pngChunk("IDAT", idat), pngChunk("IEND", Buffer.alloc(0))])
}

/** Builds a valid uncompressed (Store) ZIP archive in memory. */
function makeZip(entries: Array<{ name: string; data: Uint8Array }>): Buffer {
  const localParts: Buffer[] = []
  const centralParts: Buffer[] = []
  let offset = 0

  for (const entry of entries) {
    const nameBytes = Buffer.from(entry.name, "utf8")
    const data = Buffer.from(entry.data)
    const crc = crc32(data)

    const local = Buffer.alloc(30 + nameBytes.length)
    local.writeUInt32LE(0x04034b50, 0)
    local.writeUInt16LE(20, 4)
    local.writeUInt32LE(crc, 14)
    local.writeUInt32LE(data.length, 18)
    local.writeUInt32LE(data.length, 22)
    local.writeUInt16LE(nameBytes.length, 26)
    nameBytes.copy(local, 30)
    localParts.push(local, data)

    const central = Buffer.alloc(46 + nameBytes.length)
    central.writeUInt32LE(0x02014b50, 0)
    central.writeUInt16LE(20, 4)
    central.writeUInt16LE(20, 6)
    central.writeUInt32LE(crc, 16)
    central.writeUInt32LE(data.length, 20)
    central.writeUInt32LE(data.length, 24)
    central.writeUInt16LE(nameBytes.length, 28)
    central.writeUInt32LE(offset, 42)
    nameBytes.copy(central, 46)
    centralParts.push(central)

    offset += local.length + data.length
  }

  const centralDir = Buffer.concat(centralParts)
  const eocd = Buffer.alloc(22)
  eocd.writeUInt32LE(0x06054b50, 0)
  eocd.writeUInt16LE(entries.length, 8)
  eocd.writeUInt16LE(entries.length, 10)
  eocd.writeUInt32LE(centralDir.length, 12)
  eocd.writeUInt32LE(offset, 16)

  return Buffer.concat([...localParts, centralDir, eocd])
}

type StoredBlob = { bytes: Buffer; contentType: string }
const blobs = new Map<BlobHash, StoredBlob>()

function sha256Hex(bytes: Uint8Array): BlobHash {
  return createHash("sha256").update(bytes).digest("hex")
}

function storeBlob(bytes: Buffer, contentType = "application/octet-stream"): { hash: BlobHash; created: boolean } {
  const hash = sha256Hex(bytes)
  const existed = blobs.has(hash)
  if (!existed) blobs.set(hash, { bytes, contentType })
  return { hash, created: !existed }
}

function contentTypeForExtension(name: string): string {
  switch (path.extname(name).toLowerCase()) {
    case ".png": return "image/png"
    case ".jpg":
    case ".jpeg": return "image/jpeg"
    case ".exr": return "image/x-exr"
    case ".webp": return "image/webp"
    case ".mp4": return "video/mp4"
    case ".webm": return "video/webm"
    case ".json": return "application/json; charset=utf-8"
    case ".csv": return "text/csv; charset=utf-8"
    case ".txt":
    case ".log": return "text/plain; charset=utf-8"
    case ".blend": return "application/octet-stream"
    default: return "application/octet-stream"
  }
}

function makeTextArtifact(taskId: TaskId, relPath: string, content: string): Artifact {
  const bytes = Buffer.from(content, "utf8")
  const { hash } = storeBlob(bytes, contentTypeForExtension(relPath))
  return { task_id: taskId, rel_path: relPath, frame: null, hash, size_bytes: bytes.length }
}

function formatExtension(format: string): string {
  switch (format.toUpperCase()) {
    case "JPEG": return "jpg"
    case "OPEN_EXR": return "exr"
    default: return "png"
  }
}

function makeArtifactForFrame(taskId: TaskId, jobSeed: number, frame: number, format: string): Artifact {
  const ext = formatExtension(format)
  const relPath = `out/frame_${String(frame).padStart(5, "0")}.${ext}`
  let bytes: Buffer
  if (ext === "exr") {
    // OpenEXR magic header + deterministic bytes (browsers cannot render EXR natively).
    bytes = Buffer.concat([Buffer.from([0x76, 0x2f, 0x31, 0x01, 0x02, 0x00, 0x00, 0x00]), Buffer.from(`fake-exr-${jobSeed}-${frame}`)])
  } else {
    bytes = makeFramePng(jobSeed, frame)
  }
  const { hash } = storeBlob(bytes, contentTypeForExtension(relPath))
  return { task_id: taskId, rel_path: relPath, frame, hash, size_bytes: bytes.length }
}

// ---------------------------------------------------------------------------
// Simulated Jobs, Tasks, Logs & Scheduler
// ---------------------------------------------------------------------------

type SimulatedTask = {
  task: Task
  logs: string[]
  /** When true, attempt 1 fails partway through so the UI demonstrates retry on another host. */
  failOnce: boolean
  pendingArtifacts: Artifact[]
  jobSeed: number
}

type SimulatedJob = {
  job: Job
  taskIds: TaskId[]
  artifacts: Artifact[]
  seed: number
}

const jobs = new Map<JobId, SimulatedJob>()
const tasks = new Map<TaskId, SimulatedTask>()
let jobSeedCounter = 1

function isTerminalTask(status: Task["status"]): boolean {
  return status === "succeeded" || status === "failed" || status === "cancelled"
}

function sortedArtifacts(list: Artifact[]): Artifact[] {
  return [...list].sort((a, b) => {
    const af = a.frame ?? Number.MAX_SAFE_INTEGER
    const bf = b.frame ?? Number.MAX_SAFE_INTEGER
    return af - bf || a.rel_path.localeCompare(b.rel_path)
  })
}

function activeTasksOnHost(hostId: HostId): SimulatedTask[] {
  const list: SimulatedTask[] = []
  for (const sim of tasks.values()) {
    if (sim.task.host === hostId && (sim.task.status === "assigned" || sim.task.status === "running")) {
      list.push(sim)
    }
  }
  return list
}

function refreshHostBusyStatus(hostId: HostId, shouldBroadcast = true) {
  const hostState = states.get(hostId)
  if (!hostState) return
  const { host } = hostState.view
  if (host.status === "offline" || host.status === "paused") return
  const busy = activeTasksOnHost(hostId).length > 0
  const nextStatus: Host["status"] = busy ? "busy" : "idle"
  if (host.status !== nextStatus) {
    host.status = nextStatus
    host.last_seen = Date.now()
    if (shouldBroadcast) broadcast({ type: "host_upserted", host })
  }
}

function recomputeJob(simJob: SimulatedJob, shouldBroadcast = true) {
  const jobTasks = simJob.taskIds.map((id) => tasks.get(id)!.task)
  let framesDone = 0
  let succeeded = 0
  let failed = 0
  let cancelled = 0
  let running = 0

  for (const t of jobTasks) {
    framesDone += t.frames_done
    if (t.status === "succeeded") succeeded += 1
    else if (t.status === "failed") failed += 1
    else if (t.status === "cancelled") cancelled += 1
    else if (t.status === "running" || t.status === "assigned") running += 1
  }

  simJob.job.frames_done = framesDone
  simJob.job.tasks_succeeded = succeeded

  if (simJob.job.status !== "cancelled") {
    if (succeeded === jobTasks.length && jobTasks.length > 0) {
      simJob.job.status = "succeeded"
      simJob.job.finished_at ??= Date.now()
    } else if (succeeded + failed + cancelled === jobTasks.length && failed > 0) {
      simJob.job.status = "failed"
      simJob.job.error = jobTasks.find((t) => t.status === "failed")?.error ?? "One or more tasks failed"
      simJob.job.finished_at ??= Date.now()
    } else if (running > 0 || succeeded > 0) {
      simJob.job.status = "running"
    } else {
      simJob.job.status = "queued"
    }
  }

  if (shouldBroadcast) broadcast({ type: "job_upserted", job: simJob.job })
}

function appendTaskLog(simTask: SimulatedTask, lines: string[], shouldBroadcast = true) {
  if (lines.length === 0) return
  simTask.logs.push(...lines)
  if (shouldBroadcast) broadcast({ type: "task_log", task_id: simTask.task.id, lines })
}

function specToMatchQuery(spec: JobSpec): HostMatchQuery {
  switch (spec.engine) {
    case "blender":
      return { engine: "blender" }
    case "command":
    case "powershell":
      return {
        engine: spec.engine,
        minVramBytes: spec.min_vram_bytes,
        minCuda: spec.min_cuda,
        wholeHost: spec.whole_host,
      }
    case "container":
      return {
        engine: "container",
        useGpu: spec.use_gpu,
        minVramBytes: spec.min_vram_bytes,
        minCuda: spec.min_cuda,
        wholeHost: spec.whole_host,
      }
    case "unreal":
      return { engine: "unreal", engineVersion: spec.engine_version }
    case "unity":
      return { engine: "unity", engineVersion: spec.engine_version, noGraphics: spec.no_graphics }
    case "session":
      return {
        engine: "session",
        useGpu: spec.use_gpu,
        minVramBytes: spec.min_vram_bytes,
        minCuda: spec.min_cuda,
        wholeHost: spec.whole_host,
      }
    case "distributed":
      return {
        engine: "distributed",
        useGpu: spec.use_gpu,
        minVramBytes: spec.min_vram_bytes,
        minCuda: spec.min_cuda,
        wholeHost: spec.whole_host,
      }
  }
}

function isWholeHostSpec(spec: JobSpec): boolean {
  return (
    (spec.engine === "command" ||
      spec.engine === "powershell" ||
      spec.engine === "container" ||
      spec.engine === "session" ||
      spec.engine === "distributed") &&
    spec.whole_host
  )
}

function findFreeSlot(
  simJob: SimulatedJob,
  simTask: SimulatedTask,
  excludedHosts?: ReadonlySet<HostId>,
): { host: Host; gpuIndex: number } | null {
  const allowed = simJob.job.target_hosts.length > 0 ? new Set(simJob.job.target_hosts) : null
  const query = specToMatchQuery(simJob.job.spec)
  const wholeHost = isWholeHostSpec(simJob.job.spec)

  for (const { view: { host } } of states.values()) {
    if (host.status === "offline" || host.status === "paused") continue
    if (excludedHosts?.has(host.id)) continue
    if (!hostMatchesWorkload(host, query)) continue
    if (allowed && !allowed.has(host.id)) continue
    if (simTask.task.failed_on.includes(host.id)) continue

    const activeOnHost = activeTasksOnHost(host.id)
    if (activeOnHost.some((t) => taskReservesWholeHost(t.task.payload))) {
      continue
    }

    if (wholeHost) {
      if (activeOnHost.length === 0 && host.spec.gpus.length > 0) {
        return { host, gpuIndex: host.spec.gpus[0].index }
      }
      continue
    }

    const usedGpus = new Set(activeOnHost.map((t) => t.task.gpu_index))
    if (host.spec.gpus.length === 0) {
      if (!usedGpus.has(0)) return { host, gpuIndex: 0 }
      continue
    }
    for (const gpu of host.spec.gpus) {
      if (!usedGpus.has(gpu.index)) return { host, gpuIndex: gpu.index }
    }
  }
  return null
}

function findGangSlots(
  simJob: SimulatedJob,
  simTasks: readonly SimulatedTask[],
): Array<{ host: Host; gpuIndex: number }> | null {
  const chosen = new Set<HostId>()
  const slots: Array<{ host: Host; gpuIndex: number }> = []
  for (const simTask of simTasks) {
    const slot = findFreeSlot(simJob, simTask, chosen)
    if (!slot) return null
    chosen.add(slot.host.id)
    slots.push(slot)
  }
  return slots
}

function startupLogsForTask(task: Task, host: Host, gpuIndex: number): string[] {
  const gpuName = host.spec.gpus[gpuIndex]?.name ?? "CPU"
  const { payload } = task
  switch (payload.engine) {
    case "blender":
      return [
        `render | Starting Blender ${host.spec.engines.find((e) => e.engine === "blender")?.version ?? "4.5"} on ${host.spec.hostname} (GPU ${gpuIndex}: ${gpuName})`,
        `render | Scene: ${payload.blend_file} | Device: ${payload.device.toUpperCase()} | Frames: ${payload.frames.join(",")}`,
      ]
    case "command":
    case "powershell":
      return [
        `script | Running task ${payload.task_index + 1}/${payload.task_count} on ${host.spec.hostname} (${payload.whole_host ? "all GPUs" : `GPU ${gpuIndex}: ${gpuName}`})`,
        `script | ${payload.engine === "powershell" ? "PowerShell" : "sh -c"} "${payload.script.split("\n")[0]?.slice(0, 80) ?? ""}"`,
      ]
    case "container":
      return [
        `docker | Starting ${payload.image} (task ${payload.task_index + 1}/${payload.task_count}) on ${host.spec.hostname}`,
        `docker | ${payload.use_gpu ? (payload.whole_host ? "--gpus all" : `--gpus device=${gpuIndex}`) : "CPU mode"} ${payload.command.join(" ")}`,
      ]
    case "unreal":
      return [
        `unreal | Starting UnrealEditor-Cmd ${payload.engine_version ?? ""} on ${host.spec.hostname} (GPU ${gpuIndex}: ${gpuName})`,
        `unreal | Project: ${payload.project_file} | Map: ${payload.map} | Seq: ${payload.sequence}`,
      ]
    case "unity":
      return [
        `unity | Starting Unity -batchmode on ${host.spec.hostname} (${payload.execute_method})`,
        `unity | Project: ${payload.project_dir}${payload.build_target ? ` | Target: ${payload.build_target}` : ""}`,
      ]
    case "session":
      return [
        `session | Starting ${sessionRuntimeLabel(payload.runtime)} (${payload.image}) on ${host.spec.hostname} (${payload.use_gpu ? (payload.whole_host ? "all GPUs" : `GPU ${gpuIndex}: ${gpuName}`) : "CPU only"})`,
        `session | Exposing port ${payload.port} via ${payload.base_path}/${payload.persist_workspace ? " (persistent /workspace)" : ""}`,
      ]
    case "distributed":
      return [
        `distributed | Starting Rank ${payload.node_rank}/${payload.world_size}${payload.node_rank === 0 ? " (Master)" : ""} (${payload.image}) on ${host.spec.hostname}`,
        `distributed | MASTER_ADDR=${payload.master_addr} MASTER_PORT=${payload.master_port} WORLD_SIZE=${payload.world_size} NODE_RANK=${payload.node_rank}`,
      ]
  }
}

function sessionEndpointUrl(task: Task): string | null {
  if (task.payload.engine !== "session") return null
  if (task.payload.runtime === "jupyter") {
    return `/sessions/${task.id}/?token=${task.payload.auth_token}`
  }
  return `/sessions/${task.id}/`
}

function assignTaskToSlot(
  simJob: SimulatedJob,
  simTask: SimulatedTask,
  slot: { host: Host; gpuIndex: number },
  shouldBroadcast: boolean,
) {
  const { task } = simTask
  task.attempt += 1
  task.host = slot.host.id
  task.gpu_index = slot.gpuIndex
  task.status = "assigned"
  task.frames_done = 0
  task.frame_progress = 0
  task.error = null
  task.started_at = Date.now()
  task.finished_at = null
  task.endpoint_url = null
  task.reclaim_deadline_at = null
  simTask.logs = startupLogsForTask(task, slot.host, slot.gpuIndex)
  simTask.pendingArtifacts = []

  refreshHostBusyStatus(slot.host.id, shouldBroadcast)
  if (shouldBroadcast) {
    broadcast({ type: "task_upserted", task })
    broadcast({ type: "task_log", task_id: task.id, lines: simTask.logs })
  }
  recomputeJob(simJob, shouldBroadcast)

  const assignedAttempt = task.attempt
  setTimeout(() => {
    if (task.status !== "assigned" || task.attempt !== assignedAttempt) return
    task.status = "running"
    broadcast({ type: "task_upserted", task })
    appendTaskLog(simTask, [`worker | Attempt ${task.attempt}/${task.max_attempts} started`])

    if (task.payload.engine === "session") {
      setTimeout(() => {
        if (task.status !== "running" || task.attempt !== assignedAttempt) return
        const url = sessionEndpointUrl(task)
        if (!url) return
        task.endpoint_url = url
        broadcast({ type: "task_upserted", task })
        appendTaskLog(simTask, [`session | Readiness probe succeeded — proxy available at ${url}`])
      }, 1_200)
    }
  }, 350)
}

function scheduleTasks(shouldBroadcast = true) {
  for (const simJob of jobs.values()) {
    if (simJob.job.status !== "queued" && simJob.job.status !== "running") continue

    // All-or-nothing gang scheduling for Multi-Node Distributed clusters
    if (simJob.job.spec.engine === "distributed") {
      const gangTasks = simJob.taskIds.map((id) => tasks.get(id)).filter((t): t is SimulatedTask => t !== undefined)
      if (gangTasks.length === 0 || gangTasks.some((t) => t.task.status !== "queued")) continue
      const slots = findGangSlots(simJob, gangTasks)
      if (!slots) continue

      const masterAddr = slots[0].host.spec.capabilities?.tailscale_ip ?? "127.0.0.1"
      for (let i = 0; i < gangTasks.length; i += 1) {
        const simTask = gangTasks[i]
        if (simTask.task.payload.engine === "distributed") {
          simTask.task.payload.master_addr = masterAddr
        }
        assignTaskToSlot(simJob, simTask, slots[i], shouldBroadcast)
      }
      continue
    }

    for (const taskId of simJob.taskIds) {
      const simTask = tasks.get(taskId)
      if (!simTask || simTask.task.status !== "queued") continue
      const slot = findFreeSlot(simJob, simTask)
      if (!slot) continue
      assignTaskToSlot(simJob, simTask, slot, shouldBroadcast)
    }
  }
}

function cancelDistributedSiblings(simJob: SimulatedJob, excludeTaskId: TaskId, reason: string) {
  if (simJob.job.spec.engine !== "distributed") return
  const touchedHosts = new Set<HostId>()
  for (const tid of simJob.taskIds) {
    if (tid === excludeTaskId) continue
    const sibling = tasks.get(tid)
    if (!sibling || isTerminalTask(sibling.task.status)) continue
    if (sibling.task.host) touchedHosts.add(sibling.task.host)
    sibling.task.status = "cancelled"
    sibling.task.frame_progress = null
    sibling.task.endpoint_url = null
    sibling.task.reclaim_deadline_at = null
    sibling.task.finished_at = Date.now()
    appendTaskLog(sibling, [`distributed | Sibling rank terminated: ${reason}`])
    broadcast({ type: "task_upserted", task: sibling.task })
  }
  for (const hid of touchedHosts) refreshHostBusyStatus(hid)
}

function isAiSoftReclaimWorkload(engine: Task["payload"]["engine"]): boolean {
  return engine === "session" || engine === "container" || engine === "distributed"
}

function handleHostPaused(hostId: HostId) {
  const affectedJobs = new Set<SimulatedJob>()
  const now = Date.now()
  for (const simTask of activeTasksOnHost(hostId)) {
    const { task } = simTask
    if (isAiSoftReclaimWorkload(task.payload.engine)) {
      if (task.reclaim_deadline_at == null) {
        task.reclaim_deadline_at = now + 60 * second
        appendTaskLog(simTask, [
          "agent | Host owner paused machine — 60s soft-reclaim grace period started (save work to /workspace)",
        ])
        broadcast({ type: "task_upserted", task })
      }
      continue
    }
    task.status = "queued"
    task.host = null
    task.gpu_index = null
    task.frames_done = 0
    task.frame_progress = null
    task.reclaim_deadline_at = null
    simTask.pendingArtifacts = []
    appendTaskLog(simTask, ["render | Host paused; task requeued with no retry penalty"])
    broadcast({ type: "task_upserted", task })
    const simJob = jobs.get(task.job_id)
    if (simJob) affectedJobs.add(simJob)
  }
  for (const simJob of affectedJobs) recomputeJob(simJob)
  scheduleTasks()
}

function handleHostOffline(hostId: HostId) {
  const affectedJobs = new Set<SimulatedJob>()
  for (const simTask of activeTasksOnHost(hostId)) {
    const { task } = simTask
    const simJob = jobs.get(task.job_id)
    if (task.payload.engine === "session" || task.payload.engine === "distributed") {
      task.status = "cancelled"
      task.frame_progress = null
      task.endpoint_url = null
      task.reclaim_deadline_at = null
      task.finished_at = Date.now()
      appendTaskLog(simTask, [`${task.payload.engine} | Host went offline; task terminated without requeue`])
      broadcast({ type: "task_upserted", task })
      if (simJob) {
        if (task.payload.engine === "distributed") {
          cancelDistributedSiblings(simJob, task.id, "peer host disconnected")
        }
        affectedJobs.add(simJob)
      }
      continue
    }
    task.status = "queued"
    task.host = null
    task.gpu_index = null
    task.frames_done = 0
    task.frame_progress = null
    task.reclaim_deadline_at = null
    simTask.pendingArtifacts = []
    appendTaskLog(simTask, ["render | Host went offline; task requeued with no retry penalty"])
    broadcast({ type: "task_upserted", task })
    if (simJob) affectedJobs.add(simJob)
  }
  for (const simJob of affectedJobs) recomputeJob(simJob)
  scheduleTasks()
}

function handleHostUnpaused(hostId: HostId) {
  let stillBusy = false
  for (const simTask of activeTasksOnHost(hostId)) {
    stillBusy = true
    if (simTask.task.reclaim_deadline_at != null) {
      simTask.task.reclaim_deadline_at = null
      appendTaskLog(simTask, ["agent | Host unpaused before deadline — soft reclaim cancelled"])
      broadcast({ type: "task_upserted", task: simTask.task })
    }
  }
  if (stillBusy) refreshHostBusyStatus(hostId)
  scheduleTasks()
}

function tickJobs() {
  const now = Date.now()
  for (const simJob of jobs.values()) {
    if (simJob.job.status !== "queued" && simJob.job.status !== "running") continue
    let changed = false

    for (const taskId of simJob.taskIds) {
      const simTask = tasks.get(taskId)
      if (!simTask || (simTask.task.status !== "running" && simTask.task.status !== "assigned")) continue
      const { task } = simTask

      // Complete expired 60s soft-reclaim grace periods
      if (task.reclaim_deadline_at != null && now >= task.reclaim_deadline_at) {
        const reclaimedHost = task.host
        task.reclaim_deadline_at = null
        task.endpoint_url = null
        task.frame_progress = null
        if (task.payload.engine === "session" || task.payload.engine === "distributed") {
          task.status = "cancelled"
          task.finished_at = now
          appendTaskLog(simTask, ["agent | Soft-reclaim deadline reached — container terminated"])
          broadcast({ type: "task_upserted", task })
          if (task.payload.engine === "distributed") {
            cancelDistributedSiblings(simJob, task.id, "rank reclaimed by host owner")
          }
          if (simJob.job.spec.engine === "session" || simJob.job.spec.engine === "distributed") {
            simJob.job.status = "cancelled"
            simJob.job.finished_at = now
          }
        } else {
          task.status = "queued"
          task.host = null
          task.gpu_index = null
          appendTaskLog(simTask, ["agent | Soft-reclaim deadline reached — container task requeued"])
          broadcast({ type: "task_upserted", task })
        }
        if (reclaimedHost) refreshHostBusyStatus(reclaimedHost)
        changed = true
        continue
      }

      if (task.status !== "running") continue

      // Interactive sessions stay alive until stopped or reclaimed
      if (task.payload.engine === "session") continue

      if (!taskHasFrames(task.payload)) {
        const nextProgress = (task.frame_progress ?? 0) + 0.22
        if (nextProgress >= 1) {
          const finishedHost = task.host
          task.status = "succeeded"
          task.frame_progress = 1
          task.reclaim_deadline_at = null
          task.finished_at = Date.now()
          const outArtifact =
            task.payload.engine === "unity"
              ? makeTextArtifact(
                  task.id,
                  "out/build_report.json",
                  JSON.stringify({ method: task.payload.execute_method, target: task.payload.build_target, status: "ok", duration_s: 4.8 }, null, 2),
                )
              : task.payload.engine === "distributed"
                ? makeTextArtifact(
                    task.id,
                    `out/rank_${task.payload.node_rank}_summary.json`,
                    JSON.stringify(
                      {
                        node_rank: task.payload.node_rank,
                        world_size: task.payload.world_size,
                        master_addr: task.payload.master_addr,
                        master_port: task.payload.master_port,
                        host: finishedHost,
                        status: "ok",
                      },
                      null,
                      2,
                    ),
                  )
                : makeTextArtifact(
                    task.id,
                    `out/task_${task.index}_result.json`,
                    JSON.stringify({ engine: task.payload.engine, task_index: task.index, host: finishedHost, status: "ok" }, null, 2),
                  )
          simJob.artifacts = sortedArtifacts([...simJob.artifacts, outArtifact])
          appendTaskLog(simTask, [
            `PROGRESS: 100`,
            `worker | Uploaded ${outArtifact.rel_path}. Task succeeded.`,
          ])
          broadcast({ type: "task_upserted", task })
          if (finishedHost) refreshHostBusyStatus(finishedHost)
          changed = true
        } else {
          task.frame_progress = Math.round(nextProgress * 100) / 100
          const pct = Math.round(task.frame_progress * 100)
          appendTaskLog(simTask, [`PROGRESS: ${pct}`])
          broadcast({ type: "task_upserted", task })
        }
        continue
      }

      const totalFrames = task.payload.frames.length
      if (totalFrames === 0) continue

      const currentFrame = task.payload.frames[Math.min(task.frames_done, totalFrames - 1)]
      const nextProgress = (task.frame_progress ?? 0) + 0.16

      // Demonstrate an engine failure once on attempt 1, then retry on another host.
      if (simTask.failOnce && task.attempt === 1 && nextProgress >= 0.4) {
        const failedHost = task.host
        const errorText = "CUDA error: Out of memory in cuMemAlloc (retrying on another host)"
        appendTaskLog(simTask, [
          `render | Fra:${currentFrame} Mem:22940.12M | Sample 18/64`,
          `render | Error: ${errorText}`,
        ])
        if (failedHost && !task.failed_on.includes(failedHost)) task.failed_on.push(failedHost)
        task.error = errorText
        task.host = null
        task.gpu_index = null
        task.frames_done = 0
        task.frame_progress = null
        simTask.pendingArtifacts = []
        task.status = task.attempt >= task.max_attempts ? "failed" : "queued"
        if (task.status === "failed") task.finished_at = Date.now()
        broadcast({ type: "task_upserted", task })
        if (failedHost) refreshHostBusyStatus(failedHost)
        changed = true
        continue
      }

      if (nextProgress >= 1) {
        const fmt = task.payload.engine === "blender" ? task.payload.format : "PNG"
        const artifact = makeArtifactForFrame(task.id, simTask.jobSeed, currentFrame, fmt)
        simTask.pendingArtifacts.push(artifact)
        task.frames_done += 1
        task.frame_progress = task.frames_done >= totalFrames ? null : 0

        appendTaskLog(simTask, [
          `render | Fra:${currentFrame} Mem:1482.40M | Sample 64/64`,
          `render | Saved: '${artifact.rel_path}'`,
          `render | Time: 00:02.${String(10 + ((currentFrame * 17) % 85)).padStart(2, "0")} (Saving: 00:00.06)`,
        ])

        if (task.frames_done >= totalFrames) {
          const finishedHost = task.host
          task.status = "succeeded"
          task.finished_at = Date.now()
          simJob.artifacts = sortedArtifacts([...simJob.artifacts, ...simTask.pendingArtifacts])
          simTask.pendingArtifacts = []
          appendTaskLog(simTask, [`render | Uploaded ${totalFrames} output blobs. Task succeeded.`])
          broadcast({ type: "task_upserted", task })
          if (finishedHost) refreshHostBusyStatus(finishedHost)
        } else {
          broadcast({ type: "task_upserted", task })
        }
        changed = true
      } else {
        task.frame_progress = Math.round(nextProgress * 100) / 100
        const sample = Math.max(1, Math.min(63, Math.round(task.frame_progress * 64)))
        appendTaskLog(simTask, [`render | Fra:${currentFrame} Mem:1480.20M | Sample ${sample}/64`])
        broadcast({ type: "task_upserted", task })
      }
    }

    if (changed) {
      recomputeJob(simJob)
      scheduleTasks()
    }
  }
}

function seedInitialJobs() {
  if (!seedJobs) return
  const hostList = Array.from(states.values(), ({ view }) => view.host)
  const atlas = hostList[0]
  const ember = hostList[1] ?? hostList[0]
  const twinPeaks = hostList[2] ?? hostList[0]
  if (!atlas || !ember) return

  // 1. Running job submitted by me.login (with completed PNGs, live streaming task, and a retrying task)
  {
    const jobId = "00000000-0000-4000-8000-000000000101"
    const seed = jobSeedCounter++
    const createdAt = boot - 6 * minute
    const t0Id = "00000000-0000-4000-9000-000000000110"
    const t1Id = "00000000-0000-4000-9000-000000000111"
    const t2Id = "00000000-0000-4000-9000-000000000112"
    const t3Id = "00000000-0000-4000-9000-000000000113"

    const t0Artifacts = [1, 2, 3, 4, 5, 6].map((f) => makeArtifactForFrame(t0Id, seed, f, "PNG"))
    const baseSpec: JobSpec = {
      engine: "blender",
      blend_file: "kitchen_interior.blend",
      scene: "MainCamera",
      frames: "1-24",
      chunk_size: 6,
      format: "PNG",
      device: "optix",
      render_engine: "CYCLES",
      samples: 64,
      resolution: [1920, 1080],
      python_script: null,
      encode_video: true,
      video_fps: 24,
      video_crf: 18,
    }

    const t0: SimulatedTask = {
      task: {
        id: t0Id, job_id: jobId, index: 0,
        payload: { engine: "blender", blend_file: baseSpec.blend_file, scene: baseSpec.scene, frames: [1, 2, 3, 4, 5, 6], format: "PNG", device: "optix", render_engine: "CYCLES", samples: 64, resolution: [1920, 1080], python_script: null },
        status: "succeeded", attempt: 1, max_attempts: 3, host: atlas.id, gpu_index: 0,
        frames_done: 6, frame_progress: null, failed_on: [], error: null,
        started_at: createdAt + 2_000, finished_at: createdAt + 95_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [
        `render | Starting Blender 4.5.1 on ${atlas.spec.hostname} (GPU 0)`,
        "render | Fra:1 Mem:1410.22M | Sample 64/64",
        "render | Saved: 'out/frame_00001.png'",
        "render | Saved: 'out/frame_00002.png'",
        "render | Saved: 'out/frame_00003.png'",
        "render | Saved: 'out/frame_00004.png'",
        "render | Saved: 'out/frame_00005.png'",
        "render | Saved: 'out/frame_00006.png'",
        "render | Uploaded 6 output blobs. Task succeeded.",
      ],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    }

    const t1: SimulatedTask = {
      task: {
        id: t1Id, job_id: jobId, index: 1,
        payload: { engine: "blender", blend_file: baseSpec.blend_file, scene: baseSpec.scene, frames: [7, 8, 9, 10, 11, 12], format: "PNG", device: "optix", render_engine: "CYCLES", samples: 64, resolution: [1920, 1080], python_script: null },
        status: "running", attempt: 1, max_attempts: 3, host: ember.id, gpu_index: 0,
        frames_done: 1, frame_progress: 0.25, failed_on: [], error: null,
        started_at: createdAt + 15_000, finished_at: null,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [
        `render | Starting Blender 4.3.2 on ${ember.spec.hostname} (GPU 0)`,
        "render | Loading Cycles OptiX kernels",
        "render | Fra:7 Mem:1488.40M | Sample 64/64",
        "render | Saved: 'out/frame_00007.png'",
        "render | Time: 00:03.12 (Saving: 00:00.05)",
        "render | Fra:8 Mem:1491.10M | Sample 16/64",
      ],
      failOnce: false,
      pendingArtifacts: [makeArtifactForFrame(t1Id, seed, 7, "PNG")],
      jobSeed: seed,
    }

    const t2: SimulatedTask = {
      task: {
        id: t2Id, job_id: jobId, index: 2,
        payload: { engine: "blender", blend_file: baseSpec.blend_file, scene: baseSpec.scene, frames: [13, 14, 15, 16, 17, 18], format: "PNG", device: "optix", render_engine: "CYCLES", samples: 64, resolution: [1920, 1080], python_script: null },
        status: "running", attempt: 1, max_attempts: 3, host: atlas.id, gpu_index: 0,
        frames_done: 0, frame_progress: 0.25, failed_on: [], error: null,
        started_at: createdAt + 100_000, finished_at: null,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [
        `render | Starting Blender 4.5.1 on ${atlas.spec.hostname} (GPU 0)`,
        "render | Fra:13 Mem:21120.00M | Sample 16/64",
      ],
      failOnce: hostList.length >= 3,
      pendingArtifacts: [],
      jobSeed: seed,
    }

    const t3: SimulatedTask = {
      task: {
        id: t3Id, job_id: jobId, index: 3,
        payload: { engine: "blender", blend_file: baseSpec.blend_file, scene: baseSpec.scene, frames: [19, 20, 21, 22, 23, 24], format: "PNG", device: "optix", render_engine: "CYCLES", samples: 64, resolution: [1920, 1080], python_script: null },
        status: "queued", attempt: 0, max_attempts: 3, host: null, gpu_index: null,
        frames_done: 0, frame_progress: null, failed_on: [], error: null,
        started_at: null, finished_at: null,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    }

    for (const t of [t0, t1, t2, t3]) tasks.set(t.task.id, t)
    const simJob: SimulatedJob = {
      job: {
        tasks_per_gpu: 1,
        id: jobId, name: "kitchen_interior.blend", submitter: me.login, spec: baseSpec,
        target_hosts: [], status: "running", tasks_total: 4, tasks_succeeded: 1,
        frames_total: 24, frames_done: 7, error: null, created_at: createdAt, finished_at: null,
      },
      taskIds: [t0Id, t1Id, t2Id, t3Id],
      artifacts: sortedArtifacts(t0Artifacts),
      seed,
    }
    jobs.set(jobId, simJob)
    refreshHostBusyStatus(atlas.id, false)
    refreshHostBusyStatus(ember.id, false)
  }

  // 2. Finished PNG job submitted by another friend (tests non-submitter hiding cancel + full gallery)
  {
    const jobId = "00000000-0000-4000-8000-000000000102"
    const seed = jobSeedCounter++
    const createdAt = boot - 42 * minute
    const t0Id = "00000000-0000-4000-9000-000000000120"
    const t1Id = "00000000-0000-4000-9000-000000000121"
    const spec: JobSpec = {
      engine: "blender",
      blend_file: "product_turntable.blend",
      scene: null,
      frames: "1-8",
      chunk_size: 4,
      format: "PNG",
      device: "auto",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
      encode_video: false,
      video_fps: null,
      video_crf: null,
    }
    const a0 = [1, 2, 3, 4].map((f) => makeArtifactForFrame(t0Id, seed, f, "PNG"))
    const a1 = [5, 6, 7, 8].map((f) => makeArtifactForFrame(t1Id, seed, f, "PNG"))
    tasks.set(t0Id, {
      task: {
        id: t0Id, job_id: jobId, index: 0,
        payload: { engine: "blender", blend_file: spec.blend_file, scene: null, frames: [1, 2, 3, 4], format: "PNG", device: "auto", render_engine: null, samples: null, resolution: null, python_script: null },
        status: "succeeded", attempt: 1, max_attempts: 3, host: twinPeaks.id, gpu_index: 0,
        frames_done: 4, frame_progress: null, failed_on: [], error: null,
        started_at: createdAt + 1_000, finished_at: createdAt + 75_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [
        `render | Starting Blender 4.5.1 on ${twinPeaks.spec.hostname} (GPU 0)`,
        "render | Saved: 'out/frame_00001.png'",
        "render | Saved: 'out/frame_00002.png'",
        "render | Saved: 'out/frame_00003.png'",
        "render | Saved: 'out/frame_00004.png'",
        "render | Uploaded 4 output blobs. Task succeeded.",
      ],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    tasks.set(t1Id, {
      task: {
        id: t1Id, job_id: jobId, index: 1,
        payload: { engine: "blender", blend_file: spec.blend_file, scene: null, frames: [5, 6, 7, 8], format: "PNG", device: "auto", render_engine: null, samples: null, resolution: null, python_script: null },
        status: "succeeded", attempt: 2, max_attempts: 3, host: ember.id, gpu_index: 0,
        frames_done: 4, frame_progress: null, failed_on: [atlas.id], error: null,
        started_at: createdAt + 35_000, finished_at: createdAt + 110_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [
        `render | Starting Blender 4.3.2 on ${ember.spec.hostname} (GPU 0) (attempt 2/3)`,
        "render | Saved: 'out/frame_00005.png'",
        "render | Saved: 'out/frame_00006.png'",
        "render | Saved: 'out/frame_00007.png'",
        "render | Saved: 'out/frame_00008.png'",
        "render | Uploaded 4 output blobs. Task succeeded.",
      ],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId, name: "product_turntable.blend", submitter: ownerA, spec,
        target_hosts: [], status: "succeeded", tasks_total: 2, tasks_succeeded: 2,
        frames_total: 8, frames_done: 8, error: null, created_at: createdAt, finished_at: createdAt + 110_000,
      },
      taskIds: [t0Id, t1Id],
      artifacts: sortedArtifacts([...a0, ...a1]),
      seed,
    })
  }

  // 3. Finished OPEN_EXR job (shows EXR file tiles in gallery)
  {
    const jobId = "00000000-0000-4000-8000-000000000103"
    const seed = jobSeedCounter++
    const createdAt = boot - 95 * minute
    const t0Id = "00000000-0000-4000-9000-000000000130"
    const spec: JobSpec = {
      engine: "blender",
      blend_file: "hero_compositing.blend",
      scene: "CompPass",
      frames: "1-4",
      chunk_size: 4,
      format: "OPEN_EXR",
      device: "cuda",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
      encode_video: false,
      video_fps: null,
      video_crf: null,
    }
    const arts = [1, 2, 3, 4].map((f) => makeArtifactForFrame(t0Id, seed, f, "OPEN_EXR"))
    tasks.set(t0Id, {
      task: {
        id: t0Id, job_id: jobId, index: 0,
        payload: { engine: "blender", blend_file: spec.blend_file, scene: spec.scene, frames: [1, 2, 3, 4], format: "OPEN_EXR", device: "cuda", render_engine: null, samples: null, resolution: null, python_script: null },
        status: "succeeded", attempt: 1, max_attempts: 3, host: atlas.id, gpu_index: 0,
        frames_done: 4, frame_progress: null, failed_on: [], error: null,
        started_at: createdAt + 2_000, finished_at: createdAt + 140_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [
        `render | Starting Blender 4.5.1 on ${atlas.spec.hostname} (GPU 0)`,
        "render | Saved: 'out/frame_00001.exr'",
        "render | Saved: 'out/frame_00002.exr'",
        "render | Saved: 'out/frame_00003.exr'",
        "render | Saved: 'out/frame_00004.exr'",
        "render | Uploaded 4 output blobs. Task succeeded.",
      ],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId, name: "hero_compositing.blend", submitter: me.login, spec,
        target_hosts: [atlas.id], status: "succeeded", tasks_total: 1, tasks_succeeded: 1,
        frames_total: 4, frames_done: 4, error: null, created_at: createdAt, finished_at: createdAt + 140_000,
      },
      taskIds: [t0Id],
      artifacts: sortedArtifacts(arts),
      seed,
    })
  }

  // 4. Failed job (exhausted 3 attempts with Cycles error)
  {
    const jobId = "00000000-0000-4000-8000-000000000104"
    const seed = jobSeedCounter++
    const createdAt = boot - 180 * minute
    const t0Id = "00000000-0000-4000-9000-000000000140"
    const t1Id = "00000000-0000-4000-9000-000000000141"
    const spec: JobSpec = {
      engine: "blender",
      blend_file: "broken_shader_test.blend",
      scene: null,
      frames: "1-6",
      chunk_size: 3,
      format: "PNG",
      device: "optix",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
      encode_video: false,
      video_fps: null,
      video_crf: null,
    }
    const a0 = [1, 2, 3].map((f) => makeArtifactForFrame(t0Id, seed, f, "PNG"))
    const err = "Cycles: Illegal address in CUDA queue copy_from_device (integrator_shade_surface)"
    tasks.set(t0Id, {
      task: {
        id: t0Id, job_id: jobId, index: 0,
        payload: { engine: "blender", blend_file: spec.blend_file, scene: null, frames: [1, 2, 3], format: "PNG", device: "optix", render_engine: null, samples: null, resolution: null, python_script: null },
        status: "succeeded", attempt: 1, max_attempts: 3, host: atlas.id, gpu_index: 0,
        frames_done: 3, frame_progress: null, failed_on: [], error: null,
        started_at: createdAt + 2_000, finished_at: createdAt + 42_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: ["render | Saved: 'out/frame_00001.png'", "render | Saved: 'out/frame_00002.png'", "render | Saved: 'out/frame_00003.png'"],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    tasks.set(t1Id, {
      task: {
        id: t1Id, job_id: jobId, index: 1,
        payload: { engine: "blender", blend_file: spec.blend_file, scene: null, frames: [4, 5, 6], format: "PNG", device: "optix", render_engine: null, samples: null, resolution: null, python_script: null },
        status: "failed", attempt: 3, max_attempts: 3, host: twinPeaks.id, gpu_index: 0,
        frames_done: 0, frame_progress: null, failed_on: [atlas.id, ember.id, twinPeaks.id], error: err,
        started_at: createdAt + 80_000, finished_at: createdAt + 92_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: [
        `render | Starting Blender 4.5.1 on ${twinPeaks.spec.hostname} (GPU 0) (attempt 3/3)`,
        "render | Fra:4 Mem:18200.40M | Sample 12/64",
        `render | Error: ${err}`,
        "render | Blender exited with status 1",
      ],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId, name: "broken_shader_test.blend", submitter: ownerB, spec,
        target_hosts: [], status: "failed", tasks_total: 2, tasks_succeeded: 1,
        frames_total: 6, frames_done: 3, error: err, created_at: createdAt, finished_at: createdAt + 92_000,
      },
      taskIds: [t0Id, t1Id],
      artifacts: sortedArtifacts(a0),
      seed,
    })
  }

  // 5. Cancelled job
  {
    const jobId = "00000000-0000-4000-8000-000000000105"
    const seed = jobSeedCounter++
    const createdAt = boot - 320 * minute
    const t0Id = "00000000-0000-4000-9000-000000000150"
    const t1Id = "00000000-0000-4000-9000-000000000151"
    const spec: JobSpec = {
      engine: "blender",
      blend_file: "volumetric_clouds.blend",
      scene: null,
      frames: "1-8",
      chunk_size: 4,
      format: "PNG",
      device: "auto",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
      encode_video: false,
      video_fps: null,
      video_crf: null,
    }
    const a0 = [1, 2, 3, 4].map((f) => makeArtifactForFrame(t0Id, seed, f, "PNG"))
    tasks.set(t0Id, {
      task: {
        id: t0Id, job_id: jobId, index: 0,
        payload: { engine: "blender", blend_file: spec.blend_file, scene: null, frames: [1, 2, 3, 4], format: "PNG", device: "auto", render_engine: null, samples: null, resolution: null, python_script: null },
        status: "succeeded", attempt: 1, max_attempts: 3, host: ember.id, gpu_index: 0,
        frames_done: 4, frame_progress: null, failed_on: [], error: null,
        started_at: createdAt + 2_000, finished_at: createdAt + 60_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: ["render | Saved: 'out/frame_00001.png'", "render | Uploaded 4 output blobs. Task succeeded."],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    tasks.set(t1Id, {
      task: {
        id: t1Id, job_id: jobId, index: 1,
        payload: { engine: "blender", blend_file: spec.blend_file, scene: null, frames: [5, 6, 7, 8], format: "PNG", device: "auto", render_engine: null, samples: null, resolution: null, python_script: null },
        status: "cancelled", attempt: 1, max_attempts: 3, host: atlas.id, gpu_index: 0,
        frames_done: 1, frame_progress: null, failed_on: [], error: null,
        started_at: createdAt + 4_000, finished_at: createdAt + 65_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: ["render | Fra:5 Mem:3210.00M | Sample 64/64", "render | Cancelled by submitter"],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId, name: "volumetric_clouds.blend", submitter: me.login, spec,
        target_hosts: [], status: "cancelled", tasks_total: 2, tasks_succeeded: 1,
        frames_total: 8, frames_done: 4, error: null, created_at: createdAt, finished_at: createdAt + 65_000,
      },
      taskIds: [t0Id, t1Id],
      artifacts: sortedArtifacts(a0),
      seed,
    })
  }

  // 6. Succeeded Container / AI batch job (PyTorch CUDA with JSON metrics artifact)
  {
    const jobId = "00000000-0000-4000-8000-000000000106"
    const seed = jobSeedCounter++
    const createdAt = boot - 18 * minute
    const t0Id = "00000000-0000-4000-9000-000000000160"
    const t1Id = "00000000-0000-4000-9000-000000000161"
    const spec: JobSpec = {
      engine: "container",
      image: "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
      command: ["python3", "eval_shard.py"],
      env: [{ key: "BATCH_SIZE", value: "32" }],
      tasks: 2,
      use_gpu: true,
      min_vram_bytes: 16 * GiB,
      min_cuda: "12.0",
      whole_host: false,
    }
    const a0 = makeTextArtifact(
      t0Id,
      "out/shard_0_metrics.json",
      JSON.stringify({ shard: 0, samples: 512, throughput_samples_s: 148.4, gpu: "RTX 4090" }, null, 2),
    )
    const a1 = makeTextArtifact(
      t1Id,
      "out/shard_1_metrics.json",
      JSON.stringify({ shard: 1, samples: 512, throughput_samples_s: 121.9, gpu: "RTX 3090" }, null, 2),
    )
    tasks.set(t0Id, {
      task: {
        id: t0Id, job_id: jobId, index: 0,
        payload: { engine: "container", image: spec.image, command: spec.command, env: spec.env, task_index: 0, task_count: 2, use_gpu: true, whole_host: false },
        status: "succeeded", attempt: 1, max_attempts: 3, host: atlas.id, gpu_index: 0,
        frames_done: 0, frame_progress: 1, failed_on: [], error: null,
        started_at: createdAt + 1_000, finished_at: createdAt + 28_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: ["docker | Pulling pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime", "PROGRESS: 50", "PROGRESS: 100", "worker | Uploaded out/shard_0_metrics.json"],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    tasks.set(t1Id, {
      task: {
        id: t1Id, job_id: jobId, index: 1,
        payload: { engine: "container", image: spec.image, command: spec.command, env: spec.env, task_index: 1, task_count: 2, use_gpu: true, whole_host: false },
        status: "succeeded", attempt: 1, max_attempts: 3, host: twinPeaks.id, gpu_index: 0,
        frames_done: 0, frame_progress: 1, failed_on: [], error: null,
        started_at: createdAt + 1_500, finished_at: createdAt + 33_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: ["docker | Running eval_shard.py (TASK_INDEX=1/2)", "PROGRESS: 50", "PROGRESS: 100", "worker | Uploaded out/shard_1_metrics.json"],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId, name: "PyTorch Eval Shards", submitter: me.login, spec,
        target_hosts: [], status: "succeeded", tasks_total: 2, tasks_succeeded: 2,
        frames_total: 0, frames_done: 0, error: null, created_at: createdAt, finished_at: createdAt + 33_000,
      },
      taskIds: [t0Id, t1Id],
      artifacts: sortedArtifacts([a0, a1]),
      seed,
    })
  }

  // 7. Succeeded Script job (GPU & CUDA check with .txt artifact)
  {
    const jobId = "00000000-0000-4000-8000-000000000107"
    const seed = jobSeedCounter++
    const createdAt = boot - 11 * minute
    const t0Id = "00000000-0000-4000-9000-000000000170"
    const spec: JobSpec = {
      engine: "command",
      script: "nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv > \"$OUT_DIR/gpu_report.csv\"\necho PROGRESS: 100",
      env: [],
      tasks: 1,
      min_vram_bytes: 0,
      min_cuda: null,
      whole_host: false,
    }
    const csv = makeTextArtifact(
      t0Id,
      "out/gpu_report.csv",
      "name, memory.total [MiB], driver_version\nNVIDIA GeForce RTX 4090, 24564 MiB, 570.133.07\n",
    )
    tasks.set(t0Id, {
      task: {
        id: t0Id, job_id: jobId, index: 0,
        payload: { engine: "command", script: spec.script, env: [], task_index: 0, task_count: 1, whole_host: false },
        status: "succeeded", attempt: 1, max_attempts: 3, host: atlas.id, gpu_index: 0,
        frames_done: 0, frame_progress: 1, failed_on: [], error: null,
        started_at: createdAt + 500, finished_at: createdAt + 4_000,
        endpoint_url: null, reclaim_deadline_at: null,
      },
      logs: ["script | Running task 1/1 on atlas", "PROGRESS: 100", "worker | Uploaded out/gpu_report.csv"],
      failOnce: false, pendingArtifacts: [], jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId, name: "Cluster GPU Audit", submitter: me.login, spec,
        target_hosts: [], status: "succeeded", tasks_total: 1, tasks_succeeded: 1,
        frames_total: 0, frames_done: 0, error: null, created_at: createdAt, finished_at: createdAt + 4_000,
      },
      taskIds: [t0Id],
      artifacts: [csv],
      seed,
    })
  }

  // 8. Active Interactive GPU Session (JupyterLab PyTorch GPU ready on twin-peaks)
  {
    const jobId = "00000000-0000-4000-8000-000000000108"
    const seed = jobSeedCounter++
    const createdAt = boot - 9 * minute
    const t0Id = "00000000-0000-4000-9000-000000000180"
    const authToken = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"
    const sessionHost = twinPeaks
    const spec: JobSpec = {
      engine: "session",
      runtime: "jupyter",
      image: "quay.io/jupyter/pytorch-notebook:cuda12-latest",
      command: [],
      env: [],
      port: 8888,
      persist_workspace: true,
      use_gpu: true,
      min_vram_bytes: 8 * GiB,
      min_cuda: "12.0",
      whole_host: false,
    }
    const endpointUrl = `/sessions/${t0Id}/?token=${authToken}`
    tasks.set(t0Id, {
      task: {
        id: t0Id,
        job_id: jobId,
        index: 0,
        payload: {
          engine: "session",
          runtime: spec.runtime,
          image: spec.image,
          command: [],
          env: [],
          port: spec.port,
          persist_workspace: spec.persist_workspace,
          owner: me.login,
          base_path: `/sessions/${t0Id}`,
          auth_token: authToken,
          use_gpu: true,
          whole_host: false,
        },
        status: "running",
        attempt: 1,
        max_attempts: 1,
        host: sessionHost.id,
        gpu_index: 0,
        frames_done: 0,
        frame_progress: null,
        failed_on: [],
        error: null,
        started_at: createdAt + 1_500,
        finished_at: null,
        endpoint_url: endpointUrl,
        reclaim_deadline_at: null,
      },
      logs: [
        `session | Starting JupyterLab (${spec.image}) on ${sessionHost.spec.hostname} (GPU 0)`,
        `session | Exposing port 8888 via /sessions/${t0Id}/ (persistent /workspace)`,
        `session | Readiness probe succeeded — proxy available at ${endpointUrl}`,
      ],
      failOnce: false,
      pendingArtifacts: [],
      jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId,
        name: "JupyterLab PyTorch GPU",
        submitter: me.login,
        spec,
        target_hosts: [],
        status: "running",
        tasks_total: 1,
        tasks_succeeded: 0,
        frames_total: 0,
        frames_done: 0,
        error: null,
        created_at: createdAt,
        finished_at: null,
      },
      taskIds: [t0Id],
      artifacts: [],
      seed,
    })
    refreshHostBusyStatus(sessionHost.id, false)
  }

  // 9. Succeeded Multi-Node Distributed Cluster job (2-node PyTorch DDP gang)
  {
    const jobId = "00000000-0000-4000-8000-000000000109"
    const seed = jobSeedCounter++
    const createdAt = boot - 26 * minute
    const t0Id = "00000000-0000-4000-9000-000000000190"
    const t1Id = "00000000-0000-4000-9000-000000000191"
    const masterAddr = atlas.spec.capabilities?.tailscale_ip ?? "100.64.0.11"
    const spec: JobSpec = {
      engine: "distributed",
      image: "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
      command: ["sh", "-c", "torchrun --nnodes=$WORLD_SIZE --node_rank=$NODE_RANK /work/train_ddp.py"],
      env: [{ key: "NCCL_DEBUG", value: "INFO" }],
      nodes: 2,
      master_port: 29500,
      use_gpu: true,
      min_vram_bytes: 16 * GiB,
      min_cuda: "12.0",
      whole_host: true,
    }
    const r0Art = makeTextArtifact(
      t0Id,
      "out/rank_0_summary.json",
      JSON.stringify({ node_rank: 0, world_size: 2, master_addr: masterAddr, master_port: 29500, loss: 0.142 }, null, 2),
    )
    const r1Art = makeTextArtifact(
      t1Id,
      "out/rank_1_summary.json",
      JSON.stringify({ node_rank: 1, world_size: 2, master_addr: masterAddr, master_port: 29500, loss: 0.145 }, null, 2),
    )
    tasks.set(t0Id, {
      task: {
        id: t0Id,
        job_id: jobId,
        index: 0,
        payload: {
          engine: "distributed",
          image: spec.image,
          command: spec.command,
          env: spec.env,
          node_rank: 0,
          world_size: 2,
          master_addr: masterAddr,
          master_port: spec.master_port,
          use_gpu: true,
          whole_host: true,
        },
        status: "succeeded",
        attempt: 1,
        max_attempts: 1,
        host: atlas.id,
        gpu_index: 0,
        frames_done: 0,
        frame_progress: 1,
        failed_on: [],
        error: null,
        started_at: createdAt + 1_000,
        finished_at: createdAt + 48_000,
        endpoint_url: null,
        reclaim_deadline_at: null,
      },
      logs: [
        `distributed | Starting Rank 0/2 (Master) (${spec.image}) on ${atlas.spec.hostname}`,
        `distributed | MASTER_ADDR=${masterAddr} MASTER_PORT=29500 WORLD_SIZE=2 NODE_RANK=0`,
        "PROGRESS: 100",
        "worker | Uploaded out/rank_0_summary.json. Task succeeded.",
      ],
      failOnce: false,
      pendingArtifacts: [],
      jobSeed: seed,
    })
    tasks.set(t1Id, {
      task: {
        id: t1Id,
        job_id: jobId,
        index: 1,
        payload: {
          engine: "distributed",
          image: spec.image,
          command: spec.command,
          env: spec.env,
          node_rank: 1,
          world_size: 2,
          master_addr: masterAddr,
          master_port: spec.master_port,
          use_gpu: true,
          whole_host: true,
        },
        status: "succeeded",
        attempt: 1,
        max_attempts: 1,
        host: twinPeaks.id,
        gpu_index: 0,
        frames_done: 0,
        frame_progress: 1,
        failed_on: [],
        error: null,
        started_at: createdAt + 1_000,
        finished_at: createdAt + 49_000,
        endpoint_url: null,
        reclaim_deadline_at: null,
      },
      logs: [
        `distributed | Starting Rank 1/2 (${spec.image}) on ${twinPeaks.spec.hostname}`,
        `distributed | MASTER_ADDR=${masterAddr} MASTER_PORT=29500 WORLD_SIZE=2 NODE_RANK=1`,
        "PROGRESS: 100",
        "worker | Uploaded out/rank_1_summary.json. Task succeeded.",
      ],
      failOnce: false,
      pendingArtifacts: [],
      jobSeed: seed,
    })
    jobs.set(jobId, {
      job: {
        tasks_per_gpu: 1,
        id: jobId,
        name: "PyTorch DDP 2-Node Run",
        submitter: me.login,
        spec,
        target_hosts: [],
        status: "succeeded",
        tasks_total: 2,
        tasks_succeeded: 2,
        frames_total: 0,
        frames_done: 0,
        error: null,
        created_at: createdAt,
        finished_at: createdAt + 49_000,
      },
      taskIds: [t0Id, t1Id],
      artifacts: sortedArtifacts([r0Art, r1Art]),
      seed,
    })
  }
}

seedInitialJobs()

function listJobs(): Job[] {
  return Array.from(jobs.values(), (entry) => entry.job).sort((a, b) => b.created_at - a.created_at)
}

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

function text(response: ServerResponse, status: number, body: string) {
  response.writeHead(status, { "Content-Type": "text/plain; charset=utf-8" })
  response.end(body)
}

async function readBodyBuffer(request: IncomingMessage, maxBytes: number): Promise<Buffer | null> {
  const chunks: Buffer[] = []
  let total = 0
  for await (const chunk of request) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)
    total += buf.length
    if (total > maxBytes) {
      request.resume()
      return null
    }
    chunks.push(buf)
  }
  return Buffer.concat(chunks)
}

async function readJson<T>(request: IncomingMessage): Promise<T | undefined> {
  try {
    const buf = await readBodyBuffer(request, MAX_JSON_BYTES)
    if (!buf) return undefined
    return JSON.parse(buf.toString("utf8")) as T
  } catch {
    return undefined
  }
}

async function readPaused(request: IncomingMessage): Promise<boolean | undefined> {
  const payload = await readJson<unknown>(request)
  if (typeof payload === "object" && payload !== null && "paused" in payload && typeof payload.paused === "boolean") {
    return payload.paused
  }
  return undefined
}

/**
 * Dev-only stall: `kill -USR2 <pid>` toggles it. While stalled, browser sockets stay open but
 * receive nothing, not even a new connection's snapshot, as a hung coordinator or proxy would.
 */
let stalled = false
const awaitingSnapshot = new Set<WebSocket>()

function listActiveTasks(): Task[] {
  const active: Task[] = []
  for (const sim of tasks.values()) {
    if (sim.task.status === "assigned" || sim.task.status === "running") {
      active.push(sim.task)
    }
  }
  return active
}

function sendSnapshot(client: WebSocket) {
  const snapshot: BrowserEvent = {
    type: "snapshot",
    hosts: hostsWithRecent(),
    jobs: listJobs(),
    active_tasks: listActiveTasks(),
    services: listServices(),
  }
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
  broadcastHostServices(host.id)
  if (status === "paused") handleHostPaused(host.id)
  else if (status === "offline") handleHostOffline(host.id)
  else if (status === "idle") handleHostUnpaused(host.id)
}

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;")
}

function renderFakeSessionHtml(job: Job, task: Task, restPath: string): string {
  const payload = task.payload.engine === "session" ? task.payload : null
  const runtime = payload ? sessionRuntimeLabel(payload.runtime) : "Session"
  const hostName = task.host ? (states.get(task.host)?.view.host.spec.hostname ?? task.host) : "unassigned"
  const reclaimNote =
    task.reclaim_deadline_at != null
      ? `<p style="padding:12px 14px;border-radius:8px;background:#78350f;color:#fef3c7;font-weight:600;">Host owner is reclaiming this GPU — save your work to /workspace!</p>`
      : ""
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>${escapeHtml(job.name)} · ${escapeHtml(runtime)}</title>
  <style>
    body { font-family: system-ui, -apple-system, sans-serif; background: #09090b; color: #f4f4f5; margin: 0; padding: 32px; }
    .card { max-width: 680px; margin: 0 auto; background: #18181b; border: 1px solid #27272a; border-radius: 14px; padding: 24px; }
    .badge { display: inline-block; padding: 3px 10px; border-radius: 999px; background: #134e4a; color: #99f6e4; font-size: 12px; font-weight: 600; }
    code { background: #27272a; padding: 2px 6px; border-radius: 6px; font-size: 13px; }
    dl { display: grid; grid-template-columns: 160px 1fr; gap: 8px 16px; margin-top: 20px; font-size: 14px; }
    dt { color: #a1a1aa; }
    dd { margin: 0; font-family: ui-monospace, SFMono-Regular, monospace; }
  </style>
</head>
<body>
  <div class="card">
    <span class="badge">${escapeHtml(runtime)} · Fake Reverse Proxy</span>
    <h1 style="margin:12px 0 6px;font-size:22px;">${escapeHtml(job.name)}</h1>
    <p style="margin:0;color:#a1a1aa;font-size:14px;">Simulated coordinator proxy endpoint at <code>/sessions/${escapeHtml(task.id)}/${escapeHtml(restPath)}</code>.</p>
    ${reclaimNote}
    <dl>
      <dt>Task ID</dt><dd>${escapeHtml(task.id)}</dd>
      <dt>Host</dt><dd>${escapeHtml(hostName)}</dd>
      <dt>Image</dt><dd>${escapeHtml(payload?.image ?? "—")}</dd>
      <dt>Container Port</dt><dd>${payload?.port ?? 0}</dd>
      <dt>Workspace</dt><dd>${payload?.persist_workspace ? "/workspace (persistent)" : "ephemeral"}</dd>
      <dt>Owner</dt><dd>${escapeHtml(payload?.owner ?? job.submitter)}</dd>
    </dl>
  </div>
</body>
</html>`
}

const address = `http://127.0.0.1:${port}`
const MINUTE = 60_000
const DAY = 24 * 60 * MINUTE

/** A generated avatar, so the profile-picture path renders without network access. */
function avatarDataUrl(hue: number): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${hue} 70% 62%)"/><stop offset="1" stop-color="hsl(${hue + 40} 65% 42%)"/></linearGradient></defs><rect width="64" height="64" fill="url(#g)"/><circle cx="32" cy="26" r="11" fill="rgba(255,255,255,.85)"/><path d="M12 60c2-12 10-18 20-18s18 6 20 18z" fill="rgba(255,255,255,.85)"/></svg>`
  return `data:image/svg+xml,${encodeURIComponent(svg)}`
}

/** Everyone who owns a seed host or submitted a seed job, plus one friend who has only looked around. */
const memberSeeds: Array<{ login: string; display_name: string; avatarHue: number | null; firstDaysAgo: number; lastMinutesAgo: number }> = [
  { login: "maya@github", display_name: "Maya Chen", avatarHue: 320, firstDaysAgo: 41, lastMinutesAgo: 1 },
  { login: "alex@github", display_name: "Alex Rivera", avatarHue: null, firstDaysAgo: 38, lastMinutesAgo: 47 },
  { login: "nina@github", display_name: "Nina Okafor", avatarHue: 200, firstDaysAgo: 27, lastMinutesAgo: 60 * 26 },
  { login: "sam@github", display_name: "Sam Park", avatarHue: null, firstDaysAgo: 3, lastMinutesAgo: 60 * 24 * 3 },
].filter((seed) => seed.login !== me.login)

function members(): Member[] {
  const now = Date.now()
  const others = memberSeeds.map((seed) => ({
    login: seed.login,
    display_name: seed.display_name,
    profile_pic_url: seed.avatarHue === null ? null : avatarDataUrl(seed.avatarHue),
    first_seen_ms: boot - seed.firstDaysAgo * DAY,
    last_seen_ms: now - seed.lastMinutesAgo * MINUTE,
  }))
  const you: Member = { ...me, first_seen_ms: boot - 45 * DAY, last_seen_ms: now }
  return [you, ...others].sort((a, b) => b.last_seen_ms - a.last_seen_ms)
}

const chatMessages: ChatMessage[] = []
function chat(author: string | null, display_name: string, text: string, minutesAgo: number): ChatMessage {
  const message: ChatMessage = {
    id: chatMessages.length + 1,
    author,
    display_name,
    text,
    created_at_ms: Date.now() - minutesAgo * MINUTE,
    to_bot: author !== null && mentionsBot(text),
  }
  chatMessages.push(message)
  return message
}
chat("maya@github", "Maya Chen", "Anyone else seeing the 4090 box drop off overnight?", 52)
chat("alex@github", "Alex Rivera", "Yeah, I think it's the power-saving setting. I'll flip it tonight.", 49)
chat("maya@github", "Maya Chen", "@t3 can the host list show which GPUs are free to take jobs first?", 48)
chat(null, "T3 Code", "Done. Free hosts now sort first and the rest keep their order: https://github.com/example/hosting-gpu/pull/42", 41)
chat(login, me.display_name, "Nice, that's much easier to scan.", 40)
chat("nina@github", "Nina Okafor", "Thanks! Could the job form also say how much VRAM each host has? @t3", 12)
chat(null, "T3 Code", "Opened https://github.com/example/hosting-gpu/pull/43. The host picker now shows VRAM next to the GPU model.", 6)
let botRuns = 0
// Oldest first, like the coordinator orders them.
const chatReactions: ChatReaction[] = [
  { message_id: 4, emoji: "🎉", logins: ["maya@github", "alex@github"] },
  { message_id: 7, emoji: "👍", logins: ["nina@github"] },
]
function toggleReaction(message_id: number, emoji: string, who: string): ChatReaction[] {
  const at = chatReactions.findIndex((r) => r.message_id === message_id && r.emoji === emoji)
  const found = chatReactions[at]
  if (!found) chatReactions.push({ message_id, emoji, logins: [who] })
  else if (!found.logins.includes(who)) found.logins.push(who)
  else if (found.logins.length > 1) found.logins = found.logins.filter((l) => l !== who)
  else chatReactions.splice(at, 1)
  chatReactions.sort((a, b) => a.message_id - b.message_id)
  return chatReactions.filter((r) => r.message_id === message_id)
}

// Always-on services. The fake host "runs" each one: the state follows the
// host's status, and a crashing service counts restarts.
const services = new Map<string, Service>()

function serviceView(service: Service): Service {
  const status = states.get(service.host)?.view.host.status ?? "offline"
  const state: Service["state"] =
    status === "offline" ? "host_offline"
    : status === "paused" ? "host_paused"
    : !service.running ? "stopped"
    : service.state === "host_offline" || service.state === "host_paused" || service.state === "stopped" ? "running"
    : service.state
  return { ...service, state }
}

function listServices(): Service[] {
  return [...services.values()].map(serviceView)
}

function putService(service: Service) {
  services.set(service.id, service)
  broadcast({ type: "service_upserted", service: serviceView(service) })
}

function broadcastHostServices(hostId: HostId) {
  for (const service of services.values()) {
    if (service.host === hostId) broadcast({ type: "service_upserted", service: serviceView(service) })
  }
}

function serviceLog(service: Service): string[] {
  const now = Date.now()
  const stamp = (ago: number) => new Date(now - ago).toISOString().replace(/\.(\d{3})Z$/, ".$1000000Z")
  const lines = [
    [9 * minute, `[boot] ${service.name} starting on ${states.get(service.host)?.view.host.spec.hostname ?? "host"}`],
    [9 * minute - 800, "Logged in to Discord as Jinx#0451"],
    [7 * minute, "Ready: serving 3 guilds"],
    [4 * minute, "warn: rate limited on /channels, retrying in 1.2s"],
    [2 * minute, "Command /roll from maya: 17"],
    [40 * second, "Heartbeat ack 42ms"],
  ] as const
  return service.state === "restarting"
    ? [`${stamp(20 * second)} RuntimeError: CUDA error: out of memory`, `${stamp(8 * second)} RuntimeError: CUDA error: out of memory`]
    : lines.map(([ago, text]) => `${stamp(ago)} ${text}`)
}

function seedServices() {
  const ids = [...states.keys()]
  const noGpu = ids.find((id) => {
    const { capabilities } = states.get(id)!.view.host.spec
    return capabilities.docker && !capabilities.docker_gpu
  })
  const gpuHost = ids.find((id) => states.get(id)!.view.host.spec.capabilities.docker_gpu)
  const base = { owner: me.login, revision: 1, error: null, exit_code: null, restart_count: 0 }
  if (noGpu ?? gpuHost) {
    services.set("7d0c7a52-4d6e-4b7b-9d0e-2f8f2a1c0001", {
      ...base,
      id: "7d0c7a52-4d6e-4b7b-9d0e-2f8f2a1c0001",
      name: "Jinx",
      host: (noGpu ?? gpuHost)!,
      spec: {
        image: "node:22-alpine",
        command: ["node", "bot.js"],
        env: [{ key: "DISCORD_TOKEN", value: "…" }],
        inputs: [],
        use_gpu: false,
        persist_data: true,
      },
      running: true,
      created_at: Date.now() - 3 * 24 * 60 * minute,
      updated_at: Date.now() - 9 * minute,
      state: "running",
      restart_count: 2,
      exit_code: 1,
      started_at: Date.now() - 9 * minute,
    })
  }
  if (gpuHost) {
    services.set("7d0c7a52-4d6e-4b7b-9d0e-2f8f2a1c0002", {
      ...base,
      id: "7d0c7a52-4d6e-4b7b-9d0e-2f8f2a1c0002",
      name: "whisper-api",
      host: gpuHost,
      spec: { image: "ghcr.io/example/whisper-api:1.4", command: [], env: [], inputs: [], use_gpu: true, persist_data: false },
      running: true,
      created_at: Date.now() - 26 * 60 * minute,
      updated_at: Date.now() - 2 * minute,
      state: "restarting",
      restart_count: 14,
      exit_code: 137,
      started_at: Date.now() - 20 * second,
    })
  }
}
seedServices()

const server = createServer(async (request, response) => {
  response.on("finish", () => console.log(`${request.method} ${request.url} ${response.statusCode}`))
  const url = URL.parse(request.url ?? "/", address)
  if (url === null) return json(response, 400, { error: "Invalid URL" })

  const { pathname, searchParams } = url
  if (options.anonymous && (pathname.startsWith("/api/") || pathname.startsWith("/sessions/"))) {
    return text(response, 401, "caller is not a known tailnet user")
  }

  // Simulated Interactive Session reverse proxy (/sessions/{task_id} and /sessions/{task_id}/*)
  const sessionRoute = /^\/sessions\/([^/]+)(?:\/(.*))?$/.exec(pathname)
  if (sessionRoute) {
    const [, taskId, rest = ""] = sessionRoute
    const simTask = tasks.get(taskId)
    if (!simTask || simTask.task.payload.engine !== "session") {
      return text(response, 404, "interactive session not found")
    }
    if (!simTask.task.endpoint_url || (simTask.task.status !== "running" && simTask.task.status !== "assigned")) {
      return text(response, 503, "interactive session container is not ready")
    }
    const simJob = jobs.get(simTask.task.job_id)
    if (!simJob) return text(response, 404, "job not found")
    const html = renderFakeSessionHtml(simJob.job, simTask.task, rest)
    response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" })
    response.end(html)
    return
  }

  if (request.method === "GET" && pathname === "/api/coordinator") return json(response, 200, coordinatorInfo)
  if (request.method === "GET" && pathname === "/api/agent/builds") return json(response, 200, agentBuilds)
  if (request.method === "GET" && pathname === "/api/cli/builds") return json(response, 200, agentBuilds)
  if (request.method === "GET" && pathname === "/api/android/build") return json(response, 200, androidBuild)
  if (request.method === "GET" && pathname === "/download/android/hosting-gpu.apk") {
    if (!androidBuild) return text(response, 404, "no Android app on this coordinator")
    response.writeHead(200, {
      "Content-Type": "application/vnd.android.package-archive",
      "Content-Length": fakeApk.length,
      "Content-Disposition": 'attachment; filename="hosting-gpu.apk"',
    })
    response.end(fakeApk)
    return
  }
  if (request.method === "GET" && /^\/install(-mcp)?\.(sh|ps1)$/.test(pathname)) {
    return text(response, 200, `# Stub ${pathname.slice(1)} from the fake coordinator; the real one installs the agent or the CLI.\n`)
  }
  if (request.method === "GET" && pathname === "/api/me") return json(response, 200, me)
  if (request.method === "GET" && pathname === "/api/members") return json(response, 200, members())
  if (request.method === "GET" && pathname === "/api/chat") {
    const after = Number(searchParams.get("after") ?? Number.NaN)
    const messages = Number.isNaN(after) ? chatMessages.slice(-200) : chatMessages.filter((m) => m.id > after).slice(0, 200)
    const bot: ChatBot = botRuns > 0 ? "working" : "idle"
    const oldest = chatMessages.at(-200)?.id ?? 0
    const reactions = chatReactions.filter((r) => r.message_id >= oldest)
    return json(response, 200, { messages, bot, reactions } satisfies ChatState)
  }
  const reactRoute = /^\/api\/chat\/(\d+)\/reactions$/.exec(pathname)
  if (request.method === "POST" && reactRoute) {
    const id = Number(reactRoute[1])
    const payload = await readJson<{ emoji?: unknown }>(request)
    const emoji = typeof payload?.emoji === "string" ? payload.emoji.trim() : ""
    if (!emoji || /\s/.test(emoji)) return text(response, 400, "Pick one emoji.")
    if (!chatMessages.some((m) => m.id === id)) return text(response, 404, "No such message.")
    return json(response, 200, toggleReaction(id, emoji, login))
  }
  if (request.method === "POST" && pathname === "/api/chat") {
    const payload = await readJson<unknown>(request)
    if (typeof payload !== "object" || payload === null || !("text" in payload)
      || typeof payload.text !== "string" || !payload.text.trim()) {
      return text(response, 400, "Enter a message.")
    }
    const message = chat(login, me.display_name, payload.text.trim(), 0)
    if (message.to_bot) {
      botRuns += 1
      setTimeout(() => {
        chat(null, "T3 Code", "This is a simulated reply from the fake coordinator.", 0)
        botRuns -= 1
      }, 4_000)
    }
    return json(response, 201, message)
  }
  if (request.method === "GET" && pathname === "/api/hosts") return json(response, 200, hostsWithRecent())

  // Blobs API
  if (request.method === "POST" && pathname === "/api/blobs/missing") {
    const body = await readJson<BlobList>(request)
    if (!body || !Array.isArray(body.hashes)) return text(response, 400, "expected hashes array")
    const missing = body.hashes.filter((h) => typeof h === "string" && !blobs.has(h))
    return json(response, 200, { hashes: missing } satisfies BlobList)
  }

  const blobRoute = /^\/api\/blobs\/([a-f0-9]{64})$/.exec(pathname)
  if (blobRoute) {
    const hash = blobRoute[1]
    if (request.method === "PUT") {
      const bytes = await readBodyBuffer(request, MAX_BLOB_BYTES)
      if (!bytes) return text(response, 413, "blob too large")
      if (uploadDelayMs > 0) await new Promise((resolve) => setTimeout(resolve, uploadDelayMs))
      const actual = sha256Hex(bytes)
      if (actual !== hash) return text(response, 400, `blob bytes hash to ${actual}, expected ${hash}`)
      const { created } = storeBlob(bytes)
      response.writeHead(created ? 201 : 200).end()
      return
    }
    if (request.method === "GET") {
      const entry = blobs.get(hash)
      if (!entry) return text(response, 404, "blob not found")
      const name = searchParams.get("name")
      const inlineParam = searchParams.get("inline")
      const inline = inlineParam === "1" || inlineParam === "true"
      const headers: Record<string, string | number> = {
        "Content-Type": name ? contentTypeForExtension(name) : entry.contentType,
        "Content-Length": entry.bytes.length,
        "Cache-Control": "public, max-age=31536000, immutable",
      }
      if (name && !inline) {
        const safeName = name.replace(/["\\\r\n]/g, "_")
        headers["Content-Disposition"] = `attachment; filename="${safeName}"`
      }
      response.writeHead(200, headers)
      response.end(entry.bytes)
      return
    }
  }

  // Jobs API
  if (request.method === "GET" && pathname === "/api/jobs") {
    return json(response, 200, listJobs())
  }

  if (request.method === "POST" && pathname === "/api/jobs") {
    const body = await readJson<CreateJob>(request)
    if (!body || typeof body.name !== "string" || !body.spec || !Array.isArray(body.inputs)) {
      return text(response, 400, "invalid CreateJob payload")
    }
    const name = body.name.trim()
    if (!name) return text(response, 400, "job name cannot be empty")
    for (const input of body.inputs) {
      if (!isSafeRelPath(input.rel_path)) return text(response, 400, `unsafe rel_path: ${input.rel_path}`)
      if (!blobs.has(input.hash)) return text(response, 400, `input blob is missing: ${input.hash}`)
    }

    const tasksPerGpu = body.tasks_per_gpu ?? 1
    if (!Number.isInteger(tasksPerGpu) || tasksPerGpu < 1 || tasksPerGpu > 8) {
      return text(response, 400, "tasks_per_gpu must be between 1 and 8")
    }
    const jobId = randomUUID()
    const seed = jobSeedCounter++
    const taskIds: TaskId[] = []
    let framesTotal = 0

    const pushTask = (
      index: number,
      payload: Task["payload"],
      failOnce = false,
      maxAttempts = 3,
      forcedTaskId?: TaskId,
    ) => {
      const taskId = forcedTaskId ?? randomUUID()
      taskIds.push(taskId)
      tasks.set(taskId, {
        task: {
          id: taskId,
          job_id: jobId,
          index,
          payload,
          status: "queued",
          attempt: 0,
          max_attempts: maxAttempts,
          host: null,
          gpu_index: null,
          frames_done: 0,
          frame_progress: null,
          failed_on: [],
          error: null,
          started_at: null,
          finished_at: null,
          endpoint_url: null,
          reclaim_deadline_at: null,
        },
        logs: [],
        failOnce,
        pendingArtifacts: [],
        jobSeed: seed,
      })
    }

    const spec = body.spec
    switch (spec.engine) {
      case "blender": {
        if (spec.scene === "MissingScene") {
          return text(response, 400, "scene 'MissingScene' does not exist in blend file")
        }
        const parsedFrames = parseFrames(spec.frames)
        if (!parsedFrames.ok) return text(response, 400, parsedFrames.error)
        if (!Number.isInteger(spec.chunk_size) || spec.chunk_size < 1) {
          return text(response, 400, "chunk_size must be a positive integer")
        }
        if (!isSafeRelPath(spec.blend_file)) return text(response, 400, "unsafe blend_file path")
        if (!body.inputs.some((i) => i.rel_path === spec.blend_file)) {
          return text(response, 400, `blend_file '${spec.blend_file}' is not among the job's inputs`)
        }
        if (spec.python_script && !body.inputs.some((i) => i.rel_path === spec.python_script)) {
          return text(response, 400, `python_script '${spec.python_script}' is not among the job's inputs`)
        }
        if (spec.video_fps != null && (!Number.isInteger(spec.video_fps) || spec.video_fps < 1 || spec.video_fps > 240)) {
          return text(response, 400, "video_fps must be between 1 and 240")
        }
        if (spec.video_crf != null && (!Number.isInteger(spec.video_crf) || spec.video_crf < 0 || spec.video_crf > 51)) {
          return text(response, 400, "video_crf must be between 0 and 51")
        }
        framesTotal = parsedFrames.count
        const chunks = chunkFrames(parsedFrames.frames, spec.chunk_size)
        const matchingHosts = Array.from(states.values()).filter(
          ({ view: { host } }) => host.status !== "offline" && host.status !== "paused" && hostMatchesWorkload(host, { engine: "blender" }),
        ).length
        chunks.forEach((frameChunk, index) => {
          pushTask(
            index,
            {
              engine: "blender",
              blend_file: spec.blend_file,
              scene: spec.scene,
              frames: frameChunk,
              format: spec.format,
              device: spec.device,
              render_engine: spec.render_engine ?? null,
              samples: spec.samples ?? null,
              resolution: spec.resolution ?? null,
              python_script: spec.python_script ?? null,
            },
            index === 1 && chunks.length >= 2 && matchingHosts >= 2 && body.target_hosts.length !== 1,
          )
        })
        break
      }

      case "command":
      case "powershell": {
        if (!spec.script.trim()) return text(response, 400, "script cannot be empty")
        const count = Math.trunc(spec.tasks || 1)
        if (count < 1 || count > 1000) return text(response, 400, "tasks must be between 1 and 1000")
        for (let i = 0; i < count; i += 1) {
          pushTask(i, {
            engine: spec.engine,
            script: spec.script,
            env: spec.env ?? [],
            task_index: i,
            task_count: count,
            whole_host: Boolean(spec.whole_host),
          })
        }
        break
      }

      case "container": {
        if (!spec.image.trim() || /\s/.test(spec.image)) return text(response, 400, "invalid container image")
        const count = Math.trunc(spec.tasks || 1)
        if (count < 1 || count > 1000) return text(response, 400, "tasks must be between 1 and 1000")
        for (let i = 0; i < count; i += 1) {
          pushTask(i, {
            engine: "container",
            image: spec.image,
            command: spec.command ?? [],
            env: spec.env ?? [],
            task_index: i,
            task_count: count,
            use_gpu: Boolean(spec.use_gpu),
            whole_host: Boolean(spec.whole_host),
          })
        }
        break
      }

      case "unreal": {
        if (!spec.project_file.trim()) return text(response, 400, "project_file cannot be empty")
        const parsedFrames = parseFrames(spec.frames)
        if (!parsedFrames.ok) return text(response, 400, parsedFrames.error)
        if (!Number.isInteger(spec.chunk_size) || spec.chunk_size < 1) {
          return text(response, 400, "chunk_size must be a positive integer")
        }
        if (spec.video_fps != null && (!Number.isInteger(spec.video_fps) || spec.video_fps < 1 || spec.video_fps > 240)) {
          return text(response, 400, "video_fps must be between 1 and 240")
        }
        if (spec.video_crf != null && (!Number.isInteger(spec.video_crf) || spec.video_crf < 0 || spec.video_crf > 51)) {
          return text(response, 400, "video_crf must be between 0 and 51")
        }
        framesTotal = parsedFrames.count
        const chunks = chunkFrames(parsedFrames.frames, spec.chunk_size)
        chunks.forEach((frameChunk, index) => {
          pushTask(index, {
            engine: "unreal",
            project_file: spec.project_file,
            map: spec.map,
            sequence: spec.sequence,
            config: spec.config,
            engine_version: spec.engine_version ?? null,
            frames: frameChunk,
          })
        })
        break
      }

      case "unity": {
        if (!spec.execute_method.trim()) return text(response, 400, "execute_method cannot be empty")
        const count = spec.task_count ?? 1
        if (!Number.isInteger(count) || count < 1 || count > 256) {
          return text(response, 400, "task_count must be between 1 and 256")
        }
        for (let index = 0; index < count; index++) {
          pushTask(index, {
            task_index: index,
            task_count: count,
            engine: "unity",
            project_dir: spec.project_dir || ".",
            execute_method: spec.execute_method,
            build_target: spec.build_target ?? null,
            engine_version: spec.engine_version ?? null,
            extra_args: spec.extra_args ?? [],
            no_graphics: Boolean(spec.no_graphics),
          })
        }
        break
      }

      case "session": {
        if (!spec.image.trim() || /\s/.test(spec.image)) return text(response, 400, "invalid session image")
        if (!Number.isInteger(spec.port) || spec.port < 1 || spec.port > 65535) {
          return text(response, 400, "port must be between 1 and 65535")
        }
        const replicas = spec.replicas ?? 1
        if (!Number.isInteger(replicas) || replicas < 1 || replicas > 64) {
          return text(response, 400, "replicas must be between 1 and 64")
        }
        if (replicas > 1 && spec.runtime !== "vllm" && spec.runtime !== "custom") {
          return text(response, 400, "replicas above 1 need a stateless vllm or custom session")
        }
        const authToken = randomBytes(32).toString("hex")
        for (let i = 0; i < replicas; i += 1) {
          const taskId = randomUUID()
          pushTask(
            i,
            {
              engine: "session",
              runtime: spec.runtime,
              image: spec.image,
              command: spec.command ?? [],
              env: spec.env ?? [],
              port: spec.port,
              persist_workspace: Boolean(spec.persist_workspace),
              owner: me.login,
              base_path: `/sessions/${taskId}`,
              auth_token: authToken,
              use_gpu: Boolean(spec.use_gpu),
              whole_host: Boolean(spec.whole_host),
            },
            false,
            1,
            taskId,
          )
        }
        break
      }

      case "distributed": {
        if (!spec.image.trim() || /\s/.test(spec.image)) return text(response, 400, "invalid distributed image")
        if (!Number.isInteger(spec.nodes) || spec.nodes < 1 || spec.nodes > 64) {
          return text(response, 400, "nodes must be between 1 and 64")
        }
        if (!Number.isInteger(spec.master_port) || spec.master_port < 1 || spec.master_port > 65535) {
          return text(response, 400, "master_port must be between 1 and 65535")
        }
        for (let i = 0; i < spec.nodes; i += 1) {
          pushTask(
            i,
            {
              engine: "distributed",
              image: spec.image,
              command: spec.command ?? [],
              env: spec.env ?? [],
              node_rank: i,
              world_size: spec.nodes,
              master_addr: "",
              master_port: spec.master_port,
              use_gpu: Boolean(spec.use_gpu),
              whole_host: Boolean(spec.whole_host),
            },
            false,
            1,
          )
        }
        break
      }

      default:
        return text(response, 400, "unsupported engine")
    }

    const job: Job = {
      tasks_per_gpu: tasksPerGpu,
      id: jobId,
      name,
      submitter: me.login,
      spec: body.spec,
      target_hosts: Array.isArray(body.target_hosts) ? body.target_hosts : [],
      status: "queued",
      tasks_total: taskIds.length,
      tasks_succeeded: 0,
      frames_total: framesTotal,
      frames_done: 0,
      error: null,
      created_at: Date.now(),
      finished_at: null,
    }
    jobs.set(jobId, { job, taskIds, artifacts: [], seed })

    broadcast({ type: "job_upserted", job })
    for (const id of taskIds) broadcast({ type: "task_upserted", task: tasks.get(id)!.task })
    scheduleTasks()
    return json(response, 201, job)
  }

  const jobActionRoute = /^\/api\/jobs\/([^/]+)(?:\/(cancel|outputs\.zip))?$/.exec(pathname)
  if (jobActionRoute) {
    const [, id, action] = jobActionRoute
    const simJob = jobs.get(id)
    if (!simJob) return text(response, 404, "job not found")

    if (request.method === "GET" && !action) {
      const detail: JobDetail = {
        job: simJob.job,
        tasks: simJob.taskIds.map((tid) => tasks.get(tid)!.task),
        artifacts: simJob.artifacts,
      }
      return json(response, 200, detail)
    }

    if (request.method === "POST" && action === "cancel") {
      if (simJob.job.submitter !== me.login) return text(response, 403, "only the submitter can cancel this job")
      if (simJob.job.status !== "queued" && simJob.job.status !== "running") {
        return text(response, 409, "job already ended")
      }
      simJob.job.status = "cancelled"
      simJob.job.finished_at = Date.now()
      const touchedHosts = new Set<HostId>()
      for (const tid of simJob.taskIds) {
        const simTask = tasks.get(tid)!
        if (!isTerminalTask(simTask.task.status)) {
          if (simTask.task.host) touchedHosts.add(simTask.task.host)
          simTask.task.status = "cancelled"
          simTask.task.frame_progress = null
          simTask.task.endpoint_url = null
          simTask.task.reclaim_deadline_at = null
          simTask.task.finished_at = Date.now()
          appendTaskLog(simTask, ["render | Cancelled by submitter"])
          broadcast({ type: "task_upserted", task: simTask.task })
        }
      }
      for (const hid of touchedHosts) refreshHostBusyStatus(hid)
      broadcast({ type: "job_upserted", job: simJob.job })
      scheduleTasks()
      response.writeHead(202).end()
      return
    }

    if (request.method === "GET" && action === "outputs.zip") {
      const entries = simJob.artifacts
        .map((a) => {
          const blob = blobs.get(a.hash)
          return blob ? { name: a.rel_path, data: blob.bytes } : null
        })
        .filter((e): e is { name: string; data: Buffer } => e !== null)
      const zip = makeZip(entries)
      const safeName = simJob.job.name.replace(/[^a-zA-Z0-9._-]+/g, "_")
      response.writeHead(200, {
        "Content-Type": "application/zip",
        "Content-Length": zip.length,
        "Content-Disposition": `attachment; filename="${safeName}-outputs.zip"`,
      })
      response.end(zip)
      return
    }
  }

  const taskLogRoute = /^\/api\/tasks\/([^/]+)\/log$/.exec(pathname)
  if (taskLogRoute && request.method === "GET") {
    const simTask = tasks.get(taskLogRoute[1])
    if (!simTask) return text(response, 404, "task not found")
    return text(response, 200, simTask.logs.join("\n"))
  }

  // Like the real coordinator, the agent answers in plain text: succeed for paths that name the engine.
  const enginesRoute = /^\/api\/hosts\/([^/]+)\/engines$/.exec(pathname)
  if (enginesRoute && (request.method === "POST" || request.method === "DELETE")) {
    const state = states.get(enginesRoute[1])
    if (!state) return text(response, 404, "This host no longer exists.")
    const { host } = state.view
    if (host.owner !== me.login) return text(response, 403, "Only the host's owner can change its engines.")
    if (host.status === "offline") return text(response, 409, "The host is offline.")
    const engines = host.spec.engines
    if (request.method === "DELETE") {
      const target = searchParams.get("path") ?? ""
      const index = engines.findIndex((e) => e.path === target && e.source === "custom")
      if (index < 0) return text(response, 400, "No engine was added from the dashboard at this path.")
      engines.splice(index, 1)
      broadcast({ type: "host_upserted", host })
      response.writeHead(204).end()
      return
    }
    const body = await readJson<{ engine?: EngineInstall["engine"]; path?: string }>(request)
    const engine = body?.engine
    const enginePath = body?.path?.trim() ?? ""
    if (!engine || !["blender", "unreal", "unity"].includes(engine)) return text(response, 400, "Expected an engine")
    // The real agent's Blender probe takes a moment.
    await new Promise((resolve) => setTimeout(resolve, 600))
    if (!enginePath.toLowerCase().includes(engine)) {
      return text(response, 400, engine === "blender"
        ? "That file didn't answer --version like Blender does."
        : `That file is not the ${engine === "unity" ? "Unity" : "Unreal Engine"} editor.`)
    }
    if (engines.some((e) => e.path === enginePath && e.source !== "custom")) {
      return text(response, 400, "That install was found automatically.")
    }
    const install: EngineInstall = {
      engine,
      version: /(\d+\.\d+(?:\.\d+)?(?:[abfp]\d+)?)/.exec(enginePath)?.[1] ?? "unknown",
      path: enginePath,
      source: "custom",
    }
    host.spec.engines = [...engines.filter((e) => e.path !== enginePath), install]
    broadcast({ type: "host_upserted", host })
    return json(response, 200, install)
  }

  if (pathname === "/api/services") {
    if (request.method === "GET") return json(response, 200, listServices())
    if (request.method === "POST") {
      const body = await readJson<CreateService>(request)
      if (!body?.name?.trim() || !body.spec?.image?.trim()) return text(response, 400, "name and image are required")
      const host = states.get(body.host)?.view.host
      if (!host) return text(response, 400, "unknown host")
      if (!host.spec.capabilities.docker) return text(response, 400, `${host.spec.hostname} has no Docker`)
      const now = Date.now()
      const service: Service = {
        id: randomUUID(),
        name: body.name.trim(),
        owner: me.login,
        host: body.host,
        spec: body.spec,
        running: true,
        revision: 1,
        created_at: now,
        updated_at: now,
        state: "starting",
        restart_count: 0,
        exit_code: null,
        started_at: null,
        error: null,
      }
      putService(service)
      setTimeout(() => {
        const current = services.get(service.id)
        if (current?.revision === 1) putService({ ...current, state: "running", started_at: Date.now() })
      }, 2 * second)
      return json(response, 201, serviceView(service))
    }
  }
  const serviceRoute = /^\/api\/services\/([^/]+)(?:\/(start|stop|restart|logs))?$/.exec(pathname)
  if (serviceRoute) {
    const [, id, action] = serviceRoute
    const service = services.get(id)
    if (!service) return text(response, 404, "")
    if (request.method === "GET" && !action) return json(response, 200, serviceView(service))
    if (request.method === "GET" && action === "logs") {
      const view = serviceView(service)
      if (view.state === "host_offline") return text(response, 409, "The service's host is offline.")
      return text(response, 200, `${serviceLog(view).join("\n")}\n`)
    }
    if (request.method === "DELETE" && !action) {
      services.delete(id)
      broadcast({ type: "service_removed", id })
      response.writeHead(204).end()
      return
    }
    if (request.method === "PUT" && !action) {
      const body = await readJson<CreateService>(request)
      if (!body?.name?.trim() || !body.spec?.image?.trim()) return text(response, 400, "name and image are required")
      const next: Service = {
        ...service,
        name: body.name.trim(),
        host: body.host,
        spec: body.spec,
        running: true,
        revision: service.revision + 1,
        updated_at: Date.now(),
        state: "running",
        restart_count: 0,
        exit_code: null,
        started_at: Date.now(),
        error: null,
      }
      putService(next)
      return json(response, 200, serviceView(next))
    }
    if (request.method === "POST" && action && action !== "logs") {
      const now = Date.now()
      const next: Service =
        action === "stop" ? { ...service, running: false, updated_at: now, state: "stopped", exit_code: 143 }
        : action === "start" ? { ...service, running: true, updated_at: now, state: "running", started_at: now }
        : { ...service, running: true, revision: service.revision + 1, updated_at: now, state: "running", restart_count: 0, exit_code: null, started_at: now, error: null }
      putService(next)
      return json(response, 200, serviceView(next))
    }
  }

  // Hosts API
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
  tickJobs()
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
  console.log(`Fake coordinator listening on ${address} (${states.size} hosts, ${jobs.size} jobs, ${me.login})`)
})
