import assert from "node:assert/strict"
import { test } from "node:test"
import type { CreateJob } from "../src/gen/CreateJob.ts"
import type { Job } from "../src/gen/Job.ts"
import { hashBlobChunked } from "../src/lib/hash-file.ts"
import { JobSubmitError, submitBlendJob, submitJob, type UploadProgress } from "../src/lib/upload.ts"

function makeFakeFile(content: string, name = "scene.blend"): Blob & { name: string } {
  const blob = new Blob([content], { type: "application/octet-stream" })
  return Object.assign(blob, { name })
}

function makeCreatedJob(body: CreateJob): Job {
  return {
    tasks_per_gpu: body.tasks_per_gpu ?? 1,
    id: "job-123",
    name: body.name,
    submitter: "dhruv@github",
    spec: body.spec,
    target_hosts: body.target_hosts,
    status: "queued",
    tasks_total: 1,
    tasks_succeeded: 0,
    frames_total: 10,
    frames_done: 0,
    error: null,
    created_at: 1_000,
    finished_at: null,
  }
}

test("pure-JS chunked SHA-256 hashes bytes without crypto.subtle", async () => {
  const blob = new Blob(["abc"])
  const progress: Array<[number, number]> = []
  const hash = await hashBlobChunked(blob, (bytes, total) => progress.push([bytes, total]))
  assert.equal(hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
  assert.deepEqual(progress.at(-1), [3, 3])
})

test("uploads blob when coordinator reports it missing, then creates the job", async () => {
  const file = makeFakeFile("blend-bytes-v1", "shot01.blend")
  const stages: UploadProgress["stage"][] = []
  const uploadedHashes: string[] = []
  let createdBody: CreateJob | null = null

  const result = await submitBlendJob(
    {
      file,
      name: "Shot 01",
      scene: "Main",
      frames: "1-10",
      chunkSize: 5,
      format: "PNG",
      device: "optix",
      targetHosts: ["host-a"],
    },
    {
      onProgress: (p) => stages.push(p.stage),
      deps: {
        checkMissing: async (hashes) => ({ hashes }),
        uploadBlob: async (hash, blob, onProgress) => {
          uploadedHashes.push(hash)
          onProgress?.(blob.size, blob.size)
        },
        createJob: async (body) => {
          createdBody = body
          return makeCreatedJob(body)
        },
      },
    },
  )

  assert.equal(result.skippedUpload, false)
  assert.equal(uploadedHashes.length, 1)
  assert.equal(uploadedHashes[0], result.hash)
  assert.ok(stages.includes("hashing"))
  assert.ok(stages.includes("checking"))
  assert.ok(stages.includes("uploading"))
  assert.equal(stages.at(-1), "submitting")
  assert.deepEqual(createdBody, {
    name: "Shot 01",
    spec: {
      engine: "blender",
      blend_file: "shot01.blend",
      scene: "Main",
      frames: "1-10",
      chunk_size: 5,
      format: "PNG",
      device: "optix",
      render_engine: null,
      samples: null,
      resolution: null,
      python_script: null,
      encode_video: false,
      video_fps: null,
      video_crf: null,
    },
    inputs: [{ rel_path: "shot01.blend", hash: result.hash, size_bytes: file.size }],
    target_hosts: ["host-a"],
    tasks_per_gpu: 1,
  })
})

test("skips PUT /api/blobs/{hash} when coordinator already holds the blob", async () => {
  const file = makeFakeFile("already-uploaded-blend", "cached.blend")
  let uploadCalled = false
  const stages: UploadProgress[] = []

  const result = await submitBlendJob(
    {
      file,
      name: "cached.blend",
      scene: null,
      frames: "1-20",
      chunkSize: 10,
      format: "OPEN_EXR",
      device: "auto",
      targetHosts: [],
    },
    {
      onProgress: (p) => stages.push(p),
      deps: {
        checkMissing: async () => ({ hashes: [] }),
        uploadBlob: async () => {
          uploadCalled = true
          throw new Error("uploadBlob must not be called when blob is already present")
        },
        createJob: async (body) => makeCreatedJob(body),
      },
    },
  )

  assert.equal(uploadCalled, false)
  assert.equal(result.skippedUpload, true)
  assert.equal(stages.some((s) => s.stage === "uploading"), false)
  const submitting = stages.find((s) => s.stage === "submitting")
  assert.deepEqual(submitting, { stage: "submitting", skippedUpload: true })
})

test("propagates 400 reason text from POST /api/jobs", async () => {
  const file = makeFakeFile("blend-content", "bad.blend")

  await assert.rejects(
    submitBlendJob(
      {
        file,
        name: "bad.blend",
        scene: null,
        frames: "1-10",
        chunkSize: 10,
        format: "PNG",
        device: "auto",
        targetHosts: [],
      },
      {
        deps: {
          checkMissing: async () => ({ hashes: [] }),
          createJob: async () => {
            throw new JobSubmitError(400, "invalid frame range: 10-1")
          },
        },
      },
    ),
    (err: unknown) => {
      assert.ok(err instanceof JobSubmitError)
      assert.equal(err.status, 400)
      assert.equal(err.reason, "invalid frame range: 10-1")
      return true
    },
  )
})

test("submitJob handles 0-file command workloads without touching blob endpoints", async () => {
  let checkCalled = false
  let uploadCalled = false
  const created: CreateJob[] = []

  const result = await submitJob(
    {
      name: "GPU Audit",
      spec: {
        engine: "command",
        script: "nvidia-smi",
        env: [{ key: "FOO", value: "bar" }],
        tasks: 2,
        min_vram_bytes: 0,
        min_cuda: null,
        whole_host: false,
      },
      files: [],
      targetHosts: [],
    },
    {
      deps: {
        checkMissing: async () => {
          checkCalled = true
          return { hashes: [] }
        },
        uploadBlob: async () => {
          uploadCalled = true
        },
        createJob: async (body) => {
          created.push(body)
          return makeCreatedJob(body)
        },
      },
    },
  )

  assert.equal(checkCalled, false)
  assert.equal(uploadCalled, false)
  assert.equal(result.skippedUpload, true)
  assert.equal(result.uploadedCount, 0)
  assert.equal(created.length, 1)
  assert.deepEqual(created[0].inputs, [])
  assert.equal(created[0].spec.engine, "command")
})

test("submitJob deduplicates identical files across a multi-file upload and uploads only missing blobs", async () => {
  const f1 = new Blob(["identical-texture-bytes"])
  const f2 = new Blob(["identical-texture-bytes"])
  const f3 = new Blob(["unique-script-bytes"])
  let checkedHashes: string[] = []
  const uploaded: string[] = []
  const progressEvents: UploadProgress[] = []

  const result = await submitJob(
    {
      name: "Multi-file Container Job",
      spec: {
        engine: "container",
        image: "pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime",
        command: ["python3", "run.py"],
        env: [],
        tasks: 2,
        use_gpu: true,
        min_vram_bytes: 8 * 1024 ** 3,
        min_cuda: "12.0",
        whole_host: false,
      },
      files: [
        { file: f1, relPath: "textures/a.png" },
        { file: f2, relPath: "textures/b.png" },
        { file: f3, relPath: "run.py" },
      ],
      targetHosts: [],
    },
    {
      onProgress: (p) => progressEvents.push(p),
      deps: {
        checkMissing: async (hashes) => {
          checkedHashes = hashes
          // Pretend only the second unique hash is missing
          return { hashes: hashes.slice(1) }
        },
        uploadBlob: async (hash, blob, onProgress) => {
          uploaded.push(hash)
          onProgress?.(blob.size, blob.size)
        },
        createJob: async (body) => makeCreatedJob(body),
      },
    },
  )

  assert.equal(result.inputs.length, 3)
  assert.equal(result.inputs[0].hash, result.inputs[1].hash)
  assert.equal(checkedHashes.length, 2, "identical files should only be queried once")
  assert.equal(uploaded.length, 1, "only the missing unique blob should be uploaded")
  assert.equal(result.uploadedCount, 1)
  assert.equal(result.skippedUpload, false)
  assert.ok(progressEvents.some((p) => p.stage === "uploading" && p.bytes === p.total))
})
