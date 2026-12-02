import { Check, Copy, PlugZap } from "lucide-react"
import { Fragment, useMemo, useRef, useState } from "react"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { ActiveSessionsSection } from "@/components/active-sessions"
import { CoordinatorError } from "@/components/coordinator-error"
import { HostCard } from "@/components/host-card"
import { Button } from "@/components/ui/button"
import type { HostStatus } from "@/gen/HostStatus"
import type { HostEntry } from "@/lib/hosts-store"
import { activeJobsForHost } from "@/lib/jobs-store"
import { sampleEntries } from "@/lib/samples"

const STATUS_ORDER: Record<HostStatus, number> = { busy: 0, idle: 1, paused: 2, offline: 3 }

function sortEntries(entries: Iterable<HostEntry>): HostEntry[] {
  return [...entries].sort(
    (a, b) =>
      STATUS_ORDER[a.host.status] - STATUS_ORDER[b.host.status] ||
      a.host.spec.hostname.localeCompare(b.host.spec.hostname),
  )
}

function Summary({ entries }: { entries: HostEntry[] }) {
  const counts = entries.reduce<Record<HostStatus, number>>(
    (acc, { host }) => ({ ...acc, [host.status]: acc[host.status] + 1 }),
    { idle: 0, busy: 0, paused: 0, offline: 0 },
  )
  const gpus = entries.reduce((n, { host }) => n + host.spec.gpus.length, 0)
  const parts = [
    `${entries.length} ${entries.length === 1 ? "host" : "hosts"}`,
    `${gpus} ${gpus === 1 ? "GPU" : "GPUs"}`,
    counts.busy > 0 && `${counts.busy} busy`,
    `${counts.idle} idle`,
    counts.paused > 0 && `${counts.paused} paused`,
    counts.offline > 0 && `${counts.offline} offline`,
  ].filter((part) => typeof part === "string")
  return (
    <p className="text-sm text-muted-foreground tabular">
      {parts.map((part, index) => (
        <Fragment key={part}>
          {index > 0 && " · "}
          <span className="whitespace-nowrap">{part}</span>
        </Fragment>
      ))}
    </p>
  )
}

function HostGrid({ entries }: { entries: HostEntry[] }) {
  const { silent, jobs } = useDashboard()
  return (
    <div className="flex flex-col gap-5">
      <ActiveSessionsSection />
      <div>
        <h1 className="text-2xl font-semibold tracking-tight">Hosts</h1>
        <Summary entries={entries} />
      </div>
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4">
        {entries.map((entry) => (
          <HostCard
            key={entry.host.id}
            entry={entry}
            silent={silent.has(entry.host.id)}
            activeJobs={entry.host.status === "busy" ? activeJobsForHost(jobs, entry.host.id) : undefined}
          />
        ))}
      </div>
    </div>
  )
}

const COPY_SHORTCUT = /Mac|iPhone|iPad/.test(navigator.userAgent) ? "⌘C" : "Ctrl+C"

export function JoinCommand() {
  const command = `hosting-gpu-agent run --coordinator ws://${location.hostname}:7420/api/agent`
  const commandRef = useRef<HTMLSpanElement>(null)
  const [copyState, setCopyState] = useState<"idle" | "copied" | "manual">("idle")

  // The Clipboard API exists only in secure contexts. Over plain HTTP on the tailnet,
  // select the command so the shortcut copies it.
  const selectCommand = () => {
    const node = commandRef.current
    const selection = window.getSelection()
    if (!node || !selection) return
    selection.selectAllChildren(node)
    setCopyState("manual")
  }
  const copy = () => {
    if (!navigator.clipboard) return selectCommand()
    navigator.clipboard.writeText(command).then(() => {
      setCopyState("copied")
      setTimeout(() => setCopyState("idle"), 1500)
    }, selectCommand)
  }
  return (
    <div className="flex w-full flex-col gap-1.5">
      <div className="flex w-full items-start gap-2 rounded-lg bg-muted/60 py-1.5 pr-1.5 pl-3 text-left ring-1 ring-border ring-inset">
        <code className="min-w-0 flex-1 py-1 font-mono text-xs leading-relaxed [overflow-wrap:anywhere] sm:text-sm">
          <span className="text-muted-foreground select-none">$ </span>
          <span ref={commandRef}>{command}</span>
        </code>
        <Button variant="ghost" size="icon-sm" onClick={copy} aria-label={copyState === "copied" ? "Copied" : "Copy command"}>
          {copyState === "copied" ? <Check className="text-status-idle-fg" /> : <Copy />}
        </Button>
      </div>
      <p role="status" className="text-xs text-muted-foreground empty:hidden">
        {copyState === "manual" && `Press ${COPY_SHORTCUT} to copy`}
      </p>
    </div>
  )
}

function EmptyState() {
  return (
    <div className="mx-auto flex max-w-xl flex-col items-center gap-5 py-16 text-center sm:py-24 animate-in fade-in-0 duration-300">
      <div className="grid size-14 place-items-center rounded-2xl bg-brand/12 text-brand ring-1 ring-brand/25 ring-inset">
        <PlugZap className="size-7" aria-hidden />
      </div>
      <div className="space-y-2">
        <h1 className="text-2xl font-semibold tracking-tight">No hosts yet</h1>
        <p className="text-sm text-balance text-muted-foreground">
          A host is a friend's machine that lends its GPU to the farm. On a machine in the tailnet, run this once and it
          shows up here within a second.
        </p>
      </div>
      <JoinCommand />
    </div>
  )
}

export function HostsPage() {
  const dashboard = useDashboard()
  const { hosts, retryNow } = dashboard
  const entries = useMemo(() => (hosts ? sortEntries(hosts.values()) : null), [hosts])
  const block = coordinatorBlock(dashboard)

  if (block) return <CoordinatorError block={block} onRetry={retryNow} />

  return (
    <Skeleton data={entries} sample={sampleEntries} label="Loading hosts">
      {(entries) => (entries.length === 0 ? <EmptyState /> : <HostGrid entries={entries} />)}
    </Skeleton>
  )
}
