import { LoaderCircle, Square, TriangleAlert, XCircle } from "lucide-react"
import { useState } from "react"
import { Button } from "@/components/ui/button"
import type { Job } from "@/gen/Job"
import { cancelJob } from "@/lib/api"
import { isJobActive } from "@/lib/jobs-store"

/** Cancels a job (or stops a session). Renders nothing once the job is no longer active. */
export function CancelJobButton({ job, size = "default" }: { job: Job; size?: "default" | "sm" }) {
  const [pending, setPending] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const active = isJobActive(job.status)
  const isSession = job.spec.engine === "session"

  if (pending && !active) setPending(false)
  if (!active) return null

  const onCancel = () => {
    setPending(true)
    setError(null)
    cancelJob(job.id).catch((err: unknown) => {
      setPending(false)
      setError(err instanceof Error ? err.message : String(err))
    })
  }

  return (
    <div className="flex flex-col items-start gap-1 sm:items-end">
      <Button variant="destructive" size={size} onClick={onCancel} disabled={pending} focusableWhenDisabled>
        {pending ? (
          <LoaderCircle data-icon="inline-start" className="animate-spin motion-reduce:animate-none" />
        ) : isSession ? (
          <Square data-icon="inline-start" />
        ) : (
          <XCircle data-icon="inline-start" />
        )}
        {pending ? (isSession ? "Stopping…" : "Cancelling…") : isSession ? "Stop Session" : "Cancel job"}
      </Button>
      {error && (
        <p role="alert" className="flex items-center gap-1 text-xs text-destructive">
          <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
          {error}
        </p>
      )}
    </div>
  )
}
