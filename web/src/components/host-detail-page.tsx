import { ArrowLeft, Cpu, HardDrive, LoaderCircle, MemoryStick, Pause, Play, SearchX, TriangleAlert } from "lucide-react"
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { Link, useParams } from "react-router"
import { Skeleton } from "skullet/react"
import { coordinatorBlock, useDashboard } from "@/app/dashboard-context"
import { MetricChart } from "@/components/charts/metric-chart"
import { CoordinatorError } from "@/components/coordinator-error"
import { StaleNote } from "@/components/stale-note"
import { StatusBadge } from "@/components/status-badge"
import { WorkloadIcon } from "@/components/workload-badge"
import { Button } from "@/components/ui/button"
import { surface } from "@/components/ui/section-card"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import type { Engine } from "@/gen/Engine"
import type { Host } from "@/gen/Host"
import type { Telemetry } from "@/gen/Telemetry"
import type { TelemetryRollup } from "@/gen/TelemetryRollup"
import { setHostPaused, useJson } from "@/lib/api"
import { formatAgo, formatBytes, formatMhz } from "@/lib/format"
import type { HostEntry } from "@/lib/hosts-store"
import { activeJobsForHost } from "@/lib/jobs-store"
import { sampleEntry, sampleHost } from "@/lib/samples"
import { historyRows, liveRows, METRICS, seriesColor, seriesFor, type Metric } from "@/lib/series"
import { gpuSummary } from "@/lib/telemetry"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { hostCapabilityPills, jobProgress, WORKLOAD_META } from "@/lib/workloads"

const RANGES = [
  { id: "1h", label: "1h", minutes: 60 },
  { id: "24h", label: "24h", minutes: 1440 },
  { id: "7d", label: "7d", minutes: 10080 },
] as const
type RangeId = (typeof RANGES)[number]["id"]

const ENGINE_LABEL: Record<Engine, string> = { blender: "Blender", unreal: "Unreal Engine", unity: "Unity" }

function Section({ title, action, children, className }: { title: string; action?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={cn("flex flex-col gap-3", className)}>
      <div className="flex min-h-8 items-center justify-between gap-3">
        <h2 className="text-sm font-semibold tracking-tight">{title}</h2>
        {action}
      </div>
      {children}
    </section>
  )
}

function Panel({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn(surface, "p-4", className)}>{children}</div>
}

const CONFIRM_TIMEOUT_MS = 10_000

/**
 * The coordinator answers 202 once it has asked the agent. The control stays pending,
 * still focusable, until a host update shows the new status.
 */
function PauseControl({ host }: { host: Host }) {
  /** The paused state requested and not yet confirmed. */
  const [requested, setRequested] = useState<boolean | null>(null)
  const [error, setError] = useState<string | null>(null)
  /** Only the latest request may report a failure. */
  const latestRequest = useRef(0)
  const paused = host.status === "paused"
  const offline = host.status === "offline"

  // A host update settles the request during render, before the old label can paint.
  if (requested !== null && (offline || paused === requested)) {
    setRequested(null)
    if (offline) setError("The host went offline before it confirmed.")
  }

  useEffect(() => {
    if (requested === null) return
    const timer = setTimeout(() => {
      setRequested(null)
      setError("The host didn't confirm within 10 seconds. Try again.")
    }, CONFIRM_TIMEOUT_MS)
    return () => clearTimeout(timer)
  }, [requested])

  const pending = requested !== null
  const toggle = () => {
    setRequested(!paused)
    setError(null)
    const request = ++latestRequest.current
    setHostPaused(host.id, !paused).catch((e: unknown) => {
      if (request !== latestRequest.current) return
      setRequested(null)
      setError(e instanceof Error ? e.message : String(e))
    })
  }
  return (
    <div className="flex flex-col items-start gap-1 sm:items-end">
      <Button
        variant={paused ? "default" : "outline"}
        onClick={toggle}
        disabled={pending || offline}
        focusableWhenDisabled
        className="data-disabled:cursor-default data-disabled:opacity-60"
      >
        {pending ? (
          <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
        ) : paused ? (
          <Play data-icon="inline-start" />
        ) : (
          <Pause data-icon="inline-start" />
        )}
        {requested === true ? "Pausing…" : requested === false ? "Resuming…" : paused ? "Resume host" : "Pause host"}
      </Button>
      <p role="status" className="text-xs text-muted-foreground empty:hidden">
        {pending && "Waiting for the host to confirm"}
      </p>
      {error && (
        <p role="alert" className="flex items-center gap-1 text-xs text-destructive">
          <TriangleAlert className="size-3.5" aria-hidden /> {error}
        </p>
      )}
    </div>
  )
}

