import type { ReactNode } from "react"
import { HaloProgress } from "@/components/ui/halo-progress"
import type { JobStatus } from "@/gen/JobStatus"

const TONE: Record<JobStatus, string> = {
  succeeded: "from-status-idle to-status-idle/85",
  failed: "from-destructive to-destructive/85",
  cancelled: "from-muted-foreground to-muted-foreground/85",
  queued: "from-brand to-brand/85",
  running: "from-brand to-brand/85",
}

export function JobProgress({ status, pct, ariaText, label }: { status: JobStatus; pct: number; ariaText: string; label: ReactNode }) {
  return (
    <HaloProgress
      value={pct}
      getAriaValueText={() => ariaText}
      glow={status === "running"}
      label={<span className="text-muted-foreground tabular">{label}</span>}
      showValue
      className="gap-1.5"
      trackClassName="h-1.5"
      indicatorClassName={TONE[status]}
    />
  )
}
