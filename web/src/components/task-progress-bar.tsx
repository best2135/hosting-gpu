import type { TaskStatus } from "@/gen/TaskStatus"
import { cn } from "@/lib/utils"

const TONE: Partial<Record<TaskStatus, string>> = {
  succeeded: "bg-status-idle",
  failed: "bg-destructive",
  cancelled: "bg-muted-foreground",
}

export function TaskProgressBar({ status, pct, className }: { status: TaskStatus; pct: number; className?: string }) {
  return (
    <div className={cn("h-1.5 overflow-hidden rounded-full bg-muted", className)}>
      <div
        className={cn("h-full rounded-full transition-[width] duration-300", TONE[status] ?? "bg-brand")}
        style={{ width: `${pct}%` }}
      />
    </div>
  )
}
