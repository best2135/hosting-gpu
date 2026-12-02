import type { Artifact } from "../../gen/Artifact.ts"
import { artifactFileName } from "../../lib/frames.ts"

export function blobUrl(artifact: Artifact, mode: "inline" | "download" = "inline"): string {
  const base = `/api/blobs/${encodeURIComponent(artifact.hash)}?name=${encodeURIComponent(artifactFileName(artifact.rel_path))}`
  return mode === "inline" ? `${base}&inline=1` : base
}

export function artifactTitle(artifact: Artifact): string {
  return artifact.frame != null ? `Frame ${String(artifact.frame).padStart(5, "0")}` : artifactFileName(artifact.rel_path)
}

export function artifactExt(relPath: string): string {
  const dot = relPath.lastIndexOf(".")
  return dot >= 0 ? relPath.slice(dot + 1).toUpperCase() : "FILE"
}

export function outputsZipUrl(jobId: string): string {
  return `/api/jobs/${encodeURIComponent(jobId)}/outputs.zip`
}
