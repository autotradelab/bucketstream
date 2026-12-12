import * as z from "zod/mini"
import {
  type BreakdownSelection,
  breakdownSchema,
  dashboardSchema,
  type FunnelStep,
  type Measure,
  overviewSchema,
  type Range,
  realtimeSchema,
  siteSchema,
  sitesSchema,
} from "./reporting.ts"

export type {
  BreakdownRow,
  Breakdowns,
  Funnel,
  FunnelStep,
  HostCounts,
  Range,
  Site,
  Stats,
} from "./reporting.ts"

const adminSitesPath = "/api/admin/sites"
export async function readSites(signal?: AbortSignal) {
  const { data } = await read("/api/v1/sites", sitesSchema, undefined, signal)
  return data
}

export async function readPublicCollectorUrl(signal?: AbortSignal) {
  const { data } = await read(
    "/api/v1/tracking-setup",
    z.object({ collector_url: z.nullable(z.string()) }),
    undefined,
    signal,
  )
  return data.collector_url
}

export async function readFaviconUrl(signal?: AbortSignal) {
  const { data } = await read(
    "/api/v1/favicon-config",
    z.object({ favicon_url: z.nullable(z.string()) }),
    undefined,
    signal,
  )
  return data.favicon_url
}

export async function canCreateSites(signal?: AbortSignal) {
  const response = await fetch(adminSitesPath, { cache: "no-store", redirect: "error", signal })
  if (response.status === 204) return true
  if (response.status === 404) return false
  if (response.status === 401 || response.status === 403)
    throw new Error(
      "Dashboard access was denied. Sign in with an account allowed to administer sites.",
    )
  throw new Error(
    "Could not check site administration. Check that the dashboard API is reachable, then try again.",
  )
}

export async function createSite(host: string) {
  const response = await fetch(adminSitesPath, {
    method: "POST",
    cache: "no-store",
    redirect: "error",
    headers: { "Content-Type": "application/json", "X-Bucketstream-Admin": "1" },
    body: JSON.stringify({ host }),
  })
  if (!response.ok) {
    const body = await response.json().catch(() => undefined)
    throw new Error(
      typeof body?.error === "string" ? body.error : "Bucketstream could not add this site.",
    )
  }
  return siteSchema.parse(await response.json())
}

export async function setEventGoal(site: string, name: string, enabled: boolean) {
  return updateSetting(site, "goals", { name, enabled })
}

export function setFunnel(
  site: string,
  name: string,
  steps: FunnelStep[] | null,
  previous: FunnelStep[] | null,
) {
  return updateSetting(site, "funnels", { name, steps, previous })
}

async function updateSetting(site: string, section: "goals" | "funnels", change: object) {
  const response = await fetch(`${adminSitesPath}/${encodeURIComponent(site)}/${section}`, {
    method: "PUT",
    redirect: "error",
    headers: { "Content-Type": "application/json", "X-Bucketstream-Admin": "1" },
    body: JSON.stringify(change),
  })
  if (!response.ok) {
    const body = await response.json().catch(() => undefined)
    throw new Error(body?.error || "Could not save these site settings.")
  }
}

export async function readRealtime(site: string, host?: string, signal?: AbortSignal) {
  const query = host ? new URLSearchParams({ host }) : undefined
  const { data } = await read(sitePath(site, "realtime"), realtimeSchema, query, signal)
  return data
}

export function readOverview(range: Range, signal?: AbortSignal) {
  const query = new URLSearchParams(range)
  return queueReport(() => read("/api/v1/overview", overviewSchema, query, signal), signal)
}

export function readDashboard(
  site: string,
  range: Range,
  host?: string,
  measure: Measure = "count",
  refresh = false,
  signal?: AbortSignal,
) {
  const query = new URLSearchParams(range)
  if (host) query.set("host", host)
  query.set("measure", measure)
  if (refresh) query.set("refresh", "true")
  return queueReport(
    () => read(sitePath(site, "dashboard"), dashboardSchema, query, signal),
    signal,
  )
}

export function readBreakdowns(
  site: string,
  range: Range,
  { section, measure, signal }: BreakdownSelection & { signal?: AbortSignal },
) {
  const query = new URLSearchParams({ ...range, section, measure, include_funnels: "false" })
  return queueReport(
    () => read(sitePath(site, "breakdowns"), breakdownSchema, query, signal),
    signal,
  )
}

export class InvalidReportRange extends Error {}
export class DashboardAccessDenied extends Error {}

export function retryDashboardRead(failures: number, error: Error) {
  return (
    failures < 1 && !(error instanceof DashboardAccessDenied || error instanceof InvalidReportRange)
  )
}

