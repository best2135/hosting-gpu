import assert from "node:assert/strict"
import { test } from "node:test"
import type { Host } from "../src/gen/Host.ts"
import type { Job } from "../src/gen/Job.ts"
import type { JobSpec } from "../src/gen/JobSpec.ts"
import type { Task } from "../src/gen/Task.ts"
import {
  isPreviewableImage,
  isPreviewableText,
  isPreviewableVideo,
} from "../src/lib/frames.ts"
import {
  compareCudaVersion,
  hostCapabilityPills,
  hostMatchesWorkload,
  jobProgress,
  jobSpecDetailParts,
  jobSpecSummaryParts,
  parseShellArgs,
  taskPayloadLabel,
  taskProgressPct,
} from "../src/lib/workloads.ts"
import { host as baseHost } from "./fixtures.ts"

const GiB = 1024 ** 3

function makeHost(overrides: Partial<Host["spec"]>): Host {
  const h = baseHost("h1")
  return {
    ...h,
    spec: {
      ...h.spec,
      ...overrides,
    },
  }
}

test("compareCudaVersion performs semantic major.minor comparison", () => {
  assert.equal(compareCudaVersion("12.6", "12.0"), true)
  assert.equal(compareCudaVersion("12.0", "12.0"), true)
  assert.equal(compareCudaVersion("11.8", "12.0"), false)
  assert.equal(compareCudaVersion("12.2", "12.10"), false)
  assert.equal(compareCudaVersion("12.10", "12.2"), true)
  assert.equal(compareCudaVersion(null, "12.0"), false)
})

test("hostMatchesWorkload matches engines, Docker GPU, VRAM, CUDA, whole_host, and CPU fallback", () => {
  const linuxGpuHost = makeHost({
    gpus: [
      { index: 0, uuid: "g0", name: "RTX 4090", vendor: "nvidia", vram_bytes: 24 * GiB, driver_version: "560", cuda_version: "12.6", power_limit_w: 450 },
      { index: 1, uuid: "g1", name: "RTX 3080", vendor: "nvidia", vram_bytes: 10 * GiB, driver_version: "560", cuda_version: "12.6", power_limit_w: 320 },
    ],
    engines: [
      { engine: "blender", version: "4.5.1", path: "/opt/blender" },
      { engine: "unreal", version: "5.5.4", path: "/opt/ue5" },
    ],
    capabilities: { docker: true, docker_gpu: true, ffmpeg: true, python: "3.12.3", tailscale_ip: null },
  })

  const cpuOnlyHost = makeHost({
    gpus: [],
    engines: [{ engine: "unity", version: "6000.0.42f1", path: "/opt/unity" }],
    capabilities: { docker: true, docker_gpu: false, ffmpeg: false, python: "3.11.8", tailscale_ip: null },
  })

  assert.equal(hostMatchesWorkload(linuxGpuHost, { engine: "blender" }), true)
  assert.equal(hostMatchesWorkload(cpuOnlyHost, { engine: "blender" }), false)

  assert.equal(hostMatchesWorkload(linuxGpuHost, { engine: "unreal", engineVersion: "5.5" }), true)
  assert.equal(hostMatchesWorkload(linuxGpuHost, { engine: "unreal", engineVersion: "5.4" }), false)

  assert.equal(hostMatchesWorkload(cpuOnlyHost, { engine: "unity", engineVersion: "6000.0" }), true)
  assert.equal(hostMatchesWorkload(cpuOnlyHost, { engine: "unity", engineVersion: "2022.3" }), false)

  // Container GPU requires docker_gpu + GPU meeting VRAM/CUDA
  assert.equal(
    hostMatchesWorkload(linuxGpuHost, { engine: "container", useGpu: true, minVramBytes: 16 * GiB, minCuda: "12.0", wholeHost: false }),
    true,
  )
  // whole_host requires ALL GPUs on the host to meet VRAM constraint (GPU 1 only has 10 GiB)
  assert.equal(
    hostMatchesWorkload(linuxGpuHost, { engine: "container", useGpu: true, minVramBytes: 16 * GiB, minCuda: "12.0", wholeHost: true }),
    false,
  )
  assert.equal(
    hostMatchesWorkload(linuxGpuHost, { engine: "container", useGpu: true, minVramBytes: 8 * GiB, minCuda: "12.0", wholeHost: true }),
    true,
  )

  // CPU-only container & command fallback match 0-GPU hosts
  assert.equal(
    hostMatchesWorkload(cpuOnlyHost, { engine: "container", useGpu: true, minVramBytes: 0, minCuda: null, wholeHost: false }),
    false,
  )
  assert.equal(
    hostMatchesWorkload(cpuOnlyHost, { engine: "container", useGpu: false, minVramBytes: 0, minCuda: null, wholeHost: false }),
    true,
  )
  assert.equal(
    hostMatchesWorkload(cpuOnlyHost, { engine: "command", minVramBytes: 0, minCuda: null, wholeHost: false }),
    true,
  )
  assert.equal(
    hostMatchesWorkload(cpuOnlyHost, { engine: "command", minVramBytes: 4 * GiB, minCuda: null, wholeHost: false }),
    false,
  )
})

