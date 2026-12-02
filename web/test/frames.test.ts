import assert from "node:assert/strict"
import { test } from "node:test"
import {
  artifactFileName,
  chunkFrames,
  formatFrameRange,
  isPreviewableImage,
  isSafeRelPath,
  MAX_FRAMES,
  parseFrames,
} from "../src/lib/frames.ts"

test("parses single frames, ranges, mixed lists, and whitespace", () => {
  assert.deepEqual(parseFrames("1"), { ok: true, frames: [1], count: 1 })
  assert.deepEqual(parseFrames("0"), { ok: true, frames: [0], count: 1 })
  assert.deepEqual(parseFrames("1-5"), { ok: true, frames: [1, 2, 3, 4, 5], count: 5 })
  assert.deepEqual(parseFrames(" 1 , 5 - 8 , 20 "), { ok: true, frames: [1, 5, 6, 7, 8, 20], count: 6 })
})

test("deduplicates overlapping frames and sorts ascending", () => {
  assert.deepEqual(parseFrames("10, 3-6, 5-8, 1"), {
    ok: true,
    frames: [1, 3, 4, 5, 6, 7, 8, 10],
    count: 8,
  })
  assert.deepEqual(parseFrames("4-4, 4"), { ok: true, frames: [4], count: 1 })
})

test("rejects empty, malformed, negative, reversed, and oversized frame lists", () => {
  assert.equal(parseFrames("").ok, false)
  assert.equal(parseFrames("   ").ok, false)
  assert.equal(parseFrames("1,,2").ok, false)
  assert.equal(parseFrames(",1-5").ok, false)
  assert.equal(parseFrames("1-5,").ok, false)
  assert.equal(parseFrames("10-5").ok, false)
  assert.equal(parseFrames("-1").ok, false)
  assert.equal(parseFrames("1-2-3").ok, false)
  assert.equal(parseFrames("abc").ok, false)
  assert.equal(parseFrames("1.5").ok, false)
  assert.equal(parseFrames(`1-${MAX_FRAMES + 1}`).ok, false)
})

test("accepts up to MAX_FRAMES when overlapping intervals stay under the cap", () => {
  const result = parseFrames(`1-100, 50-150`)
  assert.equal(result.ok, true)
  if (result.ok) {
    assert.equal(result.count, 150)
    assert.equal(result.frames[0], 1)
    assert.equal(result.frames.at(-1), 150)
  }
})

test("chunks frames by chunk size", () => {
  assert.deepEqual(chunkFrames([1, 2, 3, 4, 5], 2), [[1, 2], [3, 4], [5]])
  assert.deepEqual(chunkFrames([1, 2, 3], 10), [[1, 2, 3]])
  assert.deepEqual(chunkFrames([], 5), [])
})

test("formats sorted frames into compact ranges", () => {
  assert.equal(formatFrameRange([]), "—")
  assert.equal(formatFrameRange([7]), "7")
  assert.equal(formatFrameRange([1, 2, 3, 5, 7, 8, 9]), "1–3, 5, 7–9")
})

test("validates safe relative paths and image previewability", () => {
  assert.equal(isSafeRelPath("scene.blend"), true)
  assert.equal(isSafeRelPath("scenes/shot_01.blend"), true)
  assert.equal(isSafeRelPath("/etc/passwd"), false)
  assert.equal(isSafeRelPath("../secret.blend"), false)
  assert.equal(isSafeRelPath("a/../../b.blend"), false)
  assert.equal(isSafeRelPath("a\\b.blend"), false)

  assert.equal(isPreviewableImage("out/frame_00001.png"), true)
  assert.equal(isPreviewableImage("out/frame_00001.JPG"), true)
  assert.equal(isPreviewableImage("out/frame_00001.exr"), false)
  assert.equal(artifactFileName("out/frame_00001.png"), "frame_00001.png")
})
