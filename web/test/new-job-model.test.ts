import assert from "node:assert/strict"
import { test } from "node:test"
import {
  buildJobSpec,
  engineError,
  filesError,
  matchQueryFor,
  parseGpuConstraints,
  parseWholeNumber,
  parseWorkloadParam,
  summaryRows,
  taskCountFor,
  tasksPerGpuFor,
  videoError,
  type Drafts,
} from "../src/components/new-job/model.ts"
import {
  CONTAINER_PRESETS,
  containerFromPreset,
  DISTRIBUTED_PRESETS,
  initialDrafts,
  SESSION_PRESETS,
} from "../src/components/new-job/presets.ts"
import type { InputBlobCandidate } from "../src/lib/upload.ts"

const GiB = 1024 ** 3

function drafts(patch: (d: Drafts) => void): Drafts {
  const d = initialDrafts()
  patch(d)
  return d
}

function file(relPath: string): InputBlobCandidate {
  return { relPath, file: new File(["x"], relPath.split("/").pop() ?? relPath) }
}

test("parseWorkloadParam accepts all seven engines and rejects others", () => {
  for (const id of ["session", "container", "command", "distributed", "blender", "unreal", "unity"]) {
    assert.equal(parseWorkloadParam(id), id)
  }
  assert.equal(parseWorkloadParam("nope"), null)
  assert.equal(parseWorkloadParam(null), null)
})

test("parseWholeNumber only accepts plain digits in range", () => {
  assert.equal(parseWholeNumber(" 12 ", 1, 64), 12)
  assert.equal(parseWholeNumber("0", 1), null)
  assert.equal(parseWholeNumber("65", 1, 64), null)
  assert.equal(parseWholeNumber("1.5", 1), null)
  assert.equal(parseWholeNumber("1e3", 1), null)
  assert.equal(parseWholeNumber("", 1), null)
})

test("initial drafts keep the original defaults", () => {
  const d = initialDrafts()
  assert.equal(d.blender.frames, "1-250")
  assert.equal(d.blender.chunk, "10")
  assert.deepEqual(d.blender.video, { encode: false, fps: "24", crf: "18" })
  assert.equal(d.command.tasks, "1")
  assert.deepEqual(d.command.env, [])
  assert.equal(d.container.image, CONTAINER_PRESETS[0].image)
  assert.equal(d.container.tasks, "1")
  assert.equal(d.container.useGpu, true)
  assert.equal(d.container.gpu.minVramGb, "")
  assert.equal(d.session.image, SESSION_PRESETS[0].image)
  assert.equal(d.session.port, "8888")
  assert.equal(d.distributed.nodes, String(DISTRIBUTED_PRESETS[0].nodes))
  assert.equal(d.distributed.gpu.wholeHost, true)
  assert.equal(d.unity.buildTarget, "StandaloneLinux64")
  assert.equal(d.unity.noGraphics, false)
})

test("blender: builds every JobSpec field and validates in field order", () => {
  const d = drafts((d) => {
    d.blender = {
      ...d.blender,
      blendFile: "scenes/shot.blend",
      pythonScript: "pre.py",
      scene: " Main ",
      frames: " 1-20 ",
      chunk: "5",
      format: "OPEN_EXR",
      device: "optix",
      renderEngine: "BLENDER_EEVEE",
      samples: "64",
      resWidth: "1920",
      resHeight: "1080",
      video: { encode: true, fps: "30", crf: "0" },
    }
  })
  assert.equal(engineError("blender", d), null)
  assert.equal(taskCountFor("blender", d), 4)
  assert.deepEqual(buildJobSpec("blender", d), {
    engine: "blender",
    blend_file: "scenes/shot.blend",
    scene: "Main",
    frames: "1-20",
    chunk_size: 5,
    format: "OPEN_EXR",
    device: "optix",
    render_engine: "BLENDER_EEVEE",
    samples: 64,
    resolution: [1920, 1080],
    python_script: "pre.py",
    encode_video: true,
    video_fps: 30,
    video_crf: 0,
  })

  const defaults = drafts((d) => {
    d.blender.blendFile = "a.blend"
  })
  const spec = buildJobSpec("blender", defaults)
  assert.equal(spec.engine === "blender" && spec.render_engine, null)
  assert.equal(spec.engine === "blender" && spec.resolution, null)
  assert.equal(spec.engine === "blender" && spec.video_fps, null)

  assert.equal(engineError("blender", drafts((d) => (d.blender.chunk = "0"))), "Chunk size must be a whole number of at least 1.")
  assert.equal(
    engineError("blender", drafts((d) => Object.assign(d.blender, { blendFile: "a.blend", resWidth: "1920" }))),
    "Enter both width and height as positive integers, or leave both blank.",
  )
  assert.equal(engineError("blender", initialDrafts()), "Select a .blend file.")
  assert.equal(filesError("blender", []), "Add at least one .blend file to render.")
  assert.equal(filesError("blender", [file("a.blend")]), null)
  assert.equal(filesError("command", [file("../escape.sh")]), "Unsafe file path: ../escape.sh")
})

