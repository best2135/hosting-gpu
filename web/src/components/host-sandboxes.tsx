import { LoaderCircle, Trash2, TriangleAlert } from "lucide-react"
import { useState } from "react"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import type { Host } from "@/gen/Host"
import type { Sandbox } from "@/gen/Sandbox"
import type { SandboxList } from "@/gen/SandboxList"
import { HttpError, useJson } from "@/lib/api"
import { formatAgo, formatBytes } from "@/lib/format"
import { useNow } from "@/lib/use-now"

async function send(url: string, init: RequestInit): Promise<void> {
  const response = await fetch(url, init)
  if (!response.ok) throw new HttpError(response, (await response.text()).trim())
}

function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

/** The host owner's view of the sandboxes on their host: turn them off, or close any of them. */
export function HostSandboxes({ host }: { host: Host }) {
  const { remote, refresh } = useJson<SandboxList>("/api/sandboxes")
  const [pending, setPending] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const now = useNow(60_000)

  if (remote.status === "loading") return <p className="text-sm text-muted-foreground">Loading sandboxes…</p>
  if (remote.status === "error") return <p className="text-sm text-destructive">Couldn't load sandboxes: {remote.message}</p>

  const enabled = !remote.data.disabled_hosts.includes(host.id)
  const sandboxes = remote.data.sandboxes.filter((sandbox) => sandbox.host === host.id)

  const act = async (key: string, url: string, init: RequestInit) => {
    setPending(key)
    setError(null)
    try {
      await send(url, init)
      refresh()
    } catch (e) {
      setError(message(e))
    } finally {
      setPending(null)
    }
  }
  const toggle = (next: boolean) =>
    act("toggle", `/api/hosts/${encodeURIComponent(host.id)}/sandboxes`, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ enabled: next }),
    })
  const close = (sandbox: Sandbox) => act(sandbox.id, `/api/sandboxes/${encodeURIComponent(sandbox.id)}`, { method: "DELETE" })

  return (
    <div className="flex flex-col gap-3">
      <label className="flex items-center justify-between gap-3 text-sm">
        <span>
          Allow sandboxes
          <span className="block text-xs text-muted-foreground">Members' AI agents can open isolated containers here.</span>
        </span>
        <Switch checked={enabled} disabled={pending === "toggle"} onCheckedChange={(next: boolean) => toggle(next)} />
      </label>
      {sandboxes.length === 0 ? (
        <p className="border-t border-border pt-2 text-sm text-muted-foreground">No sandboxes on this host.</p>
      ) : (
        <ul className="divide-y divide-border border-t border-border">
          {sandboxes.map((sandbox) => (
            <li key={sandbox.id} className="flex items-start gap-2 py-2 text-sm">
              <div className="flex min-w-0 flex-1 flex-col">
                <span className="font-medium">
                  {sandbox.name} <span className="font-normal text-muted-foreground">· {sandbox.owner}</span>
                </span>
                <span className="font-mono text-xs break-all text-muted-foreground">{sandbox.spec.image}</span>
                <span className="text-xs text-muted-foreground tabular">
                  {formatBytes(sandbox.spec.memory_bytes, 0)} · {sandbox.spec.cpus} CPUs{sandbox.spec.use_gpu ? " · GPU" : ""} · used{" "}
                  {formatAgo(sandbox.last_used_at, now)}
                </span>
              </div>
              <Button
                variant="ghost"
                size="icon-sm"
                className="-mr-1 text-muted-foreground"
                aria-label={`Close ${sandbox.name} and delete its files`}
                title="Close and delete its files"
                disabled={pending === sandbox.id}
                onClick={() => close(sandbox)}
              >
                {pending === sandbox.id ? <LoaderCircle className="animate-spin motion-reduce:animate-none" /> : <Trash2 />}
              </Button>
            </li>
          ))}
        </ul>
      )}
      {error && (
        <p role="alert" className="flex items-start gap-1.5 text-xs text-destructive">
          <TriangleAlert className="mt-px size-3.5 shrink-0" aria-hidden /> {error}
        </p>
      )}
    </div>
  )
}
