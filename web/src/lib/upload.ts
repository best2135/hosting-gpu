import type { BlobHash } from "@/gen/BlobHash"
import type { BlobList } from "@/gen/BlobList"
import type { CreateJob } from "@/gen/CreateJob"
import type { CyclesDevice } from "@/gen/CyclesDevice"
import type { HostId } from "@/gen/HostId"
import type { InputFile } from "@/gen/InputFile"
import type { Job } from "@/gen/Job"
import type { JobSpec } from "@/gen/JobSpec"
import { hashBlob } from "./hash-file.ts"

export type UploadProgress =
  | { stage: "hashing"; bytes: number; total: number; fileIndex?: number; fileCount?: number }
  | { stage: "checking"; fileCount?: number }
  | { stage: "uploading"; bytes: number; total: number; fileIndex?: number; fileCount?: number }
  | { stage: "submitting"; skippedUpload: boolean }

export class JobSubmitError extends Error {
  readonly status: number
  readonly reason: string
  constructor(status: number, reason: string) {
    super(reason || `Request failed (${status})`)
    this.name = "JobSubmitError"
    this.status = status
    this.reason = reason || `Request failed (${status})`
  }
}

export type InputBlobCandidate = {
  file: Blob
  /** Relative POSIX path placed inside the task's work directory. */
  relPath: string
}

export type SubmitJobInput = {
  name: string
  spec: JobSpec
  files: readonly InputBlobCandidate[]
  targetHosts: HostId[]
  /** How many of the job's tasks may share one GPU. Defaults to 1. */
  tasksPerGpu?: number
}

export type SubmitJobResult = {
  job: Job
  inputs: InputFile[]
  uploadedCount: number
  skippedUpload: boolean
}

export type SubmitBlendInput = {
  file: Blob & { name: string }
  name: string
  scene: string | null
  frames: string
  chunkSize: number
  format: string
  device: CyclesDevice
  targetHosts: HostId[]
  renderEngine?: string | null
  samples?: number | null
  resolution?: [number, number] | null
  pythonScript?: string | null
  encodeVideo?: boolean
  videoFps?: number | null
  videoCrf?: number | null
}

export type SubmitBlendResult = {
  job: Job
  hash: BlobHash
  skippedUpload: boolean
}

export type UploadDeps = {
  hashFile: (
    blob: Blob,
    onProgress?: (bytes: number, total: number) => void,
    signal?: AbortSignal,
  ) => Promise<BlobHash>
  checkMissing: (hashes: BlobHash[], signal?: AbortSignal) => Promise<BlobList>
  uploadBlob: (
    hash: BlobHash,
    blob: Blob,
    onProgress?: (bytes: number, total: number) => void,
    signal?: AbortSignal,
  ) => Promise<void>
  createJob: (body: CreateJob, signal?: AbortSignal) => Promise<Job>
}

async function defaultCheckMissing(hashes: BlobHash[], signal?: AbortSignal): Promise<BlobList> {
  const response = await fetch("/api/blobs/missing", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ hashes } satisfies BlobList),
    signal,
  })
  if (!response.ok) {
    const reason = (await response.text()).trim()
    throw new JobSubmitError(response.status, reason || `${response.status} ${response.statusText}`)
  }
  return (await response.json()) as BlobList
}

function defaultUploadBlob(
  hash: BlobHash,
  blob: Blob,
  onProgress?: (bytes: number, total: number) => void,
  signal?: AbortSignal,
): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException("The operation was aborted.", "AbortError"))
      return
    }
    const xhr = new XMLHttpRequest()
    const onAbort = () => xhr.abort()
    signal?.addEventListener("abort", onAbort, { once: true })

    xhr.open("PUT", `/api/blobs/${encodeURIComponent(hash)}`)
    xhr.setRequestHeader("Content-Type", "application/octet-stream")

    xhr.upload.onprogress = (event) => {
      const total = event.lengthComputable ? event.total : blob.size
      onProgress?.(event.loaded, total)
    }
    xhr.onload = () => {
      signal?.removeEventListener("abort", onAbort)
      if (xhr.status === 200 || xhr.status === 201) {
        onProgress?.(blob.size, blob.size)
        resolve()
      } else {
        const reason = xhr.responseText.trim()
        reject(new JobSubmitError(xhr.status, reason || `${xhr.status} ${xhr.statusText}`))
      }
    }
    xhr.onerror = () => {
      signal?.removeEventListener("abort", onAbort)
      reject(new Error("Network error while uploading blob"))
    }
    xhr.onabort = () => {
      signal?.removeEventListener("abort", onAbort)
      reject(new DOMException("The operation was aborted.", "AbortError"))
    }

    xhr.send(blob)
  })
}

async function defaultCreateJob(body: CreateJob, signal?: AbortSignal): Promise<Job> {
  const response = await fetch("/api/jobs", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    signal,
  })
  if (!response.ok) {
    const reason = (await response.text()).trim()
    throw new JobSubmitError(response.status, reason || `${response.status} ${response.statusText}`)
  }
  return (await response.json()) as Job
}

const DEFAULT_DEPS: UploadDeps = {
  hashFile: hashBlob,
  checkMissing: defaultCheckMissing,
  uploadBlob: defaultUploadBlob,
  createJob: defaultCreateJob,
}

