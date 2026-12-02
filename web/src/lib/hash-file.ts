import { sha256 } from "@noble/hashes/sha2.js"
import { bytesToHex } from "@noble/hashes/utils.js"
import type { BlobHash } from "@/gen/BlobHash"
import type { HashWorkerMessage, HashWorkerRequest } from "./hash-worker.ts"

const CHUNK_SIZE = 4 * 1024 * 1024

function abortError(): DOMException {
  return new DOMException("The operation was aborted.", "AbortError")
}

/**
 * Pure-JS chunked SHA-256 fallback used when Web Workers are unavailable (e.g. unit tests).
 * Yields between chunks so large files do not freeze the main thread.
 */
export async function hashBlobChunked(
  blob: Blob,
  onProgress?: (bytes: number, total: number) => void,
  signal?: AbortSignal,
): Promise<BlobHash> {
  if (signal?.aborted) throw abortError()
  const hasher = sha256.create()
  const total = blob.size
  let offset = 0

  while (offset < total) {
    if (signal?.aborted) throw abortError()
    const end = Math.min(offset + CHUNK_SIZE, total)
    const buffer = await blob.slice(offset, end).arrayBuffer()
    if (signal?.aborted) throw abortError()
    hasher.update(new Uint8Array(buffer))
    offset = end
    onProgress?.(offset, total)
    if (offset < total) {
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
    }
  }

  if (total === 0) onProgress?.(0, 0)
  return bytesToHex(hasher.digest())
}

/**
 * Computes lowercase hex SHA-256 of a File/Blob without `crypto.subtle`
 * (which is absent over plain HTTP on the tailnet). Runs in a Web Worker when available.
 */
export function hashBlob(
  blob: Blob,
  onProgress?: (bytes: number, total: number) => void,
  signal?: AbortSignal,
): Promise<BlobHash> {
  if (signal?.aborted) return Promise.reject(abortError())
  if (typeof Worker === "undefined") return hashBlobChunked(blob, onProgress, signal)

  return new Promise<BlobHash>((resolve, reject) => {
    let worker: Worker
    try {
      worker = new Worker(new URL("./hash-worker.ts", import.meta.url), { type: "module" })
    } catch {
      hashBlobChunked(blob, onProgress, signal).then(resolve, reject)
      return
    }

    const cleanup = () => {
      signal?.removeEventListener("abort", onAbort)
      worker.terminate()
    }
    const onAbort = () => {
      cleanup()
      reject(abortError())
    }
    signal?.addEventListener("abort", onAbort, { once: true })

    worker.onmessage = (event: MessageEvent<HashWorkerMessage>) => {
      const msg = event.data
      if (msg.type === "progress") {
        onProgress?.(msg.bytes, msg.total)
      } else if (msg.type === "done") {
        cleanup()
        resolve(msg.hash)
      } else if (msg.type === "error") {
        cleanup()
        reject(new Error(msg.message))
      }
    }
    worker.onerror = (event) => {
      cleanup()
      reject(new Error(event.message || "Hash worker failed"))
    }

    worker.postMessage({ file: blob } satisfies HashWorkerRequest)
  })
}
