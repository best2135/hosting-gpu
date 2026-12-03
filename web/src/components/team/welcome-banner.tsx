import { ArrowRight, Sparkles, X } from "lucide-react"
import { useState } from "react"
import { Link } from "react-router"
import { useDashboard } from "@/app/dashboard-context"
import { Button, buttonVariants } from "@/components/ui/button"
import { surface } from "@/components/ui/section-card"
import { dismissOnboarding, needsOnboarding, onboardingDismissed } from "@/lib/team"
import { cn } from "@/lib/utils"

/** A nudge toward /welcome for someone with no machine sharing right now. */
export function WelcomeBanner() {
  const { me, hosts } = useDashboard()
  const [dismissed, setDismissed] = useState(onboardingDismissed)
  if (dismissed || me.status !== "ok" || !hosts) return null
  const owned = [...hosts.values()].map((entry) => entry.host)
  if (!needsOnboarding(me.data.login, owned)) return null

  const firstName = me.data.display_name.split(/[\s@]/)[0] || me.data.login
  return (
    <section
      aria-label="Welcome"
      className={cn(
        surface,
        "relative flex flex-col gap-3 overflow-hidden p-4 pr-12 ring-brand/30 sm:flex-row sm:items-center sm:gap-4 sm:p-5 sm:pr-14",
        "bg-linear-to-r from-brand/8 via-card to-card animate-in fade-in-0 duration-300",
      )}
    >
      <span className="grid size-10 shrink-0 place-items-center rounded-xl bg-brand/12 text-brand ring-1 ring-brand/25 ring-inset">
        <Sparkles className="size-5" aria-hidden />
      </span>
      <div className="min-w-0 flex-1">
        <p className="font-semibold tracking-tight">
          Welcome, {firstName}. Share this machine in two minutes.
        </p>
        <p className="text-sm text-muted-foreground">
          You're already signed in through Tailscale. None of your machines are sharing right now. Add one or run your first job.
        </p>
      </div>
      <Link to="/welcome" className={cn(buttonVariants({ variant: "brand" }), "self-start sm:self-center")}>
        Get started
        <ArrowRight data-icon="inline-end" />
      </Link>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label="Dismiss welcome"
        className="absolute top-3 right-3"
        onClick={() => {
          dismissOnboarding()
          setDismissed(true)
        }}
      >
        <X />
      </Button>
    </section>
  )
}
