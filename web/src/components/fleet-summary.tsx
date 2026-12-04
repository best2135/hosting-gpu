import { Activity, Cpu, Layers3, Server } from "lucide-react"
import type { ReactNode } from "react"
import { RollingNumber } from "@/components/ui/rolling-number"
import { surface } from "@/components/ui/section-card"
import type { FleetStats } from "@/lib/fleet"
import { formatBytes } from "@/lib/format"
import { cn } from "@/lib/utils"

function Kpi({
  icon,
  label,
  value,
  detail,
  meter,
}: {
  icon: ReactNode
  label: string
  value: ReactNode
  detail: ReactNode
  meter?: number
}) {
  return (
    <div className="flex min-w-0 flex-col gap-1 p-4">
      <span className="flex items-center gap-1.5 text-xs text-muted-foreground [&_svg]:size-3.5">
        {icon}
        {label}
      </span>
      <span className="text-2xl font-semibold tracking-tight tabular">{value}</span>
      <span className="truncate text-xs text-muted-foreground tabular">{detail}</span>
      {meter !== undefined && (
        <div aria-hidden className="mt-1 h-1 overflow-hidden rounded-full bg-muted">
          <div className="h-full rounded-full bg-brand transition-[width] duration-500" style={{ width: `${Math.min(100, meter)}%` }} />
        </div>
      )}
    </div>
  )
}

export function FleetSummary({ stats, sessions }: { stats: FleetStats; sessions: number }) {
  const vramPct = stats.vramTotal > 0 ? (stats.vramUsed / stats.vramTotal) * 100 : 0
  const batchJobs = Math.max(0, stats.jobsRunning - sessions)
  const gpuPct = stats.gpusOnline > 0 ? (stats.gpusInUse / stats.gpusOnline) * 100 : 0
  return (
    <section
      aria-label="Fleet summary"
      className={cn(
        surface,
        "grid grid-cols-2 divide-border lg:grid-cols-4 lg:divide-x [&>*:nth-child(-n+2)]:max-lg:border-b [&>*:nth-child(odd)]:max-lg:border-r",
      )}
    >
      <Kpi
        icon={<Server />}
        label="Hosts online"
        value={
          <>
            <RollingNumber value={stats.hostsOnline} />
            <span className="text-base font-medium text-muted-foreground">/{stats.hostsTotal}</span>
          </>
        }
        detail={[`${stats.hostsBusy} busy`, stats.hostsPaused > 0 && `${stats.hostsPaused} paused`].filter(Boolean).join(" · ")}
      />
      <Kpi
        icon={<Cpu />}
        label="GPUs in use"
        value={
          <>
            <RollingNumber value={stats.gpusInUse} />
            <span className="text-base font-medium text-muted-foreground">/{stats.gpusOnline}</span>
          </>
        }
        detail={`${Math.round(gpuPct)}% of online GPUs busy`}
        meter={gpuPct}
      />
      <Kpi
        icon={<Layers3 />}
        label="VRAM pool"
        value={formatBytes(stats.vramTotal, 0)}
        detail={`${formatBytes(stats.vramUsed)} in use · ${Math.round(vramPct)}%`}
        meter={vramPct}
      />
      <Kpi
        icon={<Activity />}
        label="Active work"
        value={<RollingNumber value={stats.jobsRunning} />}
        detail={[
          `${batchJobs} ${batchJobs === 1 ? "job" : "jobs"}`,
          `${sessions} ${sessions === 1 ? "session" : "sessions"}`,
          stats.jobsQueued > 0 && `${stats.jobsQueued} queued`,
        ]
          .filter(Boolean)
          .join(" · ")}
      />
    </section>
  )
}
