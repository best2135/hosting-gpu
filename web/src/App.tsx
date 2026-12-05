import { lazy, Suspense } from "react"
import { BrowserRouter, Navigate, Route, Routes } from "react-router"
import { SkulletProvider } from "skullet/react"
import { DashboardProvider } from "@/app/dashboard"
import { useTheme } from "@/app/theme"
import { AppHeader } from "@/components/app-header"
import { AccessGate } from "@/components/team/access-screen"

// Route-level splitting keeps recharts and the job forms out of the first paint.
const HostsPage = lazy(() => import("@/components/hosts-page").then((m) => ({ default: m.HostsPage })))
const HostDetailPage = lazy(() => import("@/components/host-detail-page").then((m) => ({ default: m.HostDetailPage })))
const JobsPage = lazy(() => import("@/components/jobs-page").then((m) => ({ default: m.JobsPage })))
const NewJobPage = lazy(() => import("@/components/new-job/new-job-page").then((m) => ({ default: m.NewJobPage })))
const JobDetailPage = lazy(() => import("@/components/job-detail/job-detail-page").then((m) => ({ default: m.JobDetailPage })))
const ServicesPage = lazy(() => import("@/components/services/services-page").then((m) => ({ default: m.ServicesPage })))
const ServiceDetailPage = lazy(() =>
  import("@/components/services/service-detail-page").then((m) => ({ default: m.ServiceDetailPage })),
)
const ServiceFormPage = lazy(() => import("@/components/services/service-form-page").then((m) => ({ default: m.ServiceFormPage })))
const ConnectorsPage = lazy(() => import("@/components/connectors-page").then((m) => ({ default: m.ConnectorsPage })))
const TeamPage = lazy(() => import("@/components/team/team-page").then((m) => ({ default: m.TeamPage })))
const ChatPage = lazy(() => import("@/components/chat-page").then((m) => ({ default: m.ChatPage })))
const WelcomePage = lazy(() => import("@/components/team/welcome-page").then((m) => ({ default: m.WelcomePage })))

export function App() {
  const [theme] = useTheme()

  return (
    <BrowserRouter>
      <SkulletProvider mode={theme} theme={{ animation: "shimmer", speed: "slow" }}>
        <DashboardProvider>
          <AccessGate>
            <AppHeader />
            <main className="mx-auto max-w-7xl px-4 py-6 sm:px-6 sm:py-8">
              <Suspense fallback={null}>
                <Routes>
                  <Route path="/" element={<HostsPage />} />
                  <Route path="/hosts/:id" element={<HostDetailPage />} />
                  <Route path="/jobs" element={<JobsPage />} />
                  <Route path="/jobs/new" element={<NewJobPage />} />
                  <Route path="/jobs/:id" element={<JobDetailPage />} />
                  <Route path="/services" element={<ServicesPage />} />
                  <Route path="/services/new" element={<ServiceFormPage />} />
                  <Route path="/services/:id" element={<ServiceDetailPage />} />
                  <Route path="/services/:id/edit" element={<ServiceFormPage />} />
                  <Route path="/connectors" element={<ConnectorsPage />} />
                  <Route path="/team" element={<TeamPage />} />
                  <Route path="/chat" element={<ChatPage />} />
                  <Route path="/improve" element={<Navigate to="/chat" replace />} />
                  <Route path="/welcome" element={<WelcomePage />} />
                  <Route path="*" element={<Navigate to="/" replace />} />
                </Routes>
              </Suspense>
            </main>
          </AccessGate>
        </DashboardProvider>
      </SkulletProvider>
    </BrowserRouter>
  )
}
