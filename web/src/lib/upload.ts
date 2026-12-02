import type { BlobHash } from "@/gen/BlobHash"
import type { BlobList } from "@/gen/BlobList"
import type { CreateJob } from "@/gen/CreateJob"
import type { CyclesDevice } from "@/gen/CyclesDevice"
import type { HostId } from "@/gen/HostId"
import type { Job } from "@/gen/Job"
import { hashBlob } from "./hash-file.ts"

export type UploadProgress =
  | { stage: "hashing"; bytes: number; total: number }
  | { stage: "checking" }
  | { stage: "uploading"; bytes: number; total: number }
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

export type SubmitBlendInput = {
  file: Blob & { name: string }
  name: string
  scene: string | null
  frames: string
  chunkSize: number
  format: string
  device: CyclesDevice
  targetHosts: HostId[]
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

/**
 * Hashes the `.blend`, checks `POST /api/blobs/missing`, uploads via `PUT /api/blobs/{hash}`
 * only if the coordinator does not already hold the hash, and creates the job with `POST /api/jobs`.
 */
export async function submitBlendJob(
  input: SubmitBlendInput,
  options?: {
    onProgress?: (progress: UploadProgress) => void
    signal?: AbortSignal
    deps?: Partial<UploadDeps>
  },
): Promise<SubmitBlendResult> {
  const deps: UploadDeps = { ...DEFAULT_DEPS, ...options?.deps }
  const { onProgress, signal } = options ?? {}

  onProgress?.({ stage: "hashing", bytes: 0, total: input.file.size })
  const hash = await deps.hashFile(
    input.file,
    (bytes, total) => onProgress?.({ stage: "hashing", bytes, total }),
    signal,
  )

  onProgress?.({ stage: "checking" })
  const missing = await deps.checkMissing([hash], signal)
  const needsUpload = missing.hashes.includes(hash)

  if (needsUpload) {
    onProgress?.({ stage: "uploading", bytes: 0, total: input.file.size })
    await deps.uploadBlob(
      hash,
      input.file,
      (bytes, total) => onProgress?.({ stage: "uploading", bytes, total }),
      signal,
    )
  }

  const skippedUpload = !needsUpload
  onProgress?.({ stage: "submitting", skippedUpload })

  const relPath = input.file.name
  const body: CreateJob = {
    name: input.name.trim(),
    spec: {
      engine: "blender",
      blend_file: relPath,
      scene: input.scene?.trim() ? input.scene.trim() : null,
      frames: input.frames.trim(),
      chunk_size: input.chunkSize,
      format: input.format,
      device: input.device,
    },
    inputs: [{ rel_path: relPath, hash, size_bytes: input.file.size }],
    target_hosts: input.targetHosts,
  }

  const job = await deps.createJob(body, signal)
  return { job, hash, skippedUpload }
}
