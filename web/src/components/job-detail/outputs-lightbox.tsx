import { Dialog } from "@base-ui/react/dialog"
import { ChevronLeft, ChevronRight, Download, FileImage, X } from "lucide-react"
import { useCallback, useEffect } from "react"
import { Button, buttonVariants } from "@/components/ui/button"
import type { Artifact } from "@/gen/Artifact"
import { formatBytes } from "@/lib/format"
import { artifactFileName, isPreviewableImage, isPreviewableVideo } from "@/lib/frames"
import { artifactExt, artifactTitle, blobUrl } from "./artifact-urls"

export function OutputsLightbox({
  artifacts,
  index,
  onIndexChange,
  onClose,
}: {
  artifacts: readonly Artifact[]
  index: number | null
  onIndexChange: (next: number) => void
  onClose: () => void
}) {
  const artifact = index !== null ? artifacts[index] : undefined
  const open = artifact !== undefined
  const total = artifacts.length

  const step = useCallback(
    (delta: number) => {
      if (index === null || total <= 1) return
      onIndexChange((index + delta + total) % total)
    },
    [index, total, onIndexChange],
  )

  useEffect(() => {
    if (!open) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "ArrowLeft") step(-1)
      else if (event.key === "ArrowRight") step(1)
    }
    window.addEventListener("keydown", onKeyDown)
    return () => window.removeEventListener("keydown", onKeyDown)
  }, [open, step])

  const fileName = artifact ? artifactFileName(artifact.rel_path) : ""

  return (
    <Dialog.Root open={open} onOpenChange={(nextOpen) => !nextOpen && onClose()}>
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/80 backdrop-blur-xs transition-opacity data-ending-style:opacity-0 data-starting-style:opacity-0" />
        <Dialog.Popup className="fixed inset-4 z-50 m-auto flex max-h-[92vh] max-w-5xl flex-col overflow-hidden rounded-2xl bg-popover text-popover-foreground shadow-2xl ring-1 ring-border outline-none sm:inset-8">
          {artifact && index !== null && (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2 border-b px-4 py-3">
                <div className="min-w-0">
                  <Dialog.Title className="truncate text-sm font-semibold">{artifactTitle(artifact)}</Dialog.Title>
                  <Dialog.Description className="truncate text-xs text-muted-foreground tabular">
                    {artifact.rel_path} · {formatBytes(artifact.size_bytes)} · {index + 1} / {total}
                  </Dialog.Description>
                </div>
                <div className="flex items-center gap-1.5">
                  <a href={blobUrl(artifact, "download")} download={fileName} className={buttonVariants({ variant: "outline", size: "sm" })}>
                    <Download data-icon="inline-start" />
                    Download
                  </a>
                  <Dialog.Close render={<Button variant="ghost" size="icon-sm" aria-label="Close preview" />}>
                    <X />
                  </Dialog.Close>
                </div>
              </div>

              <div className="relative flex min-h-0 flex-1 items-center justify-center bg-terminal p-4">
                {total > 1 && (
                  <Button
                    type="button"
                    variant="secondary"
                    size="icon"
                    onClick={() => step(-1)}
                    aria-label="Previous output"
                    className="absolute left-3 z-10 rounded-full opacity-90 shadow-md"
                  >
                    <ChevronLeft />
                  </Button>
                )}
                {isPreviewableImage(artifact.rel_path) ? (
                  <img src={blobUrl(artifact)} alt={artifactTitle(artifact)} className="max-h-[70vh] max-w-full rounded-lg object-contain" />
                ) : isPreviewableVideo(artifact.rel_path) ? (
                  <video src={blobUrl(artifact)} controls playsInline className="max-h-[70vh] max-w-full rounded-lg" />
                ) : (
                  <div className="flex flex-col items-center gap-3 rounded-xl bg-card px-8 py-10 text-center text-card-foreground">
                    <FileImage aria-hidden className="size-10 text-muted-foreground" />
                    <div className="space-y-1">
                      <p className="text-sm font-semibold">{fileName}</p>
                      <p className="text-xs text-muted-foreground">
                        {artifactExt(artifact.rel_path)} files can&apos;t be previewed in the browser. Download to open locally.
                      </p>
                    </div>
                    <a href={blobUrl(artifact, "download")} download={fileName} className={buttonVariants({ size: "sm" })}>
                      <Download data-icon="inline-start" />
                      Download {artifactExt(artifact.rel_path)}
                    </a>
                  </div>
                )}
                {total > 1 && (
                  <Button
                    type="button"
                    variant="secondary"
                    size="icon"
                    onClick={() => step(1)}
                    aria-label="Next output"
                    className="absolute right-3 z-10 rounded-full opacity-90 shadow-md"
                  >
                    <ChevronRight />
                  </Button>
                )}
              </div>
            </>
          )}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}
