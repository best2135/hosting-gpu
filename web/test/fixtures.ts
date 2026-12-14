import type { Host } from "../src/gen/Host.ts"
import type { Telemetry } from "../src/gen/Telemetry.ts"

export function host(id: string, status: Host["status"] = "idle"): Host {
  return {
    id,
    owner: "me@dev",
    status,
    last_seen: 0,
    update: "unknown",
    spec: {
      hostname: id,
      os: "Linux",
      kernel: "6.0",
      agent_version: "0.1.0",
      build: null,
      cpu: { model: "CPU", physical_cores: 8, threads: 16, max_mhz: 5000 },
      ram_bytes: 0,
      disks: [],
      gpus: [],
      engines: [],
      capabilities: {
        docker: false,
        docker_gpu: false,
        ffmpeg: false,
        python: null,
        tailscale_ip: null,
        shell: true,
        powershell: false,
      },
    },
  }
}

export function sample(at: number): Telemetry {
  return { at, cpu_util_pct: 0, ram_used_bytes: 0, disk_free_bytes: 0, net_rx_bytes_per_s: 0, net_tx_bytes_per_s: 0, gpus: [] }
}
