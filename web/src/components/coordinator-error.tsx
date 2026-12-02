import { ServerOff, UserRoundX } from "lucide-react"
import type { CoordinatorBlock } from "@/app/dashboard-context"
import { Button } from "@/components/ui/button"
import { useNow } from "@/lib/use-now"

function RetryCountdown({ retryAt }: { retryAt: number }) {
  const now = useNow(500)
  const seconds = Math.max(0, Math.ceil((retryAt - now) / 1000))
  return <span className="text-sm text-muted-foreground tabular">{seconds > 0 ? `Retrying in ${seconds}s` : "Retrying…"}</span>
}

const COPY = {
  unauthorized: {
    Icon: UserRoundX,
    title: "This device isn't signed in to the tailnet as a person",
    body: "The coordinator only answers people it can identify through Tailscale. Sign in to Tailscale on this device with your own account. Tagged and shared devices can't open the dashboard.",
  },
  unreachable: {
    Icon: ServerOff,
    title: "Can't reach the coordinator",
    body: "The dashboard gets its data from the coordinator on the tailnet. Check that it's running and that this device is connected to Tailscale.",
  },
}

export function CoordinatorError({ block, onRetry }: { block: CoordinatorBlock; onRetry: () => void }) {
  const { Icon, title, body } = COPY[block.reason]
  return (
    <div role="alert" className="mx-auto flex max-w-md flex-col items-center gap-5 py-16 text-center sm:py-24">
      <div className="grid size-14 place-items-center rounded-2xl bg-destructive/10 text-destructive ring-1 ring-destructive/25 ring-inset">
        <Icon className="size-7" aria-hidden />
      </div>
      <div className="space-y-2">
        <h1 className="text-2xl font-semibold tracking-tight text-balance">{title}</h1>
        <p className="text-sm text-balance text-muted-foreground">{body}</p>
      </div>
      <div className="flex items-center gap-3">
        <Button onClick={onRetry}>Retry now</Button>
        {block.reason === "unreachable" && <RetryCountdown retryAt={block.retryAt} />}
      </div>
    </div>
  )
}
