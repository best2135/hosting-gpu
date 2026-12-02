import { Moon, Sun, UserRound } from "lucide-react"
import { Link, useLocation } from "react-router"
import { useDashboard } from "@/app/dashboard-context"
import { useTheme } from "@/app/theme"
import { ConnectionPill } from "@/components/connection-pill"
import { Button } from "@/components/ui/button"
import { isJobActive } from "@/lib/jobs-store"
import { cn } from "@/lib/utils"

function NavLink({ to, active, children }: { to: string; active: boolean; children: React.ReactNode }) {
  return (
    <Link
      to={to}
      aria-current={active ? "page" : undefined}
      className={cn(
        "inline-flex h-8 items-center gap-1.5 rounded-lg px-2.5 text-sm font-medium transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
        active
          ? "bg-muted text-foreground"
          : "text-muted-foreground hover:bg-muted/60 hover:text-foreground",
      )}
    >
      {children}
    </Link>
  )
}

export function AppHeader() {
  const { connection, silent, me, jobs } = useDashboard()
  const [theme, toggleTheme] = useTheme()
  const { pathname } = useLocation()

  const hostsActive = pathname === "/" || pathname.startsWith("/hosts")
  const jobsActive = pathname.startsWith("/jobs")
  const connectorsActive = pathname.startsWith("/connectors")

  let activeJobs = 0
  if (jobs.jobs) {
    for (const job of jobs.jobs.values()) {
      if (isJobActive(job.status)) activeJobs += 1
    }
  }

  return (
    <header className="sticky top-0 z-30 border-b bg-background/80 backdrop-blur supports-backdrop-filter:bg-background/70">
      <div className="mx-auto flex h-14 max-w-7xl items-center gap-2 px-4 sm:gap-3 sm:px-6">
        <Link to="/" className="flex shrink-0 items-center gap-2.5 rounded-md font-semibold tracking-tight outline-none focus-visible:ring-3 focus-visible:ring-ring/50">
          <img src="/icon.svg" alt="" className="size-7 rounded-md" />
          <span className="sr-only sm:not-sr-only">hosting-gpu</span>
        </Link>
        <nav aria-label="Primary" className="flex items-center gap-1 sm:ml-2">
          <NavLink to="/" active={hostsActive}>Hosts</NavLink>
          <NavLink to="/jobs" active={jobsActive}>
            Jobs
            {activeJobs > 0 && (
              <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-status-busy/15 px-1 text-[11px] font-semibold text-status-busy-fg tabular">
                {activeJobs}
              </span>
            )}
          </NavLink>
          <NavLink to="/connectors" active={connectorsActive}>Connectors</NavLink>
        </nav>
        <div className="ml-auto flex items-center gap-1.5 sm:gap-2">
          <ConnectionPill connection={connection} stale={silent.size > 0} />
          {me.status === "ok" && (
            <span className="hidden min-w-0 items-center gap-1.5 px-1 text-xs text-muted-foreground sm:inline-flex" title={me.data.display_name}>
              <UserRound aria-hidden className="size-3.5" />
              <span className="max-w-28 truncate font-medium text-foreground md:max-w-none">{me.data.login}</span>
            </span>
          )}
          <Button
            variant="ghost"
            size="icon"
            onClick={toggleTheme}
            aria-label={theme === "dark" ? "Switch to light theme" : "Switch to dark theme"}
          >
            {theme === "dark" ? <Sun /> : <Moon />}
          </Button>
        </div>
      </div>
    </header>
  )
}
