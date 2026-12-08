import { AgentBuild } from "@/components/agent-build"
import { memo, useMemo } from "react"
import { Link } from "react-router"
import { GpuSparkline } from "@/components/charts/gpu-sparkline"
import { StaleNote } from "@/components/stale-note"
import { StatusBadge } from "@/components/status-badge"
import { surface } from "@/components/ui/section-card"
import { UsageBar } from "@/components/usage-bar"
import { WorkloadIcon } from "@/components/workload-badge"
import type { Engine } from "@/gen/Engine"
import type { Job } from "@/gen/Job"
import { formatAgo, formatBytes, formatPct, formatTemp, formatWatts } from "@/lib/format"
import type { HostEntry } from "@/lib/hosts-store"
import { gpuSummary, maxGpuTemp, meanGpuUtil, totalGpuPower, totalVram, usedVram, utilSeries } from "@/lib/telemetry"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { hostCapabilityPills, jobProgress } from "@/lib/workloads"

const ENGINE_SHORT: Record<Engine, string> = {
  blender: "Blender",
  unreal: "UE5",
  unity: "Unity",
}

function LastSeen({ at }: { at: number }) {
  const now = useNow(15_000)
  return <>Last seen {formatAgo(at, now)}</>
}

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="min-w-0 px-2.5 first:pl-0 last:pr-0">
      <dt className="text-[11px] text-muted-foreground">{label}</dt>
      <dd className="mt-0.5 truncate text-[13px] font-medium tabular">{value}</dd>
    </div>
  )
}

export const HostCard = memo(function HostCard({
  entry,
  silent,
  activeJobs = [],
}: {
  entry: HostEntry
  silent: boolean
  activeJobs?: readonly Job[]
}) {
  const { host, ring } = entry
  const offline = host.status === "offline"
  const latest = offline ? undefined : ring.at(-1)
  const series = useMemo(() => utilSeries(ring), [ring])
  const vramTotal = totalVram(host.spec)
  const vramUsed = latest ? usedVram(latest) : 0
  const util = latest ? meanGpuUtil(latest) : null
  const primaryJob = host.status === "busy" ? activeJobs[0] : undefined
  const capabilityPills = useMemo(() => hostCapabilityPills(host), [host])
  const engineNames = useMemo(
    () => [...new Set(host.spec.engines.map((install) => ENGINE_SHORT[install.engine]))],
    [host.spec.engines],
  )

  return (
    <div
      className={cn(
        surface,
        "group/host relative flex flex-col gap-3.5 p-4",
        "animate-in duration-300 fade-in-0 slide-in-from-bottom-1",
        "transition-[box-shadow,background-color] hover:ring-foreground/20 has-[>div>div>h2>a:focus-visible]:ring-3 has-[>div>div>h2>a:focus-visible]:ring-ring/50",
        offline && "bg-card/60 shadow-none",
      )}
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <h2 className={cn("truncate text-base font-semibold tracking-tight", offline && "text-muted-foreground")}>
            <Link to={`/hosts/${host.id}`} className="outline-none after:absolute after:inset-0">
              {host.spec.hostname}
            </Link>
          </h2>
          <p className="truncate text-xs text-muted-foreground">
            {host.owner} · {gpuSummary(host.spec)}
          </p>
        </div>
        <StatusBadge status={host.status} />
      </div>

      <AgentBuild host={host} />

      {primaryJob && (
        <Link
          to={`/jobs/${primaryJob.id}`}
          className="relative z-10 -mt-0.5 flex items-center gap-2 rounded-lg bg-status-busy/8 px-2.5 py-1.5 text-xs text-status-busy-fg ring-1 ring-status-busy/20 ring-inset transition-colors outline-none hover:bg-status-busy/14 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <WorkloadIcon engine={primaryJob.spec.engine} />
          <span className="min-w-0 flex-1 truncate font-medium">
            {primaryJob.name}
            {activeJobs.length > 1 ? ` +${activeJobs.length - 1}` : ""}
          </span>
          <span className="shrink-0 tabular">
            {jobProgress(primaryJob).shortLabel}
          </span>
        </Link>
      )}

      <div className={cn("flex flex-col gap-1 overflow-hidden rounded-lg bg-muted/50 pt-2 ring-1 ring-border/60 ring-inset", silent && "opacity-60")} skullet-block="">
        <div className="flex items-baseline justify-between px-2.5 text-xs text-muted-foreground">
          <span>GPU</span>
          <span className="font-semibold text-foreground tabular">{formatPct(util)}</span>
        </div>
        <div className="h-12">
          <GpuSparkline data={series} muted={offline || silent || host.status === "paused"} />
        </div>
      </div>

      <UsageBar
        className={cn(silent && "opacity-60")}
        label="VRAM"
        used={vramUsed}
        total={vramTotal}
        valueText={latest ? `${formatBytes(vramUsed)} / ${formatBytes(vramTotal)}` : `— / ${formatBytes(vramTotal)}`}
      />

      <dl className={cn("grid grid-cols-4 divide-x divide-border", silent && "opacity-60")}>
        <Stat label="Temp" value={latest ? formatTemp(maxGpuTemp(latest)) : "—"} />
        <Stat label="Power" value={latest ? formatWatts(totalGpuPower(latest)) : "—"} />
        <Stat label="CPU" value={latest ? formatPct(latest.cpu_util_pct) : "—"} />
        <Stat label="RAM" value={latest ? formatBytes(latest.ram_used_bytes, 0) : "—"} />
      </dl>

      {(engineNames.length > 0 || capabilityPills.length > 0) && (
        <div className="flex flex-wrap items-center gap-1 border-t border-border pt-3">
          {engineNames.map((label) => (
            <span
              key={label}
              className="inline-flex items-center rounded-md bg-brand/8 px-1.5 py-0.5 text-[10px] font-medium text-brand ring-1 ring-brand/15 ring-inset"
            >
              {label}
            </span>
          ))}
          {capabilityPills.map((pill) => (
            <span
              key={pill.id}
              className="inline-flex items-center rounded-md bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground"
            >
              {pill.label}
            </span>
          ))}
        </div>
      )}

      {offline && (
        <p className="-mt-1 text-xs text-muted-foreground">
          <LastSeen at={host.last_seen} />
        </p>
      )}
      {silent && <StaleNote heardAt={entry.heardAt} className="-mt-1" />}
    </div>
  )
})
