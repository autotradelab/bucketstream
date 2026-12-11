import { QueryCache, QueryClient } from "@tanstack/react-query"
import { DashboardAccessDenied } from "./api.ts"

export function dashboardClient(onAccessDenied: () => void) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, refetchOnWindowFocus: false } },
    queryCache: new QueryCache({
      onError(error) {
        // A failed refetch normally keeps earlier results. An expired dashboard
        // session must also hide other reports, settings and pending queries.
        // Admin-only denials remain local so read-only accounts can view reports.
        if (!(error instanceof DashboardAccessDenied)) return
        onAccessDenied()
        client.clear()
      },
    }),
  })
  return client
}
