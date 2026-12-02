import type { Host } from "@/gen/Host"
import type { Telemetry } from "@/gen/Telemetry"
import type { HostEntry } from "@/lib/hosts-store"

const GiB = 1024 ** 3

const sampleSample: Telemetry = {
  at: 0,
  cpu_util_pct: 20,
  ram_used_bytes: 18 * GiB,
  disk_free_bytes: 800 * GiB,
  net_rx_bytes_per_s: 0,
  net_tx_bytes_per_s: 0,
  gpus: [{ index: 0, util_pct: 40, vram_used_bytes: 8 * GiB, temp_c: 55, power_w: 180, sm_clock_mhz: 2400, mem_clock_mhz: 10500, fan_pct: 40 }],
}

export const sampleHost: Host = {
  id: "00000000-0000-0000-0000-000000000000",
  owner: "friend@github",
  status: "idle",
  last_seen: 0,
  spec: {
    hostname: "render-box-01",
    os: "Ubuntu 24.04 LTS",
    kernel: "6.8.0-45-generic",
    agent_version: "0.1.0",
    cpu: { model: "AMD Ryzen 9 7950X 16-Core Processor", physical_cores: 16, threads: 32, max_mhz: 5700 },
    ram_bytes: 64 * GiB,
    disks: [{ mount: "/", total_bytes: 2000 * GiB }],
    gpus: [
      {
        index: 0,
        uuid: "GPU-00000000-0000-0000-0000-000000000000",
        name: "NVIDIA GeForce RTX 4090",
        vendor: "nvidia",
        vram_bytes: 24 * GiB,
        driver_version: "560.35.03",
        cuda_version: "12.6",
        power_limit_w: 450,
      },
    ],
    engines: [{ engine: "blender", version: "4.2.3", path: "/opt/blender/blender" }],
  },
}

export const sampleEntry: HostEntry = {
  host: sampleHost,
  ring: Array.from({ length: 120 }, (_, i) => ({ ...sampleSample, at: i * 1000 })),
  heardAt: 0,
}

export const sampleEntries: HostEntry[] = Array.from({ length: 6 }, (_, i) => ({
  ...sampleEntry,
  host: { ...sampleHost, id: `sample-${i}` },
}))
