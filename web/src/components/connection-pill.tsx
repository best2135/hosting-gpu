import { LoaderCircle } from "lucide-react"
import type { Connection } from "@/lib/hosts-store"
import { useNow } from "@/lib/use-now"

function Countdown({ retryAt }: { retryAt: number }) {
  const now = useNow(500)
  const seconds = Math.max(0, Math.ceil((retryAt - now) / 1000))
  return <>Reconnecting{seconds > 0 ? ` in ${seconds}s` : "…"}</>
}

export function ConnectionPill({ connection }: { connection: Connection }) {
  return (
    <span
      role="status"
      className="inline-flex h-7 items-center gap-2 rounded-full px-2.5 text-xs font-medium text-muted-foreground ring-1 ring-border ring-inset"
    >
      {connection.state === "live" && (
        <>
          <span aria-hidden className="relative flex size-2">
            <span className="absolute inline-flex size-full animate-ping rounded-full bg-status-idle opacity-60 motion-reduce:hidden" />
            <span className="relative inline-flex size-2 rounded-full bg-status-idle" />
          </span>
          <span className="text-foreground">Live</span>
        </>
      )}
      {connection.state === "connecting" && (
        <>
          <LoaderCircle aria-hidden className="size-3.5 animate-spin motion-reduce:animate-none" />
          Connecting
        </>
      )}
      {connection.state === "reconnecting" && (
        <>
          <span aria-hidden className="size-2 rounded-full bg-status-paused" />
          <span className="text-status-paused-fg tabular">
            <Countdown retryAt={connection.retryAt} />
          </span>
        </>
      )}
    </span>
  )
}