test("jobProgress handles 0-frame jobs using tasks_succeeded and running frame_progress", () => {
  const job: Job = {
    id: "j1",
    name: "Python Fan-Out",
    submitter: "me@dev",
    spec: {
      engine: "command",
      script: "echo hi",
      env: [],
      tasks: 4,
      min_vram_bytes: 0,
      min_cuda: null,
      whole_host: false,
    },
    target_hosts: [],
    status: "running",
    tasks_total: 4,
    tasks_succeeded: 1,
    frames_total: 0,
    frames_done: 0,
    error: null,
    created_at: 0,
    finished_at: null,
  }

  const runningTask: Task = {
    id: "t1",
    job_id: "j1",
    index: 1,
    payload: { engine: "command", script: "echo hi", env: [], task_index: 1, task_count: 4, whole_host: false },
    status: "running",
    attempt: 1,
    max_attempts: 3,
    host: "h1",
    gpu_index: 0,
    frames_done: 0,
    frame_progress: 0.5,
    failed_on: [],
    error: null,
    started_at: 0,
    finished_at: null,
  }

  const progress = jobProgress(job, [runningTask])
  assert.equal(progress.label, "1 / 4 tasks")
  assert.equal(progress.pct, 38) // (1 + 0.5) / 4 = 37.5% -> 38%
  assert.equal(taskPayloadLabel(runningTask.payload), "Task 2/4")
  assert.equal(taskProgressPct(runningTask), 50)
})

test("parseShellArgs splits quoted tokens cleanly", () => {
  assert.deepEqual(parseShellArgs(`python3 -c "print('hello world')" --out /outputs`), [
    "python3",
    "-c",
    "print('hello world')",
    "--out",
    "/outputs",
  ])
})

test("capability pills and media extension detection work cleanly", () => {
  const h = makeHost({
    capabilities: { docker: true, docker_gpu: true, ffmpeg: true, python: "3.12.3", tailscale_ip: null },
  })
  assert.deepEqual(
    hostCapabilityPills(h).map((p) => p.label),
    ["Docker GPU", "FFmpeg", "Python 3.12"],
  )
  assert.equal(isPreviewableImage("out/frame_00001.png"), true)
  assert.equal(isPreviewableVideo("out/output.mp4"), true)
  assert.equal(isPreviewableVideo("out/clip.webm"), true)
  assert.equal(isPreviewableText("out/metrics.json"), true)
  assert.equal(isPreviewableText("out/report.csv"), true)
  assert.equal(isPreviewableText("out/run.log"), true)
  assert.equal(isPreviewableText("out/frame.exr"), false)
})

test("jobSpecSummaryParts and jobSpecDetailParts format MP4 FPS/CRF and Unity no_graphics", () => {
  const blenderSpec: JobSpec = {
    engine: "blender",
    blend_file: "shot.blend",
    scene: null,
    frames: "1-24",
    chunk_size: 12,
    format: "PNG",
    device: "optix",
    render_engine: null,
    samples: null,
    resolution: null,
    python_script: null,
    encode_video: true,
    video_fps: 60,
    video_crf: 14,
  }
  assert.ok(jobSpecSummaryParts(blenderSpec).includes("MP4 (60 fps · CRF 14)"))
  assert.ok(jobSpecDetailParts(blenderSpec).includes("Encode MP4 (60 fps · CRF 14)"))

  const unrealSpec: JobSpec = {
    engine: "unreal",
    project_file: "Proj.uproject",
    map: "/Game/Main",
    sequence: "/Game/Seq/Shot01",
    config: "/Game/MRQ/Cfg",
    engine_version: "5.5",
    frames: "1-48",
    chunk_size: 16,
    encode_video: true,
    video_fps: null,
    video_crf: null,
  }
  assert.ok(jobSpecSummaryParts(unrealSpec).includes("MP4 (24 fps · CRF 18)"))
  assert.ok(jobSpecDetailParts(unrealSpec).includes("Encode MP4 (24 fps · CRF 18)"))

  const unityGpuSpec: Extract<JobSpec, { engine: "unity" }> = {
    engine: "unity",
    project_dir: ".",
    execute_method: "Build.Run",
    build_target: "StandaloneLinux64",
    engine_version: "6000.0",
    extra_args: [],
    no_graphics: false,
  }
  assert.equal(jobSpecSummaryParts(unityGpuSpec).includes("No graphics"), false)

  const unityNoGfxSpec: JobSpec = { ...unityGpuSpec, no_graphics: true }
  assert.ok(jobSpecSummaryParts(unityNoGfxSpec).includes("No graphics"))
  assert.ok(jobSpecDetailParts(unityNoGfxSpec).includes("No graphics (-nographics)"))
})
