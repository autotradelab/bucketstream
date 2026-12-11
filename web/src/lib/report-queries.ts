import { queryOptions, skipToken } from "@tanstack/react-query"
import { type Range, readDashboard, readOverview, type Site, staleReportInterval } from "./api.ts"

export const sitesKey = ["bucketstream", "sites"] as const

export const reportCacheOptions = {
  staleTime: 30_000,
  refetchInterval: staleReportInterval,
}

export function overviewQueryOptions(sites: Site[], range: Range) {
  return queryOptions({
    queryKey: ["bucketstream", "overview", range, sites.map(({ id }) => id)],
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
  return queryOptions({
    queryKey,
    queryFn: site
      ? ({ signal, client }) =>
          readDashboard(site.id, range, host, client.getQueryState(queryKey)?.isInvalidated, signal)
      : skipToken,
    ...reportCacheOptions,
    retry: 1,
  })
}