function LiveMetric({ metric, entry, offline, silent }: { metric: Metric; entry: HostEntry; offline: boolean; silent: boolean }) {
  const { host, ring } = entry
  const rows = useMemo(() => liveRows(metric, ring), [metric, ring])
  const series = useMemo(() => seriesFor(metric, host.spec), [metric, host.spec])
  const latest = offline ? undefined : rows.at(-1)
  return (
    <Panel className="flex flex-col gap-2 p-3">
      <div className="flex items-baseline justify-between gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">{metric.title}</h3>
        <div className={cn("flex flex-wrap justify-end gap-x-3 gap-y-0.5 text-sm font-semibold tabular", silent && "opacity-60")}>
          {series.map((s, index) => (
            <span key={s.key} title={s.label} className="inline-flex items-center gap-1.5">
              {series.length > 1 && (
                <span
                  aria-hidden
                  className="size-2 shrink-0 rounded-full"
                  style={{ backgroundColor: seriesColor(index, offline) }}
                />
              )}
              {latest?.[s.key] != null ? metric.format(latest[s.key] as number) : "—"}
            </span>
          ))}
        </div>
      </div>
      <div className="h-28" skullet-block="">
        <MetricChart rows={rows} series={series} domain={metric.domain(host.spec)} format={metric.format} tick={metric.tick} range="live" muted={offline || silent} />
      </div>
    </Panel>
  )
}

function HistoryMetric({ metric, host, rollups, minutes, now }: { metric: Metric; host: Host; rollups: TelemetryRollup[]; minutes: number; now: number }) {
  const rows = useMemo(() => historyRows(metric, rollups, minutes, now), [metric, rollups, minutes, now])
  const series = useMemo(() => seriesFor(metric, host.spec), [metric, host.spec])
  return (
    <Panel className="flex flex-col gap-2 p-3">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">{metric.title}</h3>
        {series.length > 1 && (
          <div className="flex items-center gap-3 text-[11px] text-muted-foreground">
            {series.map((s, index) => (
              <span key={s.key} className="inline-flex items-center gap-1">
                <span
                  aria-hidden
                  className="size-1.5 shrink-0 rounded-full"
                  style={{ backgroundColor: seriesColor(index) }}
                />
                {s.label}
              </span>
            ))}
          </div>
        )}
      </div>
      <div className="h-36" skullet-block="">
        <MetricChart rows={rows} series={series} domain={metric.domain(host.spec)} format={metric.format} tick={metric.tick} range={minutes > 1440 ? "week" : "day"} />
      </div>
    </Panel>
  )
}

const SAMPLE_HISTORY = {
  rollups: [
    { minute: 0, cpu_util_avg: 0, ram_used_max: 0, gpus: [{ index: 0, util_avg: 0, vram_used_max: 0, temp_max: 0, power_avg: 0 }] },
  ] satisfies TelemetryRollup[],
  fetchedAt: 0,
}

