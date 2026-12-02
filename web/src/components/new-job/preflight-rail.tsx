import { CheckCircle2, CircleSlash, LoaderCircle, Rocket, ServerOff, TriangleAlert } from "lucide-react"
import type { ReactNode } from "react"
import { StatusBadge } from "@/components/status-badge"
import { Button } from "@/components/ui/button"
import { Callout } from "@/components/ui/callout"
import { Checkbox } from "@/components/ui/checkbox"
import { Progress } from "@/components/ui/progress"
import { surface } from "@/components/ui/section-card"
import type { Host } from "@/gen/Host"
import type { HostId } from "@/gen/HostId"
import { formatBytes } from "@/lib/format"
import { gpuSummary } from "@/lib/telemetry"
import type { InputBlobCandidate, UploadProgress } from "@/lib/upload"
import { cn } from "@/lib/utils"
import { WORKLOAD_META, type HostMismatch, type WorkloadEngine } from "@/lib/workloads"
import { Segmented } from "./fields"
import { uploadStageLabel } from "./model"

export type HostEligibility = { host: Host; reasons: HostMismatch[] }
export type TargetMode = "any" | "specific"

/** Excluded hosts grouped by their first blocking reason, most common first. */
function exclusionGroups(excluded: readonly HostEligibility[]): Array<{ label: string; hosts: string[] }> {
  const byLabel = new Map<string, string[]>()
  for (const { host, reasons } of excluded) {
    const label = reasons[0]?.label ?? "Not eligible"
    byLabel.set(label, [...(byLabel.get(label) ?? []), host.spec.hostname])
  }
  return [...byLabel.entries()].map(([label, hosts]) => ({ label, hosts })).sort((a, b) => b.hosts.length - a.hosts.length)
}

function RailBlock({ title, aside, children }: { title: string; aside?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-2.5 border-t border-border px-4 py-4 first:border-t-0">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-[11px] font-semibold tracking-wider text-muted-foreground uppercase">{title}</h3>
        {aside}
      </div>
      {children}
    </div>
  )
}

function Eligibility({
  engine,
  eligibility,
  nodesNeeded,
}: {
  engine: WorkloadEngine
  eligibility: readonly HostEligibility[]
  nodesNeeded: number | null
}) {
  const eligible = eligibility.filter((e) => e.reasons.length === 0)
  const ready = eligible.filter((e) => e.host.status !== "paused").length
  const paused = eligible.length - ready
  const excluded = eligibility.filter((e) => e.reasons.length > 0)
  const gangShort = nodesNeeded !== null && ready < nodesNeeded
  const ok = eligible.length > 0 && !gangShort
  const groups = exclusionGroups(excluded)

  return (
    <RailBlock title="Eligibility">
      <div className="flex items-center gap-3">
        <span
          className={cn(
            "grid size-9 shrink-0 place-items-center rounded-lg",
            ok ? "bg-status-idle/12 text-status-idle-fg" : "bg-status-paused/12 text-status-paused-fg",
          )}
        >
          {ok ? <CheckCircle2 aria-hidden className="size-4.5" /> : <TriangleAlert aria-hidden className="size-4.5" />}
        </span>
        <div className="min-w-0">
          <p className="text-sm font-semibold tabular">
            {eligible.length} of {eligibility.length} online {eligibility.length === 1 ? "host" : "hosts"} eligible
          </p>
          <p className="text-xs text-muted-foreground tabular">
            {eligibility.length === 0
              ? "No hosts are online. The job will queue."
              : eligible.length === 0
                ? `Queues until ${WORKLOAD_META[engine].emptyWaitLabel} connects.`
                : `${ready} ready${paused > 0 ? ` · ${paused} paused` : ""}`}
          </p>
        </div>
      </div>

      {gangShort && (
        <Callout tone="warning" icon={<TriangleAlert />} title={`Needs ${nodesNeeded} hosts at once`}>
          Gang scheduling reserves {nodesNeeded} distinct unpaused hosts together. {ready} {ready === 1 ? "is" : "are"} ready
          now ({eligible.length} eligible online), so the job waits until enough are free.
        </Callout>
      )}

      {groups.length > 0 && (
        <ul className="flex flex-col gap-1.5" aria-label="Why hosts were excluded">
          {groups.map((group) => (
            <li key={group.label} className="flex items-start gap-2 text-xs">
              <CircleSlash aria-hidden className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1">
                <span className="font-medium text-foreground/90">{group.label}</span>
                <span className="block truncate text-[11px] text-muted-foreground" title={group.hosts.join(", ")}>
                  {group.hosts.join(", ")}
                </span>
              </span>
              <span className="shrink-0 rounded-full bg-muted px-1.5 text-[11px] font-medium text-muted-foreground tabular">
                {group.hosts.length}
              </span>
            </li>
          ))}
        </ul>
      )}
    </RailBlock>
  )
}

