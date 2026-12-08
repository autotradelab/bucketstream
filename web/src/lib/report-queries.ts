import { queryOptions, skipToken, useQuery } from "@tanstack/react-query"
import {
  type Range,
  readBreakdowns,
  readStats,
  type Site,
  staleReportInterval,
  statsKey,
} from "./api"
import type { BreakdownSection, Measure } from "./reporting"

export const reportCacheOptions = {
  staleTime: 30_000,
  refetchInterval: staleReportInterval,
}

export function statsQueryOptions(site: string | undefined, range: Range, host?: string) {
  return queryOptions({
    queryKey: statsKey(site, range, host),
    queryFn: site ? ({ signal }) => readStats(site, range, host, false, signal) : skipToken,
    ...reportCacheOptions,
  })
}

export type BreakdownScope = { site?: Site; host?: string; range: Range }
export const scopeKey = ({ site, host, range }: BreakdownScope) =>
  ["bucketstream", "scoped-breakdowns", site?.id, host, range, site?.goals, site?.funnels] as const

export function useScopedBreakdown(
  scope: BreakdownScope,
  section: BreakdownSection,
  measure: Measure,
  enabled: boolean,
) {
  const { site, host, range } = scope
  const queryKey = [...scopeKey(scope), section, measure] as const
  return useQuery({
    queryKey,
    enabled,
    queryFn: site
      ? ({ signal, client }) =>
          readBreakdowns(
            site.id,
            range,
            host,
            signal,
            section === "visible" && !!site.funnels?.length,
            client.getQueryState(queryKey)?.isInvalidated === true,
            { section, measure },
          )
      : skipToken,
    ...reportCacheOptions,
    retry: 1,
  })
}
