import { BrowserRouter, Route, Routes } from "react-router"
import { SkulletProvider } from "skullet/react"
import { DashboardProvider } from "@/app/dashboard"
import { useTheme } from "@/app/theme"
import { AppHeader } from "@/components/app-header"
import { HostsPage } from "@/components/hosts-page"

export function App() {
  const [theme] = useTheme()

  return (
    <BrowserRouter>
      <SkulletProvider mode={theme} theme={{ animation: "shimmer", speed: "slow" }}>
        <DashboardProvider>
          <AppHeader />
          <main className="mx-auto max-w-7xl px-4 py-6 sm:px-6 sm:py-8">
            <Routes>
              <Route path="/" element={<HostsPage />} />
            </Routes>
          </main>
        </DashboardProvider>
      </SkulletProvider>
    </BrowserRouter>
  )
}
