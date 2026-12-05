import type { ServiceState } from "@/gen/ServiceState"
import { SERVICE_STATE, type StateTone } from "@/lib/services"
import { cn } from "@/lib/utils"

const TONE: Record<StateTone, { badge: string; dot: string }> = {
  idle: { badge: "bg-status-idle/12 text-status-idle-fg ring-status-idle/30", dot: "bg-status-idle" },
  busy: { badge: "bg-status-busy/12 text-status-busy-fg ring-status-busy/30", dot: "bg-status-busy" },
  paused: { badge: "bg-status-paused/12 text-status-paused-fg ring-status-paused/30", dot: "bg-status-paused" },
  offline: { badge: "bg-status-offline/12 text-status-offline-fg ring-status-offline/30", dot: "bg-status-offline" },
  destructive: { badge: "bg-destructive/12 text-destructive ring-destructive/30", dot: "bg-destructive" },
}

export function ServiceStateBadge({ state, className }: { state: ServiceState; className?: string }) {
  const meta = SERVICE_STATE[state]
  const tone = TONE[meta.tone]
  return (
    <span
      className={cn(
        "inline-flex h-6 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium ring-1 ring-inset transition-colors duration-300",
        tone.badge,
        className,
      )}
    >
      <span
        aria-hidden
        className={cn("size-1.5 rounded-full", tone.dot, meta.pulse && "animate-pulse motion-reduce:animate-none")}
      />
      {meta.label}
    </span>
  )
}