test("video options enforce FPS 1-240 and CRF 0-51 only when encoding", () => {
  assert.equal(videoError({ encode: false, fps: "0", crf: "99" }), null)
  assert.equal(videoError({ encode: true, fps: "240", crf: "51" }), null)
  assert.match(videoError({ encode: true, fps: "241", crf: "18" }) ?? "", /framerate/)
  assert.match(videoError({ encode: true, fps: "24", crf: "52" }) ?? "", /CRF/)
})

test("script, container, session, distributed specs carry GPU constraints and env", () => {
  const env = [
    { id: 1, key: " A ", value: "1" },
    { id: 2, key: "", value: "" },
  ]
  const gpu = { minVramGb: "12", minCuda: " 12.4 ", wholeHost: true }
  const d = drafts((d) => {
    d.command = { script: "echo hi", tasks: "3", perGpu: "1", env, gpu }
    d.container = { ...containerFromPreset(CONTAINER_PRESETS[0]), env, gpu, command: `python3 -c "print('x y')"` }
    d.session = { ...d.session, env, gpu, command: "--model m --port 8000", port: "8000", runtime: "vllm" }
    d.distributed = { ...d.distributed, env, gpu, nodes: "4", masterPort: "29501" }
  })

  assert.deepEqual(buildJobSpec("command", d), {
    engine: "command",
    script: "echo hi",
    env: [{ key: "A", value: "1" }],
    tasks: 3,
    min_vram_bytes: 12 * GiB,
    min_cuda: "12.4",
    whole_host: true,
  })
  const container = buildJobSpec("container", d)
  assert.equal(container.engine, "container")
  assert.deepEqual(container.engine === "container" && container.command, ["python3", "-c", "print('x y')"])
  assert.equal(container.engine === "container" && container.tasks, 2)
  assert.equal(container.engine === "container" && container.use_gpu, true)

  const session = buildJobSpec("session", d)
  assert.deepEqual(session.engine === "session" && [session.runtime, session.port, session.persist_workspace, session.command], [
    "vllm",
    8000,
    true,
    ["--model", "m", "--port", "8000"],
  ])
  const dist = buildJobSpec("distributed", d)
  assert.deepEqual(dist.engine === "distributed" && [dist.nodes, dist.master_port, dist.whole_host], [4, 29501, true])
  assert.equal(taskCountFor("distributed", d), 4)
  assert.equal(taskCountFor("session", d), 1)

  assert.deepEqual(matchQueryFor("container", d), {
    engine: "container",
    useGpu: true,
    minVramBytes: 12 * GiB,
    minCuda: "12.4",
    wholeHost: true,
  })
  assert.ok(summaryRows("distributed", d).some(([label, value]) => label === "Compute" && value === "All GPUs / node"))
})

test("vLLM and custom sessions run replicas behind a swarm, others run one", () => {
  const swarm = drafts((d) => (d.session = { ...d.session, runtime: "vllm", replicas: "3" }))
  const spec = buildJobSpec("session", swarm)
  assert.equal(spec.engine === "session" && spec.replicas, 3)
  assert.equal(taskCountFor("session", swarm), 3)
  assert.ok(summaryRows("session", swarm).some(([label, value]) => label === "Swarm" && value === "3 replicas behind one URL"))
  assert.equal(engineError("session", drafts((d) => (d.session = { ...d.session, runtime: "custom", replicas: "65" }))), "Replicas must be 1–64.")

  const notebook = drafts((d) => (d.session = { ...d.session, runtime: "jupyter", replicas: "3" }))
  const single = buildJobSpec("session", notebook)
  assert.equal(single.engine === "session" && single.replicas, 1)
  assert.equal(taskCountFor("session", notebook), 1)
  assert.equal(engineError("session", drafts((d) => (d.session = { ...d.session, runtime: "jupyter", replicas: "x" }))), null)
})

