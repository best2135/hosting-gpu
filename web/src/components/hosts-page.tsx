import { PlugZap, Plus } from "lucide-react"
import { Link } from "react-router"
import { useMemo } from "react"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { ActiveSessionsSection } from "@/components/active-sessions"
import { CoordinatorError } from "@/components/coordinator-error"
import { FleetSummary } from "@/components/fleet-summary"
import { HostCard } from "@/components/host-card"
import { buttonVariants } from "@/components/ui/button"
import { AgentInstall } from "@/components/team/agent-install"
import { WelcomeBanner } from "@/components/team/welcome-banner"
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
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Fleet</h1>
          <p className="text-sm text-muted-foreground">Friend GPUs on the tailnet, live.</p>
        </div>
        <Link to="/welcome" className={buttonVariants({ variant: "outline" })}>
          <Plus data-icon="inline-start" />
          Add a machine
        </Link>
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
  const { hosts, retryNow } = dashboard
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
              description="A host is a friend's machine that lends its GPU to the farm. On a machine in the tailnet, run the installer once. It shows up here within seconds and comes back after every reboot."
              action={<AgentInstall className="w-full" />}
            />
          ) : (
            <HostGrid entries={entries} />
          )
        }
      </Skeleton>
    </div>
  )
}
