import { createContext, use } from "react"
import type { Me } from "@/gen/Me"
import type { Remote } from "@/lib/api"
import type { DashboardState } from "@/lib/hosts-store"

export type DashboardContextValue = DashboardState & {
  me: Remote<Me>
  retryNow: () => void
}

export const DashboardContext = createContext<DashboardContextValue | null>(null)

export function useDashboard(): DashboardContextValue {
  const value = use(DashboardContext)
  if (!value) throw new Error("useDashboard must be used inside <DashboardProvider>")
  return value
}
