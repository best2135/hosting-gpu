import type { HostStatus } from "@/gen/HostStatus"
import { cn } from "@/lib/utils"

const STATUS: Record<HostStatus, { label: string; badge: string; dot: string }> = {
  idle: { label: "Idle", badge: "bg-status-idle/12 text-status-idle-fg ring-status-idle/30", dot: "bg-status-idle" },
  busy: { label: "Busy", badge: "bg-status-busy/12 text-status-busy-fg ring-status-busy/30", dot: "bg-status-busy" },
  paused: { label: "Paused", badge: "bg-status-paused/12 text-status-paused-fg ring-status-paused/30", dot: "bg-status-paused" },
  offline: { label: "Offline", badge: "bg-status-offline/12 text-status-offline-fg ring-status-offline/30", dot: "bg-status-offline" },
}

export function StatusBadge({ status, className }: { status: HostStatus; className?: string }) {
  const { label, badge, dot } = STATUS[status]
  return (
    <span
      className={cn(
        "inline-flex h-6 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium ring-1 ring-inset transition-colors duration-300",
        badge,
        className,
      )}
    >
      <span aria-hidden className={cn("size-1.5 rounded-full transition-colors duration-300", dot)} />
      {label}
    </span>
  )
}
