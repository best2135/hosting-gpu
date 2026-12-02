import { useEffect, useMemo, useReducer, useRef, type ReactNode } from "react"
import type { Me } from "@/gen/Me"
import { DashboardContext } from "@/app/dashboard-context"
import { useJson } from "@/lib/api"
import { openEventsSocket, type EventsSocket } from "@/lib/events-socket"
import { dashboardReducer, initialDashboardState, silentHosts } from "@/lib/hosts-store"
import { useNow } from "@/lib/use-now"

export function DashboardProvider({ children }: { children: ReactNode }) {
  const [state, dispatch] = useReducer(dashboardReducer, initialDashboardState)
  const { remote: me, retry: retryMe } = useJson<Me>("/api/me")
  const socket = useRef<EventsSocket | null>(null)

  useEffect(() => {
    socket.current = openEventsSocket(
      (event, receivedAt) => dispatch({ type: "event", event, receivedAt }),
      (connection) => dispatch({ type: "connection", connection }),
    )
    return () => socket.current?.close()
  }, [])

  const now = useNow(1000)
  const silent = useMemo(() => silentHosts(state.hosts, now), [state.hosts, now])
  const live = state.connection.state === "live"
  useEffect(() => {
    if (live && silent.size > 0) socket.current?.reconnect()
  }, [live, silent])

  useEffect(() => {
    if (state.connection.state === "live" && me.status === "error") {
      retryMe()
    }
  }, [state.connection.state, me.status, retryMe])

  const value = useMemo(
    () => ({
      ...state,
      silent,
      me,
      retryNow: () => {
        socket.current?.retryNow()
        if (me.status === "error") retryMe()
      },
    }),
    [state, silent, me, retryMe],
  )
  return <DashboardContext value={value}>{children}</DashboardContext>
}