function History({ host }: { host: Host }) {
  const [rangeId, setRangeId] = useState<RangeId>("1h")
  const range = RANGES.find((r) => r.id === rangeId) ?? RANGES[0]
  const { remote, retry } = useJson<TelemetryRollup[]>(
    host === sampleHost ? null : `/api/hosts/${encodeURIComponent(host.id)}/history?minutes=${range.minutes}`,
  )
  // A new host has no rollups yet. Ask again each minute until the first one lands.
  const empty = remote.status === "ok" && remote.data.length === 0
  useEffect(() => {
    if (!empty) return
    const timer = setInterval(retry, 60_000)
    return () => clearInterval(timer)
  }, [empty, retry])
  const historyData = useMemo(
    () => (remote.status === "ok" ? { rollups: remote.data, fetchedAt: remote.fetchedAt } : null),
    [remote],
  )

  return (
    <Section
      title="History"
      action={
        <ToggleGroup
          variant="outline"
          size="sm"
          spacing={0}
          value={[rangeId]}
          onValueChange={(value: string[]) => {
            const next = RANGES.find((r) => r.id === value[0])
            if (next) setRangeId(next.id)
          }}
          aria-label="History range"
        >
          {RANGES.map((r) => (
            <ToggleGroupItem key={r.id} value={r.id} className="px-3 tabular">
              {r.label}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
      }
    >
      {remote.status === "error" ? (
        <Panel className="flex flex-col items-center gap-3 py-10 text-center">
          <p className="text-sm text-muted-foreground">Couldn't load history: {remote.message}</p>
          <Button variant="outline" size="sm" onClick={retry}>
            Try again
          </Button>
        </Panel>
      ) : (
        <Skeleton data={historyData} sample={SAMPLE_HISTORY} label="Loading history">
          {({ rollups, fetchedAt }) =>
            rollups.length === 0 ? (
              <Panel className="py-10 text-center text-sm text-muted-foreground">
                Collecting history. The first point appears after a full minute.
              </Panel>
            ) : (
              <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
                {METRICS.map((metric) => (
                  <HistoryMetric key={metric.id} metric={metric} host={host} rollups={rollups} minutes={range.minutes} now={fetchedAt} />
                ))}
              </div>
            )
          }
        </Skeleton>
      )}
    </Section>
  )
}

function SpecRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex justify-between gap-4 py-1.5 text-sm">
      <dt className="shrink-0 text-muted-foreground">{label}</dt>
      <dd className="min-w-0 text-right font-medium break-words tabular">{children}</dd>
    </div>
  )
}

function SpecPanel({ host, latest }: { host: Host; latest: Telemetry | undefined }) {
  const { spec } = host
  const diskTotal = spec.disks.reduce((sum, disk) => sum + disk.total_bytes, 0)
  return (
    <div className="flex flex-col gap-4">
      <Section title="System">
        <Panel className="py-2">
          <dl className="divide-y divide-border">
            <SpecRow label="OS">{spec.os}</SpecRow>
            <SpecRow label="Kernel">{spec.kernel}</SpecRow>
            <SpecRow label="Agent">v{spec.agent_version}</SpecRow>
          </dl>
        </Panel>
      </Section>

      <Section title="CPU and memory">
        <Panel className="flex flex-col gap-3">
          <div className="flex items-start gap-3">
            <Cpu className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
            <div className="min-w-0 text-sm">
              <p className="font-medium">{spec.cpu.model}</p>
              <p className="text-muted-foreground tabular">
                {spec.cpu.physical_cores} cores · {spec.cpu.threads} threads · up to {formatMhz(spec.cpu.max_mhz)}
              </p>
            </div>
          </div>
          <div className="flex items-start gap-3">
            <MemoryStick className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
            <p className="text-sm font-medium tabular">{formatBytes(spec.ram_bytes, 0)} RAM</p>
          </div>
          {spec.disks.map((disk) => (
            <div key={disk.mount} className="flex items-start gap-3">
              <HardDrive className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />
              <p className="min-w-0 text-sm">
                <span className="font-medium tabular">{formatBytes(disk.total_bytes, 0)}</span>{" "}
                <span className="font-mono text-xs break-all text-muted-foreground">{disk.mount}</span>
              </p>
            </div>
          ))}
          {latest && spec.disks.length > 0 && (
            <p className="pl-7 text-sm text-muted-foreground tabular">
              {formatBytes(latest.disk_free_bytes)} free of {formatBytes(diskTotal)}
              {spec.disks.length > 1 && " across all disks"}
            </p>
          )}
        </Panel>
      </Section>

      <Section title={spec.gpus.length === 1 ? "GPU" : `GPUs (${spec.gpus.length})`}>
        {spec.gpus.length === 0 && <Panel className="text-sm text-muted-foreground">No GPU reported.</Panel>}
        {spec.gpus.map((gpu) => (
          <Panel key={gpu.uuid} className="py-2">
            <p className="pt-1 pb-1.5 text-sm font-semibold">
              {spec.gpus.length > 1 && <span className="mr-1.5 text-muted-foreground tabular">#{gpu.index}</span>}
              {gpu.name}
            </p>
            <dl className="divide-y divide-border">
              <SpecRow label="VRAM">{formatBytes(gpu.vram_bytes, 0)}</SpecRow>
              <SpecRow label="Driver">{gpu.driver_version}</SpecRow>
              <SpecRow label="CUDA">{gpu.cuda_version ?? "Not available"}</SpecRow>
              <SpecRow label="Power limit">{gpu.power_limit_w != null ? `${Math.round(gpu.power_limit_w)} W` : "—"}</SpecRow>
              <SpecRow label="UUID">
                <span className="font-mono text-xs font-normal break-all">{gpu.uuid}</span>
              </SpecRow>
            </dl>
          </Panel>
        ))}
      </Section>

      <Section title="Runtime capabilities">
        <Panel className="flex flex-col gap-2.5">
          {hostCapabilityPills(host).length === 0 ? (
            <p className="text-sm text-muted-foreground">No optional runtimes detected.</p>
          ) : (
            <div className="flex flex-wrap gap-1.5">
              {hostCapabilityPills(host).map((pill) => (
                <span
                  key={pill.id}
                  className="inline-flex items-center rounded-md bg-muted px-2 py-1 text-xs font-medium text-foreground ring-1 ring-border ring-inset"
                >
                  {pill.label}
                </span>
              ))}
            </div>
          )}
          {spec.capabilities?.tailscale_ip && (
            <dl className="border-t border-border pt-1.5">
              <SpecRow label="Tailscale IP">
                <span className="font-mono text-xs">{spec.capabilities.tailscale_ip}</span>
              </SpecRow>
            </dl>
          )}
        </Panel>
      </Section>

      <Section title="Installed engines">
        <Panel className="py-2">
          {spec.engines.length === 0 ? (
            <p className="py-1.5 text-sm text-muted-foreground">No engines found on this host.</p>
          ) : (
            <ul className="divide-y divide-border">
              {spec.engines.map((install) => (
                <li key={`${install.engine}-${install.version}-${install.path}`} className="flex flex-col py-2 text-sm">
                  <span className="font-medium">
                    {ENGINE_LABEL[install.engine]} <span className="tabular">{install.version}</span>
                  </span>
                  <span className="font-mono text-xs break-all text-muted-foreground">{install.path}</span>
                </li>
              ))}
            </ul>
          )}
        </Panel>
      </Section>
    </div>
  )
}

function LastSeen({ at }: { at: number }) {
  const now = useNow(15_000)
  return <>last seen {formatAgo(at, now)}</>
}

function HostDetail({ entry, canPause, silent }: { entry: HostEntry; canPause: boolean; silent: boolean }) {
  const { jobs } = useDashboard()
  const { host } = entry
  const offline = host.status === "offline"
  const activeJobs = useMemo(
    () => (host.status === "busy" ? activeJobsForHost(jobs, host.id) : []),
    [jobs, host.id, host.status],
  )
  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-col gap-4 sm:flex-row sm:items-end sm:justify-between">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-3">
            <h1 className="truncate text-2xl font-semibold tracking-tight">{host.spec.hostname}</h1>
            <StatusBadge status={host.status} />
          </div>
          <p className="mt-1 text-sm text-muted-foreground">
            {host.owner} · {gpuSummary(host.spec)}
            {offline && (
              <>
                {" · "}
                <LastSeen at={host.last_seen} />
              </>
            )}
          </p>
        </div>
        {canPause && <PauseControl host={host} />}
      </div>

      {activeJobs.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {activeJobs.map((job) => {
            const progress = jobProgress(job)
            return (
              <Link
                key={job.id}
                to={`/jobs/${job.id}`}
                className="inline-flex items-center gap-2 rounded-xl bg-status-busy/10 px-3.5 py-2 text-sm text-status-busy-fg ring-1 ring-status-busy/25 ring-inset transition-colors hover:bg-status-busy/15"
              >
                <WorkloadIcon engine={job.spec.engine} className="size-4" />
                <span>{WORKLOAD_META[job.spec.engine].activeVerb}</span>
                <span className="font-semibold">{job.name}</span>
                <span className="text-xs opacity-80 tabular">({progress.label})</span>
              </Link>
            )
          })}
        </div>
      )}

      <div className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1fr)_20rem] xl:grid-cols-[minmax(0,1fr)_22rem]">
        <div className="flex min-w-0 flex-col gap-6">
          <Section
            title="Live"
            action={silent ? <StaleNote heardAt={entry.heardAt} /> : <span className="text-xs text-muted-foreground">Last 2 minutes</span>}
          >
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-3">
              {METRICS.map((metric) => (
                <LiveMetric key={metric.id} metric={metric} entry={entry} offline={offline} silent={silent} />
              ))}
            </div>
          </Section>
          <History host={host} />
        </div>
        <SpecPanel host={host} latest={offline ? undefined : entry.ring.at(-1)} />
      </div>
    </div>
  )
}

