import { LoaderCircle } from "lucide-react"
import type { Connection } from "@/lib/hosts-store"
import { useNow } from "@/lib/use-now"

function Countdown({ retryAt }: { retryAt: number }) {
  const now = useNow(500)
  const seconds = Math.max(0, Math.ceil((retryAt - now) / 1000))
  return <>{seconds > 0 ? `in ${seconds}s` : "now"}</>
}

/** `stale` means an online host has sent nothing for a while, so the readings on screen are old. */
export function ConnectionPill({ connection, stale }: { connection: Connection; stale: boolean }) {
  const live = connection.state === "live" && !stale
  return (
    <span
      role="status"
      className="inline-flex h-7 items-center gap-2 rounded-full px-2.5 text-xs font-medium whitespace-nowrap text-muted-foreground ring-1 ring-border ring-inset"
    >
      {live && (
        <span aria-hidden className="relative flex size-2">
          <span className="absolute inline-flex size-full animate-ping rounded-full bg-status-idle opacity-60 motion-reduce:hidden" />
          <span className="relative inline-flex size-2 rounded-full bg-status-idle" />
        </span>
      )}
      {connection.state === "connecting" && !stale && (
        <LoaderCircle aria-hidden className="size-3.5 animate-spin motion-reduce:animate-none" />
      )}
      {(stale || connection.state === "reconnecting") && <span aria-hidden className="size-2 rounded-full bg-status-paused" />}
      <span className={live ? "text-foreground" : stale || connection.state === "reconnecting" ? "text-status-paused-fg tabular" : undefined}>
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