test("GPU engine validation messages are preserved", () => {
  assert.equal(engineError("command", drafts((d) => (d.command.script = "  "))), "Enter a shell script to execute.")
  assert.equal(engineError("command", drafts((d) => (d.command.tasks = "1001"))), "Tasks must be a whole number between 1 and 1000.")
  assert.equal(engineError("container", drafts((d) => (d.container.image = "bad image"))), "Enter a valid Docker image name (no spaces).")
  assert.equal(engineError("container", drafts((d) => (d.container.gpu.minVramGb = "-1"))), "Min VRAM must be 0 or greater.")
  assert.equal(engineError("session", drafts((d) => (d.session.gpu.minCuda = "abc"))), "Min CUDA must look like 12.0 or 12.6.")
  assert.equal(
    engineError("session", drafts((d) => (d.session.port = "70000"))),
    "Container port must be a whole number between 1 and 65535.",
  )
  assert.equal(engineError("distributed", drafts((d) => (d.distributed.nodes = "65"))), "Node count must be a whole number between 1 and 64.")
  assert.equal(
    engineError("distributed", drafts((d) => (d.distributed.masterPort = "0"))),
    "Master port must be a whole number between 1 and 65535.",
  )
  assert.equal(
    engineError("command", drafts((d) => (d.command.env = [{ id: 1, key: "A=B", value: "" }]))),
    "Environment variable keys must be non-empty and cannot contain '='.",
  )
  assert.deepEqual(parseGpuConstraints({ minVramGb: "abc", minCuda: "", wholeHost: false }), {
    vramValid: false,
    cudaValid: true,
    minVramBytes: 0,
    minCuda: null,
  })
  // A malformed CUDA floor never reaches host matching.
  const query = matchQueryFor("command", drafts((d) => (d.command.gpu.minCuda = "x")))
  assert.equal(query.engine === "command" && query.minCuda, null)
})

test("unreal and unity specs and validation", () => {
  const d = drafts((d) => {
    d.unreal = { ...d.unreal, projectFile: " P/P.uproject ", version: "5.5", video: { encode: true, fps: "60", crf: "23" } }
    d.unity = { ...d.unity, projectDir: "Game", extraArgs: "-buildVersion '1 2'", version: "6000", noGraphics: true }
  })
  assert.deepEqual(buildJobSpec("unreal", d), {
    engine: "unreal",
    project_file: "P/P.uproject",
    map: "/Game/Maps/MainLevel",
    sequence: "/Game/Cinematics/Shot01",
    config: "/Game/Cinematics/MRQ_HighQuality",
    engine_version: "5.5",
    frames: "1-120",
    chunk_size: 10,
    encode_video: true,
    video_fps: 60,
    video_crf: 23,
  })
  assert.equal(taskCountFor("unreal", d), 12)
  assert.deepEqual(buildJobSpec("unity", d), {
    engine: "unity",
    task_count: 1,
    project_dir: "Game",
    execute_method: "BuildScript.PerformBuild",
    build_target: "StandaloneLinux64",
    engine_version: "6000",
    extra_args: ["-buildVersion", "1 2"],
    no_graphics: true,
  })
  assert.deepEqual(matchQueryFor("unity", d), { engine: "unity", engineVersion: "6000", noGraphics: true })
  assert.equal(engineError("unreal", initialDrafts()), "Enter the .uproject path.")
  assert.equal(engineError("unity", drafts((d) => (d.unity.projectDir = "../x"))), "Project dir must be '.' or a safe relative path.")
  assert.equal(engineError("unity", drafts((d) => (d.unity.executeMethod = ""))), "Enter an -executeMethod (e.g. BuildScript.PerformBuild).")
})

test("unity jobs shard into tasks that can share a GPU", () => {
  const d = drafts((d) => {
    d.unity = { ...d.unity, executeMethod: "ScreenshotCapture.Run", tasks: "6", perGpu: "3" }
  })
  assert.equal(engineError("unity", d), null)
  assert.equal(taskCountFor("unity", d), 6)
  assert.equal(tasksPerGpuFor("unity", d), 3)
  const spec = buildJobSpec("unity", d)
  assert.equal(spec.engine === "unity" && spec.task_count, 6)
  assert.deepEqual(summaryRows("unity", d).at(-1), ["Sharing", "Up to 3 tasks per GPU"])

  d.unity.perGpu = "9"
  assert.equal(engineError("unity", d), "Tasks per GPU must be 1–8.")
  d.unity = { ...d.unity, perGpu: "1", tasks: "257" }
  assert.equal(engineError("unity", d), "Parallel tasks must be 1–256.")
  assert.equal(tasksPerGpuFor("blender", d), 1)
})

test("whole-host jobs never ask to share a GPU", () => {
  const d = drafts((d) => {
    d.container = { ...d.container, perGpu: "4", gpu: { ...d.container.gpu, wholeHost: true } }
  })
  assert.equal(tasksPerGpuFor("container", d), 1)
  assert.equal(summaryRows("container", d).some(([label]) => label === "Sharing"), false)
  d.container.perGpu = "99"
  assert.equal(engineError("container", d), null)
})
