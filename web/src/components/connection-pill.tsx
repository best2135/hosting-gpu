import { LoaderCircle } from "lucide-react"
import type { Connection } from "@/lib/hosts-store"
import { useNow } from "@/lib/use-now"
import { cn } from "@/lib/utils"

function Countdown({ retryAt }: { retryAt: number }) {
  const now = useNow(500)
  const seconds = Math.max(0, Math.ceil((retryAt - now) / 1000))
  return <>{seconds > 0 ? `in ${seconds}s` : "now"}</>
}

/** `stale` means an online host has sent nothing for a while, so the readings on screen are old. */
export function ConnectionPill({ connection, stale }: { connection: Connection; stale: boolean }) {
  const live = connection.state === "live" && !stale
  const warn = stale || connection.state === "reconnecting"
  return (
    <span
      role="status"
      className={cn(
        "inline-flex h-7 items-center gap-1.5 rounded-full px-2 text-xs font-medium whitespace-nowrap sm:px-2.5",
        live && "bg-status-idle/10 text-status-idle-fg",
        warn && "bg-status-paused/10 text-status-paused-fg tabular",
        !live && !warn && "bg-muted text-muted-foreground",
      )}
    >
      {live && (
        <span aria-hidden className="relative flex size-1.5">
          <span className="absolute inline-flex size-full animate-ping rounded-full bg-status-idle opacity-60 motion-reduce:hidden" />
          <span className="relative inline-flex size-1.5 rounded-full bg-status-idle" />
        </span>
      )}
      {connection.state === "connecting" && !stale && (
        <LoaderCircle aria-hidden className="size-3 animate-spin motion-reduce:animate-none" />
      )}
      {warn && <span aria-hidden className="size-1.5 rounded-full bg-status-paused" />}
      <span className={cn(live && "sr-only sm:not-sr-only")}>
        {stale && "Stale"}
        {stale && connection.state !== "live" && " · "}
        {live && "Live"}
        {connection.state === "connecting" && (stale ? "connecting" : "Connecting")}
        {connection.state === "reconnecting" && (
          <>
            {stale ? "retrying" : "Reconnecting"} <Countdown retryAt={connection.retryAt} />
          </>
        )}
      </span>
    </span>
  )
}
