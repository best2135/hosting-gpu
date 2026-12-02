import { createContext, use } from "react"
import type { HostId } from "@/gen/HostId"
import type { JobDetail } from "@/gen/JobDetail"
import type { Me } from "@/gen/Me"
import type { TaskId } from "@/gen/TaskId"
import type { Remote } from "@/lib/api"
import type { DashboardState } from "@/lib/hosts-store"

export type DashboardContextValue = DashboardState & {
  /** Online hosts whose readings are stale. See `silentHosts`. */
  silent: ReadonlySet<HostId>
  me: Remote<Me>
  retryNow: () => void
  /** Hydrates a fetched JobDetail into the shared store without regressing newer live events. */
  hydrateJobDetail: (detail: JobDetail) => void
  /** Fetches `/api/tasks/{id}/log` once for the current attempt and merges with live `TaskLog` events. */
  ensureTaskLog: (taskId: TaskId) => void
}

export const DashboardContext = createContext<DashboardContextValue | null>(null)

export function useDashboard(): DashboardContextValue {
  const value = use(DashboardContext)
  if (!value) throw new Error("useDashboard must be used inside <DashboardProvider>")
  return value
}

/** Why the dashboard has nothing to show, if the coordinator is the reason. */
export type CoordinatorBlock = { reason: "unauthorized" } | { reason: "unreachable"; retryAt: number }

export function coordinatorBlock({ hosts, connection, me }: DashboardContextValue): CoordinatorBlock | null {
  if (hosts) return null
  if (me.status === "error" && me.httpStatus === 401) return { reason: "unauthorized" }
  if (connection.state === "reconnecting") return { reason: "unreachable", retryAt: connection.retryAt }
  return null
}
