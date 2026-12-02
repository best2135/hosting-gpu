import { ChevronDown, Download, FileImage, FileText, Film, LoaderCircle, Maximize2, PackageOpen } from "lucide-react"
import { useMemo, useState } from "react"
import { buttonVariants } from "@/components/ui/button"
import { EmptyState, Section, surface } from "@/components/ui/section-card"
import type { Artifact } from "@/gen/Artifact"
import type { Job } from "@/gen/Job"
import { formatBytes } from "@/lib/format"
import { artifactFileName, isPreviewableImage, isPreviewableText, isPreviewableVideo } from "@/lib/frames"
import { isJobActive } from "@/lib/jobs-store"
import { cn } from "@/lib/utils"
import { artifactExt, artifactTitle, blobUrl, outputsZipUrl } from "./artifact-urls"
import { OutputsLightbox } from "./outputs-lightbox"

const MAX_INLINE_TEXT_CHARS = 120_000

function artifactKey(artifact: Artifact): string {
  return `${artifact.task_id}-${artifact.rel_path}`
}

function DownloadIcon({ artifact }: { artifact: Artifact }) {
  const fileName = artifactFileName(artifact.rel_path)
  return (
    <a
      href={blobUrl(artifact, "download")}
      download={fileName}
      aria-label={`Download ${fileName}`}
      className={buttonVariants({ variant: "ghost", size: "icon-sm" })}
    >
      <Download />
    </a>
  )
}

function TextOutput({ artifact }: { artifact: Artifact }) {
  const [expanded, setExpanded] = useState(false)
  const [state, setState] = useState<
    { status: "idle" } | { status: "loading" } | { status: "ok"; text: string } | { status: "error"; error: string }
  >({ status: "idle" })

  const toggle = () => {
    const next = !expanded
    setExpanded(next)
    if (!next || state.status !== "idle") return
    setState({ status: "loading" })
    fetch(blobUrl(artifact))
      .then((res) => {
        if (!res.ok) throw new Error(`HTTP ${res.status}`)
        return res.text()
      })
      .then((raw) =>
        setState({
          status: "ok",
          text:
            raw.length > MAX_INLINE_TEXT_CHARS
              ? `${raw.slice(0, MAX_INLINE_TEXT_CHARS)}\n\n… (truncated preview; download for full file)`
              : raw,
        }),
      )
      .catch((err: unknown) => setState({ status: "error", error: err instanceof Error ? err.message : String(err) }))
  }

  return (
    <div className={cn(surface, "overflow-hidden")}>
      <div className="flex items-center gap-2 py-2 pr-2 pl-3">
        <button
          type="button"
          onClick={toggle}
          aria-expanded={expanded}
          className="flex min-w-0 flex-1 items-center gap-2.5 rounded-md text-left outline-none focus-visible:ring-3 focus-visible:ring-ring/40"
        >
          <span className="grid size-7 shrink-0 place-items-center rounded-md bg-muted text-muted-foreground">
            <FileText aria-hidden className="size-3.5" />
          </span>
          <span className="min-w-0">
            <span className="block truncate font-mono text-xs font-medium">{artifact.rel_path}</span>
            <span className="block text-[11px] text-muted-foreground tabular">
              {artifactExt(artifact.rel_path)} · {formatBytes(artifact.size_bytes)}
            </span>
          </span>
          <ChevronDown
            aria-hidden
            className={cn("ml-auto size-4 shrink-0 text-muted-foreground transition-transform", expanded && "rotate-180")}
          />
        </button>
        <DownloadIcon artifact={artifact} />
      </div>
      {expanded && (
        <div className="border-t bg-terminal px-4 py-3 text-terminal-foreground">
          {state.status === "loading" || state.status === "idle" ? (
            <p className="flex items-center gap-2 py-1 text-xs text-terminal-foreground/60">
              <LoaderCircle aria-hidden className="size-3.5 animate-spin motion-reduce:animate-none" />
              Loading {artifactFileName(artifact.rel_path)}…
            </p>
          ) : state.status === "error" ? (
            <p className="text-xs text-red-400">Couldn&apos;t preview file: {state.error}</p>
          ) : (
            <pre className="max-h-80 overflow-auto font-mono text-xs leading-5 whitespace-pre-wrap [overflow-wrap:anywhere]">
              {state.text}
            </pre>
          )}
        </div>
      )}
    </div>
  )
}

function VideoOutput({ artifact }: { artifact: Artifact }) {
  return (
    <div className={cn(surface, "overflow-hidden")}>
      <video controls playsInline preload="metadata" src={blobUrl(artifact)} className="aspect-video w-full bg-black" />
      <div className="flex items-center justify-between gap-2 py-2 pr-2 pl-3">
        <div className="flex min-w-0 items-center gap-2">
          <Film aria-hidden className="size-4 shrink-0 text-brand" />
          <div className="min-w-0">
            <p className="truncate text-xs font-medium">{artifactFileName(artifact.rel_path)}</p>
            <p className="truncate text-[11px] text-muted-foreground tabular">
              {artifact.rel_path} · {formatBytes(artifact.size_bytes)}
            </p>
          </div>
        </div>
        <DownloadIcon artifact={artifact} />
      </div>
    </div>
  )
}

