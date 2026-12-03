import { ArrowRight, Cpu, UsersRound } from "lucide-react"
import { memo, useEffect, useMemo } from "react"
import { Link } from "react-router"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { CoordinatorError } from "@/components/coordinator-error"
import { InviteDialog } from "@/components/team/invite-dialog"
import { MemberAvatar } from "@/components/team/member-avatar"
import { Button } from "@/components/ui/button"
import { EmptyState, surface } from "@/components/ui/section-card"
import type { Host } from "@/gen/Host"
import type { Member } from "@/gen/Member"
import { useJson } from "@/lib/api"
import { formatAgo } from "@/lib/format"
import { sampleHost } from "@/lib/samples"
import { memberRows, missingOwners, type MemberRow } from "@/lib/team"
import { gpuSummary } from "@/lib/telemetry"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"

const ACTIVE_FOR_MS = 2 * 60_000
const MEMBERS_REFRESH_MS = 30_000

const DOT: Record<Host["status"], string> = {
  busy: "bg-status-busy",
  idle: "bg-status-idle",
  paused: "bg-status-paused",
  offline: "bg-status-offline",
}

const sampleRows: MemberRow[] = Array.from({ length: 4 }, (_, i) => ({
  member: {
    login: `friend${i}@github`,
    display_name: "Friend Name",
    profile_pic_url: null,
    first_seen_ms: 0,
    last_seen_ms: 0,
  },
  isMe: i === 0,
  hosts: i % 2 === 0 ? [sampleHost] : [],
  gpuModels: ["RTX 4090"],
  gpuCount: 1,
  onlineHosts: 1,
  activeJobs: 1,
  totalJobs: 4,
}))

function Seen({ member }: { member: Member }) {
  const now = useNow(30_000)
  const active = now - member.last_seen_ms < ACTIVE_FOR_MS
  const joined = new Date(member.first_seen_ms).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" })
  return (
    <span className="inline-flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground" title={`Joined ${joined}`}>
      {active && <span aria-hidden className="size-1.5 rounded-full bg-status-idle" />}
      {active ? "Active now" : `Seen ${formatAgo(member.last_seen_ms, now)}`}
    </span>
  )
}

function Stat({ label, value, detail }: { label: string; value: number; detail?: string }) {
  return (
    <div className="min-w-0">
      <dt className="text-[11px] text-muted-foreground">{label}</dt>
      <dd className="mt-0.5 truncate text-sm font-medium tabular">
        {value}
        {detail && <span className="ml-1 text-xs font-normal text-muted-foreground">{detail}</span>}
      </dd>
    </div>
  )
}

function HostLink({ host }: { host: Host }) {
  const note = host.status === "paused" ? "Paused" : host.status === "offline" ? "Offline" : null
  return (
    <li>
      <Link
        to={`/hosts/${host.id}`}
        className="group/host flex min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-sm transition-colors outline-none hover:bg-muted/70 focus-visible:ring-3 focus-visible:ring-ring/40"
      >
        <span aria-hidden className={cn("size-1.5 shrink-0 rounded-full", DOT[host.status])} />
        <span className={cn("truncate font-medium", host.status === "offline" && "text-muted-foreground")}>
          {host.spec.hostname}
        </span>
        {note && <span className="shrink-0 text-xs text-muted-foreground">{note}</span>}
        <span className="ml-auto truncate pl-2 text-xs text-muted-foreground">{gpuSummary(host.spec)}</span>
      </Link>
    </li>
  )
}

