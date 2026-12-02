import { RefreshCw, Tag } from "lucide-react"
import { useState, type ReactNode } from "react"
import { isUnauthorized, useDashboard } from "@/app/dashboard-context"
import { BrandMark } from "@/components/brand-mark"
import { ExternalLink, JoinSteps } from "@/components/team/join-steps"
import { Button } from "@/components/ui/button"
import { Callout } from "@/components/ui/callout"
import { surface } from "@/components/ui/section-card"
import { TAILSCALE_LINKS } from "@/lib/team"
import { cn } from "@/lib/utils"

function AccessScreen({ checking, onCheck }: { checking: boolean; onCheck: () => void }) {
  return (
    <main className="grid min-h-dvh place-items-center px-4 py-10 sm:py-16">
      <div className="flex w-full max-w-lg flex-col gap-6 animate-in fade-in-0 duration-300">
        <div className="flex items-center gap-2.5">
          <BrandMark className="size-9" />
          <span className="text-[15px] font-semibold tracking-tight">hosting-gpu</span>
        </div>
        <section className={cn(surface, "flex flex-col gap-6 p-5 sm:p-7")} aria-labelledby="access-title">
          <div className="space-y-2">
            <h1 id="access-title" className="text-2xl font-semibold tracking-tight text-balance">
              Join the tailnet
            </h1>
            <p className="text-sm text-balance text-muted-foreground">
              There's no password here. Your Tailscale account is your sign-in, and this device isn't on the tailnet as
              you yet.
            </p>
          </div>
          <JoinSteps
            steps={[
              {
                title: "Get access",
                body: "Ask whoever runs this dashboard to share its machine with your Tailscale account. If you'll also host a GPU, ask them to invite you to their tailnet instead.",
              },
              {
                title: "Install Tailscale and sign in",
                body: (
                  <>
                    Get it from <ExternalLink href={TAILSCALE_LINKS.download}>tailscale.com/download</ExternalLink> on this
                    device and sign in with your own account.
                  </>
                ),
              },
              { title: "Come back here", body: "Open this page again, or check now once Tailscale is connected." },
            ]}
          />
          <Button variant="brand" size="lg" onClick={onCheck} disabled={checking} className="self-start">
            <RefreshCw data-icon="inline-start" className={cn(checking && "animate-spin")} />
            {checking ? "Checking…" : "Check again"}
          </Button>
        </section>
        <Callout icon={<Tag />} title="Signed in and still seeing this?">
          Tagged devices, such as servers joined with an auth key, have no personal identity in Tailscale, so the
          coordinator turns them away. Open the dashboard from a device signed in as you.
        </Callout>
      </div>
    </main>
  )
}

/** Shows the join screen in place of the whole app while Tailscale can't name this device's user. */
export function AccessGate({ children }: { children: ReactNode }) {
  const { me, retryNow } = useDashboard()
  const [locked, setLocked] = useState(false)
  // Stay on the join screen while a recheck is in flight instead of flashing the dashboard.
  if (isUnauthorized(me) && !locked) setLocked(true)
  if (me.status === "ok" && locked) setLocked(false)
  if (!locked) return children
  return <AccessScreen checking={me.status === "loading"} onCheck={retryNow} />
}