function NotFound() {
  return (
    <div className="mx-auto flex max-w-md flex-col items-center gap-4 py-16 text-center">
      <div className="grid size-14 place-items-center rounded-2xl bg-muted text-muted-foreground">
        <SearchX className="size-7" aria-hidden />
      </div>
      <div className="space-y-2">
        <h1 className="text-2xl font-semibold tracking-tight">Host not found</h1>
        <p className="text-sm text-muted-foreground">The coordinator doesn't know this host. It may have been removed.</p>
      </div>
    </div>
  )
}

export function HostDetailPage() {
  const { id } = useParams()
  const dashboard = useDashboard()
  const { hosts, silent, me, retryNow } = dashboard
  const entry = id ? hosts?.get(id) : undefined
  const block = coordinatorBlock(dashboard)

  return (
    <div className="flex flex-col gap-4">
      <Link
        to="/"
        className="inline-flex w-fit items-center gap-1.5 rounded-md text-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50"
      >
        <ArrowLeft className="size-4" aria-hidden /> All hosts
      </Link>
      {block ? (
        <CoordinatorError block={block} onRetry={retryNow} />
      ) : hosts && !entry ? (
        <NotFound />
      ) : (
        <Skeleton data={entry} sample={sampleEntry} label="Loading host">
          {(entry) => (
            <HostDetail
              entry={entry}
              canPause={me.status === "ok" && me.data.login === entry.host.owner}
              silent={silent.has(entry.host.id)}
            />
          )}
        </Skeleton>
      )}
    </div>
  )
}
