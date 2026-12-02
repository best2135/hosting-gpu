import { useCallback, useSyncExternalStore } from "react"

export type Theme = "dark" | "light"

const listeners = new Set<() => void>()

function readTheme(): Theme {
  return document.documentElement.classList.contains("dark") ? "dark" : "light"
}

export function useTheme(): [Theme, () => void] {
  const theme = useSyncExternalStore(
    (listener) => {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
    readTheme,
  )
  const toggle = useCallback(() => {
    const next: Theme = readTheme() === "dark" ? "light" : "dark"
    document.documentElement.classList.toggle("dark", next === "dark")
    try {
      localStorage.setItem("theme", next)
    } catch {
      // Private windows can refuse storage; the toggle still applies to this page.
    }
    listeners.forEach((listener) => listener())
  }, [])
  return [theme, toggle]
}
