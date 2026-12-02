import { AlertTriangle } from "lucide-react"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"
import { formatReclaimCountdown, reclaimRemainingSeconds } from "@/lib/workloads"

export function ReclaimCountdownBanner({
  deadlineAt,
  hostLabel,
  className,
}: {
  deadlineAt: number
  hostLabel?: string
  className?: string
}) {
  const now = useNow(1_000)
  const remaining = reclaimRemainingSeconds(deadlineAt, now) ?? 0
  const message = formatReclaimCountdown(deadlineAt, now)
  const urgent = remaining <= 15

  return (
    <div
      role="alert"
      aria-live="polite"
      className={cn(
        "flex items-start gap-2.5 rounded-lg px-3.5 py-2.5 text-xs font-medium ring-1 ring-inset transition-colors",
        urgent
          ? "bg-destructive/15 text-destructive ring-destructive/40"
          : "bg-amber-500/15 text-amber-950 ring-amber-500/40 dark:bg-amber-500/15 dark:text-amber-200",
        className,
      )}
    >
      <AlertTriangle aria-hidden className="mt-0.5 size-4 shrink-0 animate-pulse motion-reduce:animate-none" />
      <div className="min-w-0 flex-1">
        <p className="font-semibold tabular">{message}</p>
        {hostLabel && (
          <p className="mt-0.5 text-[11px] opacity-85">
            Host <span className="font-mono font-semibold">{hostLabel}</span> was paused by its owner.
          </p>
        )}
      </div>
    </div>
  )
}
