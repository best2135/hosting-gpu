import { Moon, Sun, UserRound } from "lucide-react"
import { Link } from "react-router"
import { useDashboard } from "@/app/dashboard-context"
import { useTheme } from "@/app/theme"
import { ConnectionPill } from "@/components/connection-pill"
import { Button } from "@/components/ui/button"

export function AppHeader() {
  const { connection, silent, me } = useDashboard()
  const [theme, toggleTheme] = useTheme()

  return (
    <header className="sticky top-0 z-30 border-b bg-background/80 backdrop-blur supports-backdrop-filter:bg-background/70">
      <div className="mx-auto flex h-14 max-w-7xl items-center gap-3 px-4 sm:px-6">
        <Link to="/" className="flex items-center gap-2.5 rounded-md font-semibold tracking-tight outline-none focus-visible:ring-3 focus-visible:ring-ring/50">
          <img src="/icon.svg" alt="" className="size-7 rounded-md" />
          <span className="sr-only sm:not-sr-only">hosting-gpu</span>
        </Link>
        <div className="ml-auto flex items-center gap-2">
          <ConnectionPill connection={connection} stale={silent.size > 0} />
          {me.status === "ok" && (
            <span className="inline-flex min-w-0 items-center gap-1.5 px-1 text-xs text-muted-foreground" title={me.data.display_name}>
              <UserRound aria-hidden className="hidden size-3.5 sm:block" />
              <span className="max-w-28 truncate font-medium text-foreground sm:max-w-none">{me.data.login}</span>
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
