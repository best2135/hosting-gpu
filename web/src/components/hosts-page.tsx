import { PlugZap } from "lucide-react"
import { useMemo } from "react"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { ActiveSessionsSection } from "@/components/active-sessions"
import { CoordinatorError } from "@/components/coordinator-error"
import { CopyCommand } from "@/components/copy-command"
import { FleetSummary } from "@/components/fleet-summary"
import { HostCard } from "@/components/host-card"
import { WelcomeBanner } from "@/components/team/welcome-banner"
import { EmptyState, Section } from "@/components/ui/section-card"
import type { HostStatus } from "@/gen/HostStatus"
import { agentSocketUrl } from "@/lib/coordinator-url"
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

export function HostsPage() {
  const dashboard = useDashboard()
  const { hosts, coordinator, retryNow } = dashboard
  const entries = useMemo(() => (hosts ? sortEntries(hosts.values()) : null), [hosts])
  const block = coordinatorBlock(dashboard)

  if (block) return <CoordinatorError block={block} onRetry={retryNow} />

  return (
    <div className="flex flex-col gap-6">
      <WelcomeBanner />
      <Skeleton data={entries} sample={sampleEntries} label="Loading hosts">
        {(entries) =>
          entries.length === 0 ? (
            <EmptyState
              size="page"
              tone="brand"
              icon={<PlugZap />}
              title="No hosts yet"
              description="A host is a friend's machine that lends its GPU to the farm. On a machine in the tailnet, run this once and it shows up here within a second."
              action={<CopyCommand text={`hosting-gpu-agent run --coordinator ${agentSocketUrl(coordinator)}`} />}
            />
          ) : (
            <HostGrid entries={entries} />
          )
        }
      </Skeleton>
    </div>
  )
}
