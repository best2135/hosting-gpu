import type { JobStatus } from "@/gen/JobStatus"
import type { TaskStatus } from "@/gen/TaskStatus"
import { cn } from "@/lib/utils"

type BadgeStyle = { label: string; badge: string; dot: string; pulse?: boolean }

const JOB_STATUS: Record<JobStatus, BadgeStyle> = {
  queued: { label: "Queued", badge: "bg-status-paused/12 text-status-paused-fg ring-status-paused/30", dot: "bg-status-paused" },
  running: { label: "Running", badge: "bg-status-busy/12 text-status-busy-fg ring-status-busy/30", dot: "bg-status-busy", pulse: true },
  succeeded: { label: "Succeeded", badge: "bg-status-idle/12 text-status-idle-fg ring-status-idle/30", dot: "bg-status-idle" },
  failed: { label: "Failed", badge: "bg-destructive/12 text-destructive ring-destructive/30", dot: "bg-destructive" },
  cancelled: { label: "Cancelled", badge: "bg-status-offline/12 text-status-offline-fg ring-status-offline/30", dot: "bg-status-offline" },
}

const TASK_STATUS: Record<TaskStatus, BadgeStyle> = {
  queued: JOB_STATUS.queued,
  assigned: { label: "Assigned", badge: "bg-status-busy/12 text-status-busy-fg ring-status-busy/30", dot: "bg-status-busy" },
  running: JOB_STATUS.running,
  succeeded: JOB_STATUS.succeeded,
  failed: JOB_STATUS.failed,
  cancelled: JOB_STATUS.cancelled,
}

function Pill({ style, className }: { style: BadgeStyle; className?: string }) {
  return (
    <span
      className={cn(
        "inline-flex h-6 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium ring-1 ring-inset transition-colors duration-300",
        style.badge,
        className,
      )}
    >
      <span
        aria-hidden
        className={cn(
          "size-1.5 rounded-full transition-colors duration-300",
          style.dot,
          style.pulse && "animate-pulse motion-reduce:animate-none",
        )}
      />
      {style.label}
    </span>
  )
}

export function JobStatusBadge({ status, className }: { status: JobStatus; className?: string }) {
  return <Pill style={JOB_STATUS[status]} className={className} />
}

export function TaskStatusBadge({ status, className }: { status: TaskStatus; className?: string }) {
  return <Pill style={TASK_STATUS[status]} className={className} />
}