function TileOutput({ artifact, onOpen }: { artifact: Artifact; onOpen: () => void }) {
  const label = artifactTitle(artifact)
  return (
    <div className={cn(surface, "group/frame flex flex-col overflow-hidden transition-shadow hover:ring-foreground/20")}>
      <button
        type="button"
        onClick={onOpen}
        aria-label={`Open ${label}`}
        className="relative aspect-video w-full overflow-hidden bg-muted outline-none focus-visible:ring-3 focus-visible:ring-ring/40 focus-visible:ring-inset"
      >
        {isPreviewableImage(artifact.rel_path) ? (
          <>
            <img
              src={blobUrl(artifact)}
              alt={label}
              loading="lazy"
              className="size-full object-cover transition-transform duration-200 group-hover/frame:scale-[1.03]"
            />
            <span
              aria-hidden
              className="absolute right-2 bottom-2 grid size-7 place-items-center rounded-md bg-black/60 text-white opacity-0 transition-opacity group-hover/frame:opacity-100"
            >
              <Maximize2 className="size-3.5" />
            </span>
          </>
        ) : (
          <span className="flex size-full flex-col items-center justify-center gap-2">
            <FileImage aria-hidden className="size-6 text-muted-foreground" />
            <span className="rounded-full bg-background px-2 py-0.5 font-mono text-[11px] font-semibold ring-1 ring-border">
              {artifactExt(artifact.rel_path)}
            </span>
          </span>
        )}
      </button>
      <div className="flex items-center justify-between gap-2 py-1.5 pr-1.5 pl-3">
        <div className="min-w-0">
          <p className="truncate text-xs font-medium">{label}</p>
          <p className="truncate text-[11px] text-muted-foreground tabular">{formatBytes(artifact.size_bytes)}</p>
        </div>
        <DownloadIcon artifact={artifact} />
      </div>
    </div>
  )
}

export function Outputs({ job, artifacts }: { job: Job; artifacts: readonly Artifact[] }) {
  const [lightboxIndex, setLightboxIndex] = useState<number | null>(null)
  const { videos, texts, tiles } = useMemo(
    () => ({
      videos: artifacts.filter((a) => isPreviewableVideo(a.rel_path)),
      texts: artifacts.filter((a) => isPreviewableText(a.rel_path)),
      tiles: artifacts.filter((a) => !isPreviewableVideo(a.rel_path) && !isPreviewableText(a.rel_path)),
    }),
    [artifacts],
  )
  const framesOnly = job.frames_total > 0 && videos.length === 0 && texts.length === 0
  const totalBytes = artifacts.reduce((sum, a) => sum + a.size_bytes, 0)

  return (
    <Section
      title={framesOnly ? "Rendered frames" : "Outputs"}
      count={artifacts.length > 0 ? artifacts.length : undefined}
      action={
        artifacts.length > 0 && (
          <a href={outputsZipUrl(job.id)} download className={buttonVariants({ variant: "outline", size: "sm" })}>
            <Download data-icon="inline-start" />
            Download all (.zip) · {formatBytes(totalBytes)}
          </a>
        )
      }
    >
      {artifacts.length === 0 ? (
        <div className={surface}>
          <EmptyState
            icon={<PackageOpen />}
            title={isJobActive(job.status) ? "Nothing yet" : "No outputs"}
            description={
              isJobActive(job.status)
                ? "Outputs appear here as tasks finish."
                : "This job didn't produce any output artifacts."
            }
          />
        </div>
      ) : (
        <div className="flex flex-col gap-4">
          {videos.length > 0 && (
            <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
              {videos.map((artifact) => (
                <VideoOutput key={artifactKey(artifact)} artifact={artifact} />
              ))}
            </div>
          )}
          {texts.length > 0 && (
            <div className="flex flex-col gap-2">
              {texts.map((artifact) => (
                <TextOutput key={artifactKey(artifact)} artifact={artifact} />
              ))}
            </div>
          )}
          {tiles.length > 0 && (
            <div className="grid grid-cols-1 gap-3 min-[420px]:grid-cols-2 sm:grid-cols-3 lg:grid-cols-4">
              {tiles.map((artifact, index) => (
                <TileOutput key={artifactKey(artifact)} artifact={artifact} onOpen={() => setLightboxIndex(index)} />
              ))}
            </div>
          )}
        </div>
      )}
      <OutputsLightbox
        artifacts={tiles}
        index={lightboxIndex}
        onIndexChange={setLightboxIndex}
        onClose={() => setLightboxIndex(null)}
      />
    </Section>
  )
}
