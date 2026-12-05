import { Bot, ListChecks, MessagesSquare, Moon, Plug, Plus, Server, Sun, UsersRound, type LucideIcon } from "lucide-react"
import { Link, useLocation } from "react-router"
import { useDashboard } from "@/app/dashboard-context"
import { useTheme } from "@/app/theme"
import { BrandMark } from "@/components/brand-mark"
import { ConnectionPill } from "@/components/connection-pill"
import { MemberAvatar } from "@/components/team/member-avatar"
import { Button, buttonVariants } from "@/components/ui/button"
import { isJobActive } from "@/lib/jobs-store"
import { cn } from "@/lib/utils"

/** Below `sm` the label collapses to its icon so the destinations fit a phone header. */
function NavLink({
  to,
  active,
  icon: Icon,
  label,
  children,
}: {
  to: string
  active: boolean
  icon: LucideIcon
  label: string
  children?: React.ReactNode
}) {
  return (
    <Link
      to={to}
      aria-current={active ? "page" : undefined}
      className={cn(
        "relative inline-flex h-8 items-center gap-1 rounded-md px-1.5 text-sm font-medium sm:px-2 lg:gap-1.5 lg:px-2.5 transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/40",
        "after:absolute after:inset-x-1.5 after:-bottom-[13px] sm:after:inset-x-2 lg:after:inset-x-2.5 after:h-0.5 after:rounded-full after:transition-colors",
        active
          ? "text-foreground after:bg-brand"
          : "text-muted-foreground after:bg-transparent hover:bg-muted/70 hover:text-foreground",
      )}
    >
      <Icon aria-hidden className="size-4 lg:hidden" />
      <span className="sr-only lg:not-sr-only">{label}</span>
      {children}
    </Link>
  )
}

export function AppHeader() {
  const { connection, silent, me, jobs, services } = useDashboard()
  const [theme, toggleTheme] = useTheme()
  const { pathname } = useLocation()

  const hostsActive = pathname === "/" || pathname.startsWith("/hosts")
  const jobsActive = pathname.startsWith("/jobs") && pathname !== "/jobs/new"
  const connectorsActive = pathname.startsWith("/connectors")
  const servicesActive = pathname.startsWith("/services")
  const teamActive = pathname.startsWith("/team")
  const onNewJob = pathname === "/jobs/new"

  let activeJobs = 0
  if (jobs.jobs) {
    for (const job of jobs.jobs.values()) {
      if (isJobActive(job.status)) activeJobs += 1
    }
  }

  let downServices = 0
  for (const service of services?.values() ?? []) {
    if (service.running && service.state !== "running") downServices += 1
  }

  return (
    <header className="sticky top-0 z-30 border-b bg-background/85 backdrop-blur-md supports-backdrop-filter:bg-background/70">
      <div className="mx-auto flex h-14 max-w-7xl items-center gap-1.5 px-3 sm:gap-4 sm:px-6">
        <Link
          to="/"
          className="flex shrink-0 items-center gap-2.5 rounded-md outline-none focus-visible:ring-3 focus-visible:ring-ring/40"
        >
          <BrandMark />
          <span className="sr-only text-[15px] font-semibold tracking-tight md:not-sr-only">hosting-gpu</span>
        </Link>
        <span aria-hidden className="hidden h-5 w-px bg-border sm:block" />
        <nav aria-label="Primary" className="flex items-center gap-0.5">
          <NavLink to="/" active={hostsActive} icon={Server} label="Hosts" />
          <NavLink to="/jobs" active={jobsActive} icon={ListChecks} label="Jobs">
            {activeJobs > 0 && (
              <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-status-busy/15 px-1 text-[10px] font-semibold text-status-busy-fg tabular">
                {activeJobs}
              </span>
            )}
          </NavLink>
          <NavLink to="/services" active={servicesActive} icon={Bot} label="Services">
            {downServices > 0 && (
              <span
                title={`${downServices} not running`}
                className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-destructive/15 px-1 text-[10px] font-semibold text-destructive tabular"
              >
                {downServices}
              </span>
            )}
          </NavLink>
          <NavLink to="/team" active={teamActive} icon={UsersRound} label="Team" />
          <NavLink to="/connectors" active={connectorsActive} icon={Plug} label="Connectors" />
          <NavLink to="/chat" active={pathname === "/chat"} icon={MessagesSquare} label="Chat" />
        </nav>
        <div className="ml-auto flex items-center gap-1 sm:gap-2">
          <ConnectionPill connection={connection} stale={silent.size > 0} />
          <Link
            to="/jobs/new"
            aria-current={onNewJob ? "page" : undefined}
            className={cn(buttonVariants({ variant: "brand" }), "hidden md:inline-flex")}
          >
            <Plus data-icon="inline-start" />
            New Job
          </Link>
          <Link
            to="/jobs/new"
            aria-label="New job"
            className={cn(buttonVariants({ variant: "brand", size: "icon" }), "md:hidden")}
          >
            <Plus />
          </Link>
          <span aria-hidden className="mx-0.5 hidden h-5 w-px bg-border sm:block" />
          {me.status === "ok" && (
            <span
              className="hidden h-8 min-w-0 items-center gap-1.5 rounded-md px-1.5 text-xs text-muted-foreground lg:inline-flex"
              title={me.data.display_name}
            >
              <MemberAvatar
                login={me.data.login}
                name={me.data.display_name}
                src={me.data.profile_pic_url}
                className="size-5 text-[9px] ring-0"
              />
              <span className="max-w-28 truncate font-medium text-foreground lg:max-w-none">{me.data.login}</span>
            </span>
          )}
          <Button
            variant="ghost"
            size="icon-sm"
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
