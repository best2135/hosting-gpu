import { createContext, use } from "react"
import type { CoordinatorInfo } from "@/gen/CoordinatorInfo"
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
  /** Null until `/api/coordinator` answers; links then fall back to the browser's own host. */
  coordinator: CoordinatorInfo | null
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

/** The coordinator is unreachable and the dashboard has nothing to show yet. */
export type CoordinatorBlock = { retryAt: number }

export function coordinatorBlock({ hosts, connection }: DashboardContextValue): CoordinatorBlock | null {
  if (hosts) return null
  if (connection.state === "reconnecting") return { retryAt: connection.retryAt }
  return null
}

/** The coordinator answered but Tailscale couldn't name this device's user. */
export function isUnauthorized(me: Remote<Me>): boolean {
  return me.status === "error" && me.httpStatus === 401
}
