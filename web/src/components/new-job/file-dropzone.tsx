import { FileBox, FileCode2, FolderUp, Plus, Upload, X } from "lucide-react"
import { useRef, useState, type DragEvent, type InputHTMLAttributes } from "react"
import { Button } from "@/components/ui/button"
import { SectionCard } from "@/components/ui/section-card"
import { formatBytes } from "@/lib/format"
import { isSafeRelPath } from "@/lib/frames"
import type { InputBlobCandidate } from "@/lib/upload"
import { cn } from "@/lib/utils"
import { fileToCandidate } from "./model"

const DIRECTORY_INPUT_ATTRS = { webkitdirectory: "", directory: "" } as unknown as InputHTMLAttributes<HTMLInputElement>

export function FileDropzone({
  title,
  hint,
  accept,
  required,
  files,
  busy,
  error,
  onAddFiles,
  onRemoveFile,
  onClearAll,
}: {
  title: string
  hint: string
  accept?: string
  required: boolean
  files: readonly InputBlobCandidate[]
  busy: boolean
  error: string | null
  onAddFiles: (added: InputBlobCandidate[]) => void
  onRemoveFile: (relPath: string) => void
  onClearAll: () => void
}) {
  const fileInputRef = useRef<HTMLInputElement>(null)
  const folderInputRef = useRef<HTMLInputElement>(null)
  const [dragging, setDragging] = useState(false)
  const totalBytes = files.reduce((sum, item) => sum + item.file.size, 0)
  const empty = files.length === 0

  const addList = (list: FileList | null) => {
    if (!list || list.length === 0) return
    const added = Array.from(list, fileToCandidate)
    if (added.length > 0) onAddFiles(added)
  }

  const onDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault()
    setDragging(false)
    if (!busy) addList(event.dataTransfer.files)
  }

  return (
    <SectionCard
      title={
        <>
          {title}
          {!required && <span className="ml-1.5 text-xs font-normal text-muted-foreground">optional</span>}
        </>
      }
      description={hint}
      icon={<Upload />}
      action={
        <div className="flex items-center gap-1.5">
          <Button type="button" variant="outline" size="xs" disabled={busy} onClick={() => fileInputRef.current?.click()}>
            <Plus data-icon="inline-start" />
            Files
          </Button>
          <Button type="button" variant="outline" size="xs" disabled={busy} onClick={() => folderInputRef.current?.click()}>
            <FolderUp data-icon="inline-start" />
            Folder
          </Button>
          {!empty && (
            <Button type="button" variant="ghost" size="xs" disabled={busy} onClick={onClearAll}>
              Clear
            </Button>
          )}
        </div>
      }
    >
      {[
        { ref: fileInputRef, extra: { accept } },
        { ref: folderInputRef, extra: DIRECTORY_INPUT_ATTRS },
      ].map(({ ref, extra }, index) => (
        <input
          key={index}
          ref={ref}
          type="file"
          multiple
          disabled={busy}
          className="sr-only"
          tabIndex={-1}
          {...extra}
          onChange={(event) => {
            addList(event.target.files)
            event.target.value = ""
          }}
        />
      ))}

      <div
        onDragOver={(event) => {
          event.preventDefault()
          if (!busy) setDragging(true)
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={onDrop}
        onClick={() => {
          if (empty && !busy) fileInputRef.current?.click()
        }}
        role={empty ? "button" : undefined}
        tabIndex={empty ? 0 : undefined}
        aria-label={empty ? `Add ${title.toLowerCase()}` : undefined}
        onKeyDown={(event) => {
          if (empty && (event.key === "Enter" || event.key === " ")) {
            event.preventDefault()
            fileInputRef.current?.click()
          }
        }}
        className={cn(
          "rounded-lg border border-dashed transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/40",
          empty ? "cursor-pointer px-4 py-7 text-center" : "p-2",
          dragging
            ? "border-brand bg-brand/8"
            : error
              ? "border-destructive/60 bg-destructive/5"
              : "border-border bg-muted/30 hover:border-foreground/25",
        )}
      >
        {empty ? (
          <div className="flex flex-col items-center gap-1">
            <p className="text-sm font-medium">Drop files or a folder</p>
            <p className="text-xs text-muted-foreground">SHA-256 deduplicated: unchanged files are never re-uploaded.</p>
          </div>
        ) : (
          <>
            <div className="flex items-center justify-between px-1.5 pb-1.5 text-[11px] text-muted-foreground tabular">
              <span>
                {files.length} {files.length === 1 ? "file" : "files"}
              </span>
              <span>{formatBytes(totalBytes)}</span>
            </div>
            <ul className="max-h-48 divide-y divide-border overflow-y-auto rounded-md bg-card ring-1 ring-border">
              {files.map((item) => (
                <li key={item.relPath} className="flex items-center gap-2.5 py-1 pr-1 pl-2.5 text-xs">
                  {item.relPath.endsWith(".py") ? (
                    <FileCode2 aria-hidden className="size-3.5 shrink-0 text-status-idle-fg" />
                  ) : (
                    <FileBox aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                  )}
                  <span
                    className={cn("min-w-0 flex-1 truncate font-mono", !isSafeRelPath(item.relPath) && "text-destructive")}
                  >
                    {item.relPath}
                  </span>
                  <span className="shrink-0 text-[11px] text-muted-foreground tabular">{formatBytes(item.file.size)}</span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    disabled={busy}
                    aria-label={`Remove ${item.relPath}`}
                    onClick={() => onRemoveFile(item.relPath)}
                  >
                    <X />
                  </Button>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>

      {error && (
        <p role="alert" className="-mt-2 text-xs text-destructive">
          {error}
        </p>
      )}
    </SectionCard>
  )
}