function TargetHosts({
  eligibility,
  mode,
  onModeChange,
  selected,
  onToggle,
  disabled,
}: {
  eligibility: readonly HostEligibility[]
  mode: TargetMode
  onModeChange: (next: TargetMode) => void
  selected: readonly HostId[]
  onToggle: (id: HostId) => void
  disabled: boolean
}) {
  return (
    <RailBlock
      title="Target"
      aside={
        <Segmented
          value={mode}
          options={[
            { id: "any", label: "Any eligible" },
            { id: "specific", label: "Pick hosts" },
          ]}
          onChange={onModeChange}
          disabled={disabled}
          label="Target host mode"
          className="[&_button]:h-6 [&_button]:text-[11px]"
        />
      }
    >
      {mode === "any" ? (
        <p className="text-xs text-muted-foreground">The scheduler picks any online, unpaused, eligible host.</p>
      ) : eligibility.length === 0 ? (
        <p className="text-xs text-muted-foreground">No hosts are online to pick from.</p>
      ) : (
        <ul className="-mx-1 flex max-h-72 flex-col gap-0.5 overflow-y-auto">
          {eligibility.map(({ host, reasons }) => {
            const eligible = reasons.length === 0
            const id = `target-${host.id}`
            return (
              <li key={host.id}>
                <label
                  htmlFor={id}
                  className={cn(
                    "flex items-start gap-2.5 rounded-md px-1.5 py-1.5 transition-colors",
                    eligible ? "cursor-pointer hover:bg-muted/60" : "cursor-not-allowed opacity-60",
                  )}
                >
                  <Checkbox
                    id={id}
                    checked={eligible && selected.includes(host.id)}
                    disabled={disabled || !eligible}
                    onCheckedChange={() => onToggle(host.id)}
                    className="mt-0.5"
                  />
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center justify-between gap-2">
                      <span className="truncate text-xs font-medium">{host.spec.hostname}</span>
                      <StatusBadge status={host.status} className="h-4.5 px-1.5 text-[10px]" />
                    </span>
                    <span className={cn("block truncate text-[11px]", eligible ? "text-muted-foreground" : "text-status-paused-fg")}>
                      {eligible ? gpuSummary(host.spec) : reasons.map((r) => r.label).join(" · ")}
                    </span>
                  </span>
                </label>
              </li>
            )
          })}
        </ul>
      )}
    </RailBlock>
  )
}

