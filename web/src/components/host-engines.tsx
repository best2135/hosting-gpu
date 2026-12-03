import { LoaderCircle, Plus, Trash2, TriangleAlert } from "lucide-react"
import { useRef, useState, type FormEvent } from "react"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog"
import { Field } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import type { Engine } from "@/gen/Engine"
import type { EngineInstall } from "@/gen/EngineInstall"
import type { Host } from "@/gen/Host"
import { addEngine, removeEngine } from "@/lib/api"
import {
  cleanEnginePath,
  ENGINE_LABEL,
  ENGINES,
  enginePathPlaceholder,
  hostPlatform,
  SOURCE_LABEL,
  SOURCE_TITLE,
} from "@/lib/engines"
import { cn } from "@/lib/utils"

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

function Spinner() {
  return <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
}

function installName(install: EngineInstall): string {
  const version = install.version === "unknown" ? "(version unknown)" : install.version
  return `${ENGINE_LABEL[install.engine]} ${version}`.trim()
}

export function EngineList({ host, canEdit }: { host: Host; canEdit: boolean }) {
  if (host.spec.engines.length === 0) {
    return <p className="py-1.5 text-sm text-muted-foreground">No engines found on this host.</p>
  }
  return (
    <ul className="divide-y divide-border">
      {host.spec.engines.map((install) => (
        <li key={install.path} className="flex items-start gap-2 py-2 text-sm">
          <div className="flex min-w-0 flex-1 flex-col">
            <span className="flex flex-wrap items-center gap-x-1.5 font-medium">
              <span className="tabular">{installName(install)}</span>
              <span
                title={SOURCE_TITLE[install.source]}
                className={cn(
                  "rounded px-1 py-px text-[10px] font-medium",
                  install.source === "custom" ? "bg-brand/8 text-brand ring-1 ring-brand/15 ring-inset" : "bg-muted text-muted-foreground",
                )}
              >
                {SOURCE_LABEL[install.source]}
              </span>
            </span>
            <span className="font-mono text-xs break-all text-muted-foreground">{install.path}</span>
          </div>
          {canEdit && install.source === "custom" && <RemoveEngineButton host={host} install={install} />}
        </li>
      ))}
    </ul>
  )
}

function RemoveEngineButton({ host, install }: { host: Host; install: EngineInstall }) {
  const [open, setOpen] = useState(false)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const name = installName(install)

  const remove = async () => {
    setPending(true)
    setError(null)
    try {
      await removeEngine(host.id, install.path)
      setOpen(false)
    } catch (e) {
      setError(message(e))
    } finally {
      setPending(false)
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next: boolean) => {
        setOpen(next)
        if (next) setError(null)
      }}
    >
      <DialogTrigger render={<Button variant="ghost" size="icon-sm" className="-mr-1 text-muted-foreground" aria-label={`Remove ${name}`} />}>
        <Trash2 />
      </DialogTrigger>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>Remove {name}?</DialogTitle>
          <DialogDescription>
            {host.spec.hostname} stops offering it for jobs. Nothing is deleted from the disk, and you can add the path again later.
          </DialogDescription>
        </DialogHeader>
        <p className="rounded-lg bg-muted px-3 py-2 font-mono text-xs break-all text-muted-foreground">{install.path}</p>
        {error && (
          <p role="alert" className="flex items-start gap-1.5 text-xs text-destructive">
            <TriangleAlert className="mt-px size-3.5 shrink-0" aria-hidden /> {error}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="outline" onClick={() => setOpen(false)}>
            Cancel
          </Button>
          <Button variant="destructive" onClick={remove} disabled={pending}>
            {pending ? <Spinner /> : <Trash2 data-icon="inline-start" />}
            {pending ? "Removing…" : "Remove"}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}

export function AddEngineDialog({ host }: { host: Host }) {
  const [open, setOpen] = useState(false)
  const [engine, setEngine] = useState<Engine>("blender")
  const [path, setPath] = useState("")
  const [version, setVersion] = useState("")
  const latestRequest = useRef(0)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const platform = hostPlatform(host.spec.os)
  const offline = host.status === "offline"
  const hostname = host.spec.hostname

  const changeOpen = (next: boolean) => {
    if (!next) {
      latestRequest.current += 1
      setPending(false)
    }
    setError(null)
    setOpen(next)
  }

  const submit = async (event: FormEvent) => {
    event.preventDefault()
    if (pending || offline) return
    const cleaned = cleanEnginePath(path)
    setPath(cleaned)
    if (!cleaned) {
      setError(`Paste the path to ${ENGINE_LABEL[engine]} or the folder it's installed in.`)
      return
    }
    const request = ++latestRequest.current
    setPending(true)
    setError(null)
    try {
      await addEngine(host.id, engine, cleaned, version.trim() || undefined)
      if (request !== latestRequest.current) return
      changeOpen(false)
      setPath("")
      setVersion("")
    } catch (e) {
      if (request === latestRequest.current) {
        setError(message(e))
        setPending(false)
      }
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={changeOpen}
    >
      <DialogTrigger
        render={
          <Button
            variant="outline"
            size="sm"
            disabled={offline}
            focusableWhenDisabled
            title={offline ? "The host is offline" : undefined}
            className="data-disabled:cursor-default"
          />
        }
      >
        <Plus data-icon="inline-start" />
        Add engine
      </DialogTrigger>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Add an engine</DialogTitle>
          <DialogDescription>
            For an install {hostname} didn't find on its own. Its agent checks the path before offering it for jobs.
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={submit} className="flex flex-col gap-4">
          <Field label="Engine">
            <ToggleGroup
              variant="outline"
              size="sm"
              spacing={0}
              value={[engine]}
              onValueChange={(next: string[]) => {
                const picked = ENGINES.find((e) => e === next[0])
                if (picked) {
                  setEngine(picked)
                  setError(null)
                }
              }}
              aria-label="Engine"
              className="w-full"
            >
              {ENGINES.map((e) => (
                <ToggleGroupItem key={e} value={e} className="flex-1 px-2.5 aria-pressed:bg-foreground/12 aria-pressed:text-foreground">
                  {ENGINE_LABEL[e]}
                </ToggleGroupItem>
              ))}
            </ToggleGroup>
          </Field>
          <Field
            label={`Path on ${hostname}`}
            htmlFor="engine-path"
            error={error}
            hint={
              platform === "windows"
                ? "In Explorer, Shift+right-click the file, then Copy as path. An install folder works too."
                : "The executable, or the folder it's installed in."
            }
          >
            <Input
              id="engine-path"
              value={path}
              onChange={(e) => {
                setPath(e.target.value)
                setError(null)
              }}
              placeholder={enginePathPlaceholder(engine, platform)}
              aria-invalid={error ? true : undefined}
              autoComplete="off"
              spellCheck={false}
              className="font-mono text-xs"
            />
          </Field>
          <Field label="Version (if not detected)" htmlFor="engine-version">
            <Input
              id="engine-version"
              value={version}
              onChange={(e) => setVersion(e.target.value)}
              autoComplete="off"
              spellCheck={false}
            />
          </Field>
          {offline && <p className="text-xs text-muted-foreground">The host is offline. Engines can be added once it's back.</p>}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="outline" onClick={() => changeOpen(false)}>
              Cancel
            </Button>
            <Button type="submit" disabled={pending || offline}>
              {pending ? <Spinner /> : <Plus data-icon="inline-start" />}
              {pending ? `Checking on ${hostname}…` : "Add engine"}
            </Button>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  )
}
