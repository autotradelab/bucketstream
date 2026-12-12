import { hashKey, queryOptions, skipToken } from "@tanstack/react-query"
import {
  type Range,
  readBreakdowns,
  readDashboard,
  readOverview,
  retryDashboardRead,
  type Site,
  staleReportInterval,
} from "./api.ts"
import { rollingReportRefreshMs } from "./range.ts"
import type { Measure } from "./reporting.ts"

export const sitesKey = ["bucketstream", "sites"] as const
type BreakdownReport = Awaited<ReturnType<typeof readBreakdowns>>
type OverviewReport = Awaited<ReturnType<typeof readOverview>>
type DashboardReport = Awaited<ReturnType<typeof readDashboard>>

function reportCacheOptions(range: Range) {
  const daily = range.interval === "day"
  return {
    staleTime: 30_000,
    retry: retryDashboardRead,
    // The rolling hourly view already advances its query key on a timer and on focus.
    refetchOnWindowFocus: daily,
    refetchInterval(query: Parameters<typeof staleReportInterval>[0]) {
      return staleReportInterval(query, daily ? rollingReportRefreshMs : false)
    },
  }
}

function followsRollingRange(
  key: readonly unknown[],
  previousKey: readonly unknown[],
  rangeIndex: number,
) {
  const range = key[rangeIndex] as Range
  const previous = previousKey[rangeIndex] as Range | undefined
  if (range.interval !== "hour" || previous?.interval !== "hour") return false
  const elapsed = Date.parse(range.to) - Date.parse(previous.to)
  return (
    elapsed > 0 &&
    elapsed <= rollingReportRefreshMs * 2 &&
    hashKey(key.filter((_, index) => index !== rangeIndex)) ===
      hashKey(previousKey.filter((_, index) => index !== rangeIndex))
  )
}

export function overviewQueryOptions(sites: Site[], range: Range) {
  const queryKey = ["bucketstream", "overview", range, sites.map(({ id }) => id)] as const
  return queryOptions<OverviewReport, Error, OverviewReport, typeof queryKey>({
    queryKey,
    placeholderData: (data, previous) =>
      previous && followsRollingRange(queryKey, previous.queryKey, 2) ? data : undefined,
    enabled: sites.length > 0,
    queryFn: async ({ signal, client }) => {
      const result = await readOverview(range, signal)
      // Another tab can add a site. Resolve card links against the full site list,
      // including goals and funnels that the overview intentionally omits.
      const overview = result.data.sites
      if (
        overview.length !== sites.length ||
        overview.some(({ id, host }, i) => id !== sites[i].id || host !== sites[i].host)
      ) {
        await client.invalidateQueries({ queryKey: sitesKey }, { cancelRefetch: false })
      }
      return result
    },
    ...reportCacheOptions(range),
  })
}

export const dashboardKey = (
  site: Site | undefined,
  range: Range,
  host?: string,
  measure: Measure = "count",
) =>
  ["bucketstream", "dashboard", site?.id, host, range, site?.goals, site?.funnels, measure] as const

export function dashboardQueryOptions(
  site: Site | undefined,
  range: Range,
  host?: string,
  measure: Measure = "count",
) {
  const queryKey = dashboardKey(site, range, host, measure)
  return queryOptions<DashboardReport, Error, DashboardReport, typeof queryKey>({
    queryKey,
    placeholderData: (data, previous) => {
      if (!data || !previous) return undefined
      if (followsRollingRange(queryKey, previous.queryKey, 4)) return data
      // Only a measure switch can reuse the headline, goals and funnels while
      // fetching new rankings. Never show pageview rows as visitor rankings.
      if (hashKey(queryKey.slice(0, -1)) !== hashKey(previous.queryKey.slice(0, -1)))
        return undefined
      const { stats, breakdowns } = data.data
      const { events, entry_pages, exit_pages } = breakdowns.sections
      return {
        ...data,
        data: {
          stats,
          breakdowns: { ...breakdowns, sections: { events, entry_pages, exit_pages } },
        },
      }
    },
    queryFn: site
      ? ({ signal, client }) =>
          readDashboard(
            site.id,
            range,
            host,
            measure,
            client.getQueryState(queryKey)?.isInvalidated,
            signal,
          )
      : skipToken,
    ...reportCacheOptions(range),
  })
}

// Keep visitor-ranked page suggestions alongside the most viewed pages. Events
// only have counts and can share one result between goals and the funnel editor.
export function settingsQueryOptions(
  site: Site,
  range: Range,
  section: "events" | "pages",
  enabled: boolean,
) {
  const measure = section === "events" ? "count" : "visitors"
  const goals = section === "events" ? site.goals : undefined
  return queryOptions({
    queryKey: ["bucketstream", "breakdowns", site.id, range, section, measure, goals],
    queryFn: ({ signal }) => readBreakdowns(site.id, range, { section, measure, signal }),
    select: (report: BreakdownReport) => report.data.sections[section],
    enabled,
    ...reportCacheOptions(range),
  })
}
