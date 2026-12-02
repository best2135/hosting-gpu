import { Check, Copy, PlugZap } from "lucide-react"
import { useMemo, useRef, useState } from "react"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { ActiveSessionsSection } from "@/components/active-sessions"
import { CoordinatorError } from "@/components/coordinator-error"
import { FleetSummary } from "@/components/fleet-summary"
import { HostCard } from "@/components/host-card"
import { Button } from "@/components/ui/button"
import { EmptyState, Section } from "@/components/ui/section-card"
import type { HostStatus } from "@/gen/HostStatus"
import { fleetStats } from "@/lib/fleet"
import type { HostEntry } from "@/lib/hosts-store"
import { activeJobsForHost, activeSessions } from "@/lib/jobs-store"
import { sampleEntries } from "@/lib/samples"

const STATUS_ORDER: Record<HostStatus, number> = { busy: 0, idle: 1, paused: 2, offline: 3 }

function sortEntries(entries: Iterable<HostEntry>): HostEntry[] {
  return [...entries].sort(
    (a, b) =>
      STATUS_ORDER[a.host.status] - STATUS_ORDER[b.host.status] ||
      a.host.spec.hostname.localeCompare(b.host.spec.hostname),
  )
}

function HostGrid({ entries }: { entries: HostEntry[] }) {
  const { silent, jobs } = useDashboard()
  const stats = useMemo(() => fleetStats(entries, jobs.jobs?.values() ?? null), [entries, jobs.jobs])
  const sessions = useMemo(() => activeSessions(jobs).length, [jobs])
  return (
    <div className="flex flex-col gap-6">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight">Fleet</h1>
        <p className="text-sm text-muted-foreground">Friend GPUs on the tailnet, live.</p>
      </div>
      <FleetSummary stats={stats} sessions={sessions} />
      <ActiveSessionsSection />
      <Section title="Hosts" count={entries.length}>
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
      </Section>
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
      <div className="flex w-full items-start gap-2 rounded-lg bg-terminal py-1.5 pr-1.5 pl-3 text-left text-terminal-foreground ring-1 ring-border">
        <code className="min-w-0 flex-1 py-1 font-mono text-xs leading-relaxed [overflow-wrap:anywhere] sm:text-sm">
          <span className="text-terminal-foreground/50 select-none">$ </span>
          <span ref={commandRef}>{command}</span>
        </code>
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={copy}
          aria-label={copyState === "copied" ? "Copied" : "Copy command"}
          className="text-terminal-foreground/75 hover:bg-white/10 hover:text-terminal-foreground"
        >
          {copyState === "copied" ? <Check className="text-status-idle" /> : <Copy />}
        </Button>
      </div>
      <p role="status" className="text-xs text-muted-foreground empty:hidden">
        {copyState === "manual" && `Press ${COPY_SHORTCUT} to copy`}
      </p>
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
      {(entries) =>
        entries.length === 0 ? (
          <EmptyState
            size="page"
            tone="brand"
            icon={<PlugZap />}
            title="No hosts yet"
            description="A host is a friend's machine that lends its GPU to the farm. On a machine in the tailnet, run this once and it shows up here within a second."
            action={<JoinCommand />}
          />
        ) : (
          <HostGrid entries={entries} />
        )
      }
    </Skeleton>
  )
}