export function PreflightRail({
  engine,
  eligibility,
  nodesNeeded,
  targetMode,
  onTargetModeChange,
  selectedHosts,
  onToggleHost,
  taskCount,
  files,
  summary,
  errors,
  uploadProgress,
  onCancelUpload,
  submitLabel,
}: {
  engine: WorkloadEngine
  eligibility: readonly HostEligibility[]
  nodesNeeded: number | null
  targetMode: TargetMode
  onTargetModeChange: (next: TargetMode) => void
  selectedHosts: readonly HostId[]
  onToggleHost: (id: HostId) => void
  taskCount: number | null
  files: readonly InputBlobCandidate[]
  summary: ReadonlyArray<[string, string]>
  errors: readonly string[]
  uploadProgress: UploadProgress | null
  onCancelUpload: () => void
  submitLabel: string
}) {
  const busy = uploadProgress !== null
  const stage = uploadProgress ? uploadStageLabel(uploadProgress) : null
  const inputBytes = files.reduce((sum, f) => sum + f.file.size, 0)
  const rows: Array<[string, string]> = [
    ["Workload", WORKLOAD_META[engine].label],
    ["Tasks", taskCount === null ? "—" : String(taskCount)],
    ["Inputs", files.length === 0 ? "None" : `${files.length} ${files.length === 1 ? "file" : "files"} · ${formatBytes(inputBytes)}`],
    ...summary,
    [
      "Targets",
      targetMode === "any" ? "Any eligible host" : `${selectedHosts.length} ${selectedHosts.length === 1 ? "host" : "hosts"}`,
    ],
  ]

  return (
    <aside
      aria-label="Pre-flight and dispatch"
      className={cn(surface, "flex flex-col overflow-hidden lg:sticky lg:top-20 lg:max-h-[calc(100dvh-6rem)] lg:self-start")}
    >
      <div className="flex items-center gap-2 border-b border-border bg-muted/30 px-4 py-3">
        <Rocket aria-hidden className="size-4 text-brand" />
        <h2 className="text-sm font-semibold tracking-tight">Pre-flight &amp; dispatch</h2>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {eligibility.length === 0 ? (
          <RailBlock title="Eligibility">
            <Callout tone="warning" icon={<ServerOff />} title="No hosts online">
              The job will queue until {WORKLOAD_META[engine].emptyWaitLabel} connects.
            </Callout>
          </RailBlock>
        ) : (
          <Eligibility engine={engine} eligibility={eligibility} nodesNeeded={nodesNeeded} />
        )}

        <TargetHosts
          eligibility={eligibility}
          mode={targetMode}
          onModeChange={onTargetModeChange}
          selected={selectedHosts}
          onToggle={onToggleHost}
          disabled={busy}
        />

        <RailBlock title="Summary">
          <dl className="flex flex-col gap-1.5 text-xs">
            {rows.map(([label, value]) => (
              <div key={label} className="flex justify-between gap-3">
                <dt className="shrink-0 text-muted-foreground">{label}</dt>
                <dd className="min-w-0 truncate text-right font-medium tabular" title={value}>
                  {value}
                </dd>
              </div>
            ))}
          </dl>
        </RailBlock>
      </div>

      <div className="flex flex-col gap-2.5 border-t border-border bg-muted/30 p-4">
        {errors.map((error) => (
          <Callout key={error} role="alert" tone="danger" icon={<TriangleAlert />}>
            {error}
          </Callout>
        ))}

        {stage && (
          <div role="status" aria-live="polite" className="flex flex-col gap-2 rounded-lg bg-card p-3 ring-1 ring-border">
            <div className="flex items-center gap-2 text-xs font-medium">
              <LoaderCircle aria-hidden className="size-3.5 shrink-0 animate-spin text-brand motion-reduce:animate-none" />
              <span>{stage.title}</span>
            </div>
            <Progress
              value={stage.pct}
              getAriaValueText={() => stage.detail}
              className="gap-1.5 [&_[data-slot=progress-indicator]]:bg-brand [&_[data-slot=progress-track]]:h-1.5"
            >
              <span className="text-[11px] text-muted-foreground tabular">{stage.detail}</span>
              {stage.pct !== null && <span className="ml-auto text-[11px] font-semibold tabular">{stage.pct}%</span>}
            </Progress>
          </div>
        )}

        <Button type="submit" variant="brand" size="lg" disabled={busy} className="w-full">
          {busy ? (
            <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
          ) : (
            <Rocket data-icon="inline-start" />
          )}
          {busy ? "Submitting…" : submitLabel}
        </Button>
        {busy && (
          <Button type="button" variant="ghost" size="sm" onClick={onCancelUpload} className="w-full">
            Cancel upload
          </Button>
        )}
      </div>
    </aside>
  )
}
