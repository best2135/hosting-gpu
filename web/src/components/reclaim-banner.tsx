import { TriangleAlert } from "lucide-react"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { formatReclaimCountdown, reclaimRemainingSeconds } from "@/lib/workloads"

/** Hosts give running work a 60-second soft-reclaim window before the GPU is taken back. */
const RECLAIM_WINDOW_S = 60

export function ReclaimCountdownBanner({
  deadlineAt,
  hostLabel,
  compact = false,
  className,
}: {
  deadlineAt: number
  hostLabel?: string
  compact?: boolean
  className?: string
}) {
  const now = useNow(1_000)
  const remaining = reclaimRemainingSeconds(deadlineAt, now) ?? 0
  const urgent = remaining <= 15
  const pct = Math.min(100, (remaining / RECLAIM_WINDOW_S) * 100)

  return (
    <div
      role="alert"
      aria-live="polite"
      className={cn(
        "relative overflow-hidden rounded-lg ring-1 ring-inset transition-colors",
        urgent
          ? "bg-destructive/10 text-destructive ring-destructive/35"
          : "bg-status-paused/10 text-status-paused-fg ring-status-paused/35",
        className,
      )}
    >
      <div className={cn("flex items-center gap-3", compact ? "px-2.5 py-2" : "px-3.5 py-3")}>
        {!compact && (
          <span
            className={cn(
              "grid size-9 shrink-0 place-items-center rounded-lg font-mono text-sm font-semibold tabular",
              urgent ? "bg-destructive/15" : "bg-status-paused/15",
            )}
          >
            {remaining}s
          </span>
        )}
        <div className="min-w-0 flex-1 text-xs">
          <p className="flex items-center gap-1.5 font-semibold tabular">
            {compact && <TriangleAlert aria-hidden className="size-3.5 shrink-0 animate-pulse motion-reduce:animate-none" />}
            {formatReclaimCountdown(deadlineAt, now)}
          </p>
          {hostLabel && !compact && (
            <p className="mt-0.5 text-[11px] opacity-85">
              <span className="font-mono font-semibold">{hostLabel}</span> was paused by its owner.
            </p>
          )}
        </div>
      </div>
      <div aria-hidden className="h-0.5 bg-current/15">
        <div className="h-full bg-current transition-[width] duration-1000 ease-linear" style={{ width: `${pct}%` }} />
      </div>
    </div>
  )
}