export function staleReportInterval(
  {
    state,
  }: {
    state: { data?: { stale: boolean }; error: Error | null }
  },
  interval: number | false = false,
) {
  if (state.error instanceof InvalidReportRange || state.error instanceof DashboardAccessDenied)
    return false
  return state.data?.stale ? 5_000 : interval
}

// The server shares two historical query slots between stats and breakdowns.
const activeReports = new Set<Promise<void>>()

async function queueReport<T>(load: () => Promise<T>, signal?: AbortSignal) {
  while (activeReports.size >= 2) {
    signal?.throwIfAborted()
    await Promise.race(activeReports)
  }
  signal?.throwIfAborted()
  const report = load()
  const done = report.then(
    () => {
      activeReports.delete(done)
    },
    () => {
      activeReports.delete(done)
    },
  )
  activeReports.add(done)
  return report
}

function sitePath(site: string, route: "realtime" | "breakdowns" | "dashboard") {
  return `/api/v1/sites/${encodeURIComponent(site)}/${route}`
}

// During a rolling upgrade the API can still return a message without a code.
function legacyReportCode(message: unknown) {
  switch (message) {
    case "historical query capacity reached":
      return "REPORT_CAPACITY_REACHED"
    case "historical stats are temporarily unavailable":
      return "STATS_UNAVAILABLE"
    case "historical breakdowns are temporarily unavailable":
      return "BREAKDOWNS_UNAVAILABLE"
  }
}

async function read<T>(
  path: string,
  schema: z.ZodMiniType<T>,
  query?: URLSearchParams,
  signal?: AbortSignal,
) {
  const response = await fetch(query ? `${path}?${query}` : path, {
    headers: { Accept: "application/json" },
    cache: "no-store",
    redirect: "manual",
    signal,
  })
  // The protected API serves JSON directly. Gateways may redirect expired
  // sessions to a sign-in page instead of returning a challenge.
  if (response.type === "opaqueredirect" || (response.status >= 300 && response.status < 400))
    throw new DashboardAccessDenied("Dashboard access was denied.")
  switch (response.status) {
    case 400: {
      const body = await response.json().catch(() => undefined)
      const RequestError = query?.has("from") ? InvalidReportRange : Error
      throw new RequestError(
        typeof body?.error === "string"
          ? body.error
          : path === "/api/v1/sites"
            ? "Bucketstream could not load sites."
            : query?.has("from")
              ? "Bucketstream could not load this range."
              : "Bucketstream could not load the requested data.",
      )
    }
    case 401:
    case 403:
      throw new DashboardAccessDenied("Dashboard access was denied.")
    case 404:
      throw new Error("Bucketstream could not find this resource.")
    case 429:
      throw new Error("Report refresh is temporarily limited. Try again in 30 seconds.")
    case 503: {
      const body = await response.json().catch(() => undefined)
      const code = body?.code ?? legacyReportCode(body?.error)
      if (code === "REPORT_CAPACITY_REACHED") {
        const delay = response.headers.get("Retry-After")
        const seconds = delay && /^\d{1,6}$/.test(delay) ? Number(delay) : 0
        const retry = seconds
          ? `Try again in ${seconds} ${seconds === 1 ? "second" : "seconds"}.`
          : "Try again shortly."
        throw new Error(`The report server is busy processing other reports. ${retry}`)
      }
      if (code === "STATS_UNAVAILABLE")
        throw new Error("Traffic totals could not be calculated. Try again shortly.")
      if (code === "BREAKDOWNS_UNAVAILABLE")
        throw new Error("Traffic breakdowns could not be calculated. Try again shortly.")
      if (code === "DASHBOARD_UNAVAILABLE" || code === "OVERVIEW_UNAVAILABLE")
        throw new Error("The traffic report could not be calculated. Try again shortly.")
      if (code === "REALTIME_UNAVAILABLE")
        throw new Error("Recent activity could not be loaded. Try again shortly.")
      throw new Error("Bucketstream is temporarily unavailable. Try again shortly.")
    }
  }
  if (!response.ok) throw new Error("Bucketstream could not load the requested data.")
  const data = schema.safeParse(await response.json())
  if (!data.success) throw new Error("Bucketstream returned an unexpected response.")
  return {
    data: data.data,
    stale: response.headers.get("X-Bucketstream-Report-Cache") === "STALE",
  }
}

export function errorMessage(error: unknown): string {
  if (error instanceof TypeError)
    return "Could not reach Bucketstream. Check that the API is running."
  if (error instanceof SyntaxError)
    return "The dashboard received a response that wasn't valid JSON."
  return error instanceof Error ? error.message : "Bucketstream could not complete the request."
}
