import { Clock } from "lucide-react"
import { formatAgo } from "@/lib/format"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"

/** Marks readings that stopped updating while the host is still listed as online. */
export function StaleNote({ heardAt, className }: { heardAt: number; className?: string }) {
  const now = useNow(1000)
  return (
    <span className={cn("inline-flex items-center gap-1 text-xs font-medium text-status-paused-fg", className)}>
      <Clock aria-hidden className="size-3.5" />
      Stale, last update {formatAgo(heardAt, now)}
    </span>
  )
}
