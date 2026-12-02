export const MAX_FRAMES = 100_000
export const MAX_FRAME_NUMBER = 1_048_574

export type FrameParseResult =
  | { ok: true; frames: number[]; count: number }
  | { ok: false; error: string }

/**
 * Parses a Blender frame list such as `"1-250"` or `"1, 5-10, 20"`.
 * Accepts single non-negative integers and inclusive `start-end` ranges separated by commas,
 * removes duplicates, and returns frames sorted ascending.
 */
export function parseFrames(input: string): FrameParseResult {
  const trimmed = input.trim()
  if (trimmed.length === 0) {
    return { ok: false, error: "Enter at least one frame or range, like 1-250." }
  }

  const parts = trimmed.split(",")
  const ranges: Array<[number, number]> = []

  for (const raw of parts) {
    const token = raw.trim()
    if (token.length === 0) {
      return { ok: false, error: "Remove empty entries between commas." }
    }

    const single = /^\d+$/.exec(token)
    if (single) {
      const value = Number(token)
      if (!Number.isSafeInteger(value) || value > MAX_FRAME_NUMBER) {
        return { ok: false, error: `Frame ${token} exceeds the maximum frame number (${MAX_FRAME_NUMBER}).` }
      }
      ranges.push([value, value])
      continue
    }

    const range = /^(\d+)\s*-\s*(\d+)$/.exec(token)
    if (range) {
      const start = Number(range[1])
      const end = Number(range[2])
      if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end > MAX_FRAME_NUMBER) {
        return { ok: false, error: `Range "${token}" exceeds the maximum frame number (${MAX_FRAME_NUMBER}).` }
      }
      if (start > end) {
        return { ok: false, error: `Range "${token}" has start greater than end.` }
      }
      ranges.push([start, end])
      continue
    }

    return { ok: false, error: `Invalid frame "${token}". Use numbers and ranges like 1-250 or 1,5-10,20.` }
  }

  // Merge overlapping or touching intervals first so we can enforce MAX_FRAMES without allocating huge sets.
  ranges.sort((a, b) => a[0] - b[0] || a[1] - b[1])
  const merged: Array<[number, number]> = []
  let count = 0
  for (const [start, end] of ranges) {
    const prev = merged.at(-1)
    if (prev && start <= prev[1] + 1) {
      if (end > prev[1]) {
        count += end - prev[1]
        prev[1] = end
      }
    } else {
      count += end - start + 1
      merged.push([start, end])
    }
    if (count > MAX_FRAMES) {
      return { ok: false, error: `Too many frames (maximum ${MAX_FRAMES.toLocaleString()}).` }
    }
  }

  const frames: number[] = []
  for (const [start, end] of merged) {
    for (let frame = start; frame <= end; frame += 1) {
      frames.push(frame)
    }
  }
  return { ok: true, frames, count: frames.length }
}

/** Splits an ordered list of frames into consecutive chunks of at most `chunkSize`. */
export function chunkFrames(frames: readonly number[], chunkSize: number): number[][] {
  if (frames.length === 0) return []
  const size = Math.max(1, Math.trunc(chunkSize))
  const chunks: number[][] = []
  for (let i = 0; i < frames.length; i += size) {
    chunks.push(frames.slice(i, i + size))
  }
  return chunks
}

/** Compresses a sorted list of frames like `[1, 2, 3, 5, 7, 8]` into `"1–3, 5, 7–8"`. */
export function formatFrameRange(frames: readonly number[]): string {
  if (frames.length === 0) return "—"
  const runs: string[] = []
  let start = frames[0]
  let end = frames[0]
  for (let i = 1; i < frames.length; i += 1) {
    const frame = frames[i]
    if (frame === end + 1) {
      end = frame
    } else {
      runs.push(start === end ? String(start) : `${start}–${end}`)
      start = frame
      end = frame
    }
  }
  runs.push(start === end ? String(start) : `${start}–${end}`)
  return runs.join(", ")
}

/** Relative POSIX path with no leading `/`, no `..` segment, and no backslashes. */
export function isSafeRelPath(relPath: string): boolean {
  if (relPath.length === 0 || relPath.startsWith("/") || relPath.includes("\\")) return false
  const segments = relPath.split("/")
  return segments.every((seg) => seg.length > 0 && seg !== "." && seg !== "..")
}

const PREVIEWABLE_EXTENSIONS = new Set([".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"])
const VIDEO_EXTENSIONS = new Set([".mp4", ".webm"])
const TEXT_EXTENSIONS = new Set([".txt", ".json", ".csv", ".log"])

function fileExt(relPath: string): string {
  const dot = relPath.lastIndexOf(".")
  return dot >= 0 ? relPath.slice(dot).toLowerCase() : ""
}

export function isPreviewableImage(relPath: string): boolean {
  return PREVIEWABLE_EXTENSIONS.has(fileExt(relPath))
}

export function isPreviewableVideo(relPath: string): boolean {
  return VIDEO_EXTENSIONS.has(fileExt(relPath))
}

export function isPreviewableText(relPath: string): boolean {
  return TEXT_EXTENSIONS.has(fileExt(relPath))
}

export function artifactFileName(relPath: string): string {
  const slash = relPath.lastIndexOf("/")
  return slash >= 0 ? relPath.slice(slash + 1) : relPath
}
