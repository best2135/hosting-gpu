import { BrowserRouter, Navigate, Route, Routes } from "react-router"
import { SkulletProvider } from "skullet/react"
import { DashboardProvider } from "@/app/dashboard"
import { useTheme } from "@/app/theme"
import { AppHeader } from "@/components/app-header"
import { ConnectorsPage } from "@/components/connectors-page"
import { HostDetailPage } from "@/components/host-detail-page"
import { HostsPage } from "@/components/hosts-page"
import { JobDetailPage } from "@/components/job-detail-page"
import { JobsPage } from "@/components/jobs-page"
import { NewJobPage } from "@/components/new-job-page"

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
              <Route path="/hosts/:id" element={<HostDetailPage />} />
              <Route path="/jobs" element={<JobsPage />} />
              <Route path="/jobs/new" element={<NewJobPage />} />
              <Route path="/jobs/:id" element={<JobDetailPage />} />
              <Route path="/connectors" element={<ConnectorsPage />} />
              <Route path="*" element={<Navigate to="/" replace />} />
            </Routes>
          </main>
        </DashboardProvider>
      </SkulletProvider>
    </BrowserRouter>
  )
}
