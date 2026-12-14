import type { Host } from "@/gen/Host"
import type { Job } from "@/gen/Job"
import type { JobDetail } from "@/gen/JobDetail"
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
    update: "unknown",
  spec: {
    hostname: "render-box-01",
    os: "Ubuntu 24.04 LTS",
    kernel: "6.8.0-45-generic",
    agent_version: "0.1.0",
      build: null,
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
    engines: [{ engine: "blender", version: "4.2.3", path: "/opt/blender/blender", source: "detected" }],
    capabilities: {
      docker: true,
      docker_gpu: true,
      ffmpeg: true,
      python: "3.12.3",
      tailscale_ip: "100.64.0.10",
      shell: true,
      powershell: false,
    },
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

export const sampleJob: Job = {
  tasks_per_gpu: 1,
  id: "00000000-0000-0000-0000-000000000100",
  name: "kitchen_interior.blend",
  submitter: "friend@github",
  spec: {
    engine: "blender",
    blend_file: "kitchen_interior.blend",
    scene: "MainCamera",
    frames: "1-120",
    chunk_size: 10,
    format: "PNG",
    device: "auto",
    render_engine: null,
    samples: null,
    resolution: null,
    python_script: null,
    encode_video: false,
    video_fps: null,
    video_crf: null,
  },
  target_hosts: [],
  status: "running",
  tasks_total: 12,
  tasks_succeeded: 5,
  frames_total: 120,
  frames_done: 58,
  error: null,
  created_at: 0,
  finished_at: null,
}

export const sampleJobs: Job[] = Array.from({ length: 4 }, (_, i) => ({
  ...sampleJob,
  id: `sample-job-${i}`,
  status: i === 0 ? "running" : i === 1 ? "succeeded" : "queued",
}))

export const sampleJobDetail: JobDetail = {
  job: sampleJob,
  tasks: Array.from({ length: 4 }, (_, index) => ({
    id: `sample-task-${index}`,
    job_id: sampleJob.id,
    index,
    payload: {
      engine: "blender",
      blend_file: "kitchen_interior.blend",
      scene: "MainCamera",
      frames: [index * 10 + 1, index * 10 + 2, index * 10 + 3, index * 10 + 4],
      format: "PNG",
      device: "auto",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
    },
    status: index === 0 ? "succeeded" : index === 1 ? "running" : "queued",
    attempt: index <= 1 ? 1 : 0,
    max_attempts: 3,
    host: index <= 1 ? sampleHost.id : null,
    gpu_index: index <= 1 ? 0 : null,
    frames_done: index === 0 ? 4 : index === 1 ? 2 : 0,
    frame_progress: index === 1 ? 0.5 : null,
    failed_on: [],
    error: null,
    started_at: index <= 1 ? 0 : null,
    finished_at: index === 0 ? 0 : null,
    endpoint_url: null,
    reclaim_deadline_at: null,
  })),
  artifacts: [],
}