const MemberCard = memo(function MemberCard({ row }: { row: MemberRow }) {
  const { member, isMe, hosts } = row
  return (
    <article className={cn(surface, "flex flex-col gap-4 p-4 sm:p-5", isMe && "ring-brand/30")}>
      <header className="flex items-start gap-3">
        <MemberAvatar login={member.login} name={member.display_name} src={member.profile_pic_url} />
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
            <h2 className="truncate text-[15px] font-semibold tracking-tight">{member.display_name}</h2>
            {isMe && (
              <span className="rounded-full bg-brand/12 px-1.5 py-px text-[11px] font-semibold text-brand ring-1 ring-brand/25 ring-inset">
                You
              </span>
            )}
          </div>
          <p className="truncate text-xs text-muted-foreground">{member.login}</p>
        </div>
        <Seen member={member} />
      </header>
      <dl className="grid grid-cols-3 gap-3 border-y py-3">
        <Stat label="Hosts" value={hosts.length} detail={hosts.length > 0 ? `${row.onlineHosts} online` : undefined} />
        <Stat label="GPUs" value={row.gpuCount} />
        <Stat label="Jobs" value={row.totalJobs} detail={row.activeJobs > 0 ? `${row.activeJobs} active` : undefined} />
      </dl>
      {hosts.length > 0 ? (
        <ul className="-mx-2 -my-1 flex flex-col">
          {hosts.map((host) => (
            <HostLink key={host.id} host={host} />
          ))}
        </ul>
      ) : isMe ? (
        <Link
          to="/welcome"
          className="inline-flex items-center gap-1.5 self-start text-sm font-medium text-brand underline-offset-4 hover:underline"
        >
          Share your GPU
          <ArrowRight className="size-3.5" />
        </Link>
      ) : (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Cpu className="size-3.5" aria-hidden />
          Not sharing a machine
        </p>
      )}
    </article>
  )
})

function MemberGrid({ rows }: { rows: MemberRow[] }) {
  return (
    <div className="grid grid-cols-1 gap-4 lg:grid-cols-2 2xl:grid-cols-3">
      {rows.map((row) => (
        <MemberCard key={row.member.login} row={row} />
      ))}
    </div>
  )
}

export function TeamPage() {
  const dashboard = useDashboard()
  const { hosts, jobs, me, retryNow } = dashboard
  const { remote: members, retry, refresh } = useJson<Member[]>("/api/members")
  const myLogin = me.status === "ok" ? me.data.login : null
  const hostList = useMemo(() => (hosts ? [...hosts.values()].map((entry) => entry.host) : null), [hosts])
  const rows = useMemo(
    () =>
      members.status === "ok" && hostList ? memberRows(members.data, hostList, jobs.jobs?.values() ?? [], myLogin) : null,
    [members, hostList, jobs.jobs, myLogin],
  )

  // Someone who joins while this page is open shows up on the next refresh, on focus, or as soon as a host they own appears.
  useEffect(() => {
    const timer = setInterval(refresh, MEMBERS_REFRESH_MS)
    window.addEventListener("focus", refresh)
    return () => {
      clearInterval(timer)
      window.removeEventListener("focus", refresh)
    }
  }, [refresh])
  const missing = members.status === "ok" && hostList ? missingOwners(members.data, hostList).join("\n") : ""
  useEffect(() => {
    if (missing) refresh()
  }, [missing, refresh])
  const block = coordinatorBlock(dashboard)
  if (block) return <CoordinatorError block={block} onRetry={retryNow} />

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight">Team</h1>
          <p className="text-sm text-muted-foreground">
            {rows
              ? `${rows.length} ${rows.length === 1 ? "person" : "people"} on the tailnet, each signed in with Tailscale.`
              : "Everyone on the tailnet, each signed in with Tailscale."}
          </p>
        </div>
        <InviteDialog />
      </div>
      {members.status === "error" ? (
        <EmptyState
          tone="destructive"
          icon={<UsersRound />}
          title="Couldn't load the team"
          description={members.message}
          action={<Button onClick={retry}>Try again</Button>}
        />
      ) : (
        <Skeleton data={rows} sample={sampleRows} label="Loading team">
          {(rows) =>
            rows.length <= 1 ? (
              <div className="flex flex-col gap-4">
                <MemberGrid rows={rows} />
                <EmptyState
                  tone="brand"
                  icon={<UsersRound />}
                  title="Just you so far"
                  description="Invite a friend and their GPUs and jobs show up here once they open the dashboard."
                />
              </div>
            ) : (
              <MemberGrid rows={rows} />
            )
          }
        </Skeleton>
      )}
    </div>
  )
}
