import { formatDuration } from "@/lib/format"
import { useNow } from "@/lib/use-now"

/** A live wall-clock duration since `since`, ticking every second. */
export function Elapsed({ since }: { since: number }) {
  const now = useNow(1_000)
  return <span className="tabular">{formatDuration(Math.max(0, now - since))}</span>
}
