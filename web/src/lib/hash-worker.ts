import { sha256 } from "@noble/hashes/sha2.js"
import { bytesToHex } from "@noble/hashes/utils.js"

const CHUNK_SIZE = 4 * 1024 * 1024

export type HashWorkerRequest = { file: Blob }
export type HashWorkerMessage =
  | { type: "progress"; bytes: number; total: number }
  | { type: "done"; hash: string }
  | { type: "error"; message: string }

self.onmessage = async (event: MessageEvent<HashWorkerRequest>) => {
  try {
    const { file } = event.data
    const hasher = sha256.create()
    const total = file.size
    let offset = 0

    while (offset < total) {
      const end = Math.min(offset + CHUNK_SIZE, total)
      const buffer = await file.slice(offset, end).arrayBuffer()
      hasher.update(new Uint8Array(buffer))
      offset = end
      self.postMessage({ type: "progress", bytes: offset, total } satisfies HashWorkerMessage)
    }

    if (total === 0) {
      self.postMessage({ type: "progress", bytes: 0, total: 0 } satisfies HashWorkerMessage)
    }

    const hash = bytesToHex(hasher.digest())
    self.postMessage({ type: "done", hash } satisfies HashWorkerMessage)
  } catch (error) {
    self.postMessage({
      type: "error",
      message: error instanceof Error ? error.message : String(error),
    } satisfies HashWorkerMessage)
  }
}
