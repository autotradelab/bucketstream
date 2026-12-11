import { hashKey, queryOptions, skipToken } from "@tanstack/react-query"
import { type Range, readDashboard, readOverview, type Site, staleReportInterval } from "./api.ts"
import { rollingReportRefreshMs } from "./range.ts"

export const sitesKey = ["bucketstream", "sites"] as const
type OverviewReport = Awaited<ReturnType<typeof readOverview>>
type DashboardReport = Awaited<ReturnType<typeof readDashboard>>

export const reportCacheOptions = {
  staleTime: 30_000,
  refetchInterval: staleReportInterval,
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
    ...reportCacheOptions,
    retry: 1,
  })
}

export const dashboardKey = (site: Site | undefined, range: Range, host?: string) =>
  ["bucketstream", "dashboard", site?.id, host, range, site?.goals, site?.funnels] as const

export function dashboardQueryOptions(site: Site | undefined, range: Range, host?: string) {
  const queryKey = dashboardKey(site, range, host)
  return queryOptions<DashboardReport, Error, DashboardReport, typeof queryKey>({
    queryKey,
    placeholderData: (data, previous) =>
      previous && followsRollingRange(queryKey, previous.queryKey, 4) ? data : undefined,
    queryFn: site
      ? ({ signal, client }) =>
          readDashboard(site.id, range, host, client.getQueryState(queryKey)?.isInvalidated, signal)
      : skipToken,
    ...reportCacheOptions,
    retry: 1,
  })
}