export type SubmitOptions = {
  onProgress?: (progress: UploadProgress) => void
  signal?: AbortSignal
  deps?: Partial<UploadDeps>
}

/**
 * Hashes 0, 1, or many input files, deduplicates unique hashes with a single
 * `POST /api/blobs/missing`, and uploads missing blobs with aggregate byte
 * progress and `AbortSignal` cancellation.
 */
export async function uploadInputs(
  files: readonly InputBlobCandidate[],
  options?: SubmitOptions,
): Promise<{ inputs: InputFile[]; uploadedCount: number }> {
  const deps: UploadDeps = { ...DEFAULT_DEPS, ...options?.deps }
  const { onProgress, signal } = options ?? {}
  const inputs: InputFile[] = []
  let uploadedCount = 0
  if (files.length === 0) return { inputs, uploadedCount }

  const totalHashBytes = files.reduce((sum, item) => sum + item.file.size, 0)
  let hashedBefore = 0
  const uniqueBlobs = new Map<BlobHash, Blob>()

  onProgress?.({ stage: "hashing", bytes: 0, total: totalHashBytes, fileIndex: 1, fileCount: files.length })

  for (let index = 0; index < files.length; index += 1) {
    if (signal?.aborted) {
      throw new DOMException("The operation was aborted.", "AbortError")
    }
    const candidate = files[index]
    const baseBytes = hashedBefore
    const hash = await deps.hashFile(
      candidate.file,
      (bytes) =>
        onProgress?.({
          stage: "hashing",
          bytes: Math.min(totalHashBytes, baseBytes + bytes),
          total: totalHashBytes,
          fileIndex: index + 1,
          fileCount: files.length,
        }),
      signal,
    )
    hashedBefore += candidate.file.size
    inputs.push({ rel_path: candidate.relPath, hash, size_bytes: candidate.file.size })
    if (!uniqueBlobs.has(hash)) {
      uniqueBlobs.set(hash, candidate.file)
    }
  }

  onProgress?.({ stage: "checking", fileCount: uniqueBlobs.size })
  const missing = await deps.checkMissing([...uniqueBlobs.keys()], signal)
  const missingHashes = [...new Set(missing.hashes)].filter((hash) => uniqueBlobs.has(hash))

  if (missingHashes.length > 0) {
    const totalUploadBytes = missingHashes.reduce((sum, hash) => sum + (uniqueBlobs.get(hash)?.size ?? 0), 0)
    let uploadedBefore = 0

    onProgress?.({
      stage: "uploading",
      bytes: 0,
      total: totalUploadBytes,
      fileIndex: 1,
      fileCount: missingHashes.length,
    })

    for (let index = 0; index < missingHashes.length; index += 1) {
      if (signal?.aborted) {
        throw new DOMException("The operation was aborted.", "AbortError")
      }
      const hash = missingHashes[index]
      const blob = uniqueBlobs.get(hash)!
      const baseBytes = uploadedBefore
      await deps.uploadBlob(
        hash,
        blob,
        (bytes) =>
          onProgress?.({
            stage: "uploading",
            bytes: Math.min(totalUploadBytes, baseBytes + bytes),
            total: totalUploadBytes,
            fileIndex: index + 1,
            fileCount: missingHashes.length,
          }),
        signal,
      )
      uploadedBefore += blob.size
      uploadedCount += 1
    }
  }
  return { inputs, uploadedCount }
}

/** Uploads the job's inputs, then submits `POST /api/jobs` for any `JobSpec`. */
export async function submitJob(
  input: SubmitJobInput,
  options?: SubmitOptions,
): Promise<SubmitJobResult> {
  const deps: UploadDeps = { ...DEFAULT_DEPS, ...options?.deps }
  const { inputs, uploadedCount } = await uploadInputs(input.files, options)

  const skippedUpload = uploadedCount === 0
  options?.onProgress?.({ stage: "submitting", skippedUpload })

  const body: CreateJob = {
    name: input.name.trim(),
    spec: input.spec,
    inputs,
    target_hosts: input.targetHosts,
    tasks_per_gpu: input.tasksPerGpu ?? 1,
  }

  const job = await deps.createJob(body, options?.signal)
  return { job, inputs, uploadedCount, skippedUpload }
}

/**
 * Convenience wrapper for single-file Blender submission (preserves Phase 2 API & tests).
 */
export async function submitBlendJob(
  input: SubmitBlendInput,
  options?: SubmitOptions,
): Promise<SubmitBlendResult> {
  const relPath = input.file.name
  const result = await submitJob(
    {
      name: input.name,
      spec: {
        engine: "blender",
        blend_file: relPath,
        scene: input.scene?.trim() ? input.scene.trim() : null,
        frames: input.frames.trim(),
        chunk_size: input.chunkSize,
        format: input.format,
        device: input.device,
        render_engine: input.renderEngine ?? null,
        samples: input.samples ?? null,
        resolution: input.resolution ?? null,
        python_script: input.pythonScript ?? null,
        encode_video: input.encodeVideo ?? false,
        video_fps: input.videoFps ?? null,
        video_crf: input.videoCrf ?? null,
      },
      files: [{ file: input.file, relPath }],
      targetHosts: input.targetHosts,
    },
    options,
  )

  return {
    job: result.job,
    hash: result.inputs[0].hash,
    skippedUpload: result.skippedUpload,
  }
}
