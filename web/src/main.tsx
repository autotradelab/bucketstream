import { Button } from "@astryxdesign/core/Button"
import { EmptyState } from "@astryxdesign/core/EmptyState"
import { Text } from "@astryxdesign/core/Text"
import { QueryClientProvider } from "@tanstack/react-query"
import { NuqsAdapter } from "nuqs/adapters/react-router/v7"
import { lazy, Suspense, useEffect, useState } from "react"
import { BrowserRouter, Navigate, Route, Routes, useLocation } from "react-router"
import { useBranding } from "./lib/branding"
import { dashboardClient } from "./lib/dashboard-client"
import { mountPage } from "./mount-page"
import "./shadcn-charts.css"

const Dashboard = lazy(() => import("./App"))
const AnalyticsConcept = lazy(() => import("./components/AnalyticsConcept"))
const Licenses = lazy(() =>
  import("./components/Licenses").then(({ Licenses }) => ({ default: Licenses })),
)

function AppRoutes() {
  const brand = useBranding()
  const { pathname } = useLocation()

  useEffect(() => {
    const title =
      pathname === "/licenses.html"
        ? "Licenses"
        : pathname === "/analytics-concept.html"
          ? "Analytics concept"
          : "Traffic overview"
    document.title = `${brand.name} · ${title}`
    const icon = document.querySelector<HTMLLinkElement>('link[rel="icon"]')
    if (icon) {
      icon.removeAttribute("type")
      icon.href = brand.logo
    }
  }, [pathname, brand])

  // biome-ignore lint/correctness/useExhaustiveDependencies: Reset scroll when navigating between dashboard pages.
  useEffect(() => {
    window.scrollTo(0, 0)
  }, [pathname])

  return (
    <Suspense fallback={<Text role="status">Loading page…</Text>}>
      <Routes>
        <Route path="/" element={<Dashboard />} />
        <Route path="/index.html" element={<Dashboard />} />
        <Route path="/licenses.html" element={<Licenses />} />
        <Route path="/analytics-concept.html" element={<AnalyticsConcept />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </Suspense>
  )
}

function DashboardSession() {
  const [denied, setDenied] = useState(false)
  const [client] = useState(() => dashboardClient(() => setDenied(true)))
  if (denied)
    return (
      <EmptyState
        title="Dashboard access was denied. Sign in again and reload."
        actions={<Button label="Reload" onClick={() => window.location.reload()} />}
      />
    )
  return (
    <QueryClientProvider client={client}>
      <BrowserRouter>
        <NuqsAdapter defaultOptions={{ shallow: false }}>
          <AppRoutes />
        </NuqsAdapter>
      </BrowserRouter>
    </QueryClientProvider>
  )
}

mountPage(<DashboardSession />)
