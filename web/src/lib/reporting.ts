import * as z from "zod/mini"
import {
  type RowSchema as breakdownRow,
  ReportSchema as breakdownSchema,
  type DimensionSchema,
  DashboardSchema as dashboardSchema,
  type FunnelSchema as funnel,
  type StepSchema as funnelStep,
  type HostStatsSchema as hostCounts,
  OverviewSchema as overviewSchema,
  RealtimeSchema as realtimeSchema,
  SiteSchema as siteSchema,
  StatsSchema as statsSchema,
} from "./reports.generated.ts"

export { breakdownSchema, dashboardSchema, overviewSchema, realtimeSchema, siteSchema, statsSchema }
export type Funnel = z.infer<typeof funnel>
export type FunnelStep = z.infer<typeof funnelStep>
export const sitesSchema = z.array(siteSchema)

export const dimensions = {
  channels: { plural: "channels", singular: "Channel", icon: "channel", color: "acquisition" },
  sources: { plural: "sources", singular: "Source", icon: "origin", color: "acquisition" },
  referrers: { plural: "referrers", singular: "Referrer", icon: "origin", color: "acquisition" },
  pages: { plural: "pages", singular: "Page" },
  entry_pages: { plural: "entry pages", singular: "Entry page" },
  exit_pages: { plural: "exit pages", singular: "Exit page" },
  countries: { plural: "countries", singular: "Country", icon: "country", color: "geography" },
  regions: { plural: "regions", singular: "Region", icon: "country", color: "geography" },
  cities: { plural: "cities", singular: "City", icon: "country", color: "geography" },
  browsers: { plural: "browsers", singular: "Browser", icon: "browser" },
  operating_systems: {
    plural: "operating systems",
    singular: "Operating system",
    icon: "operating-system",
  },
  devices: { plural: "devices", singular: "Device", icon: "device" },
  campaigns: { plural: "campaigns", singular: "Campaign name", color: "acquisition" },
  campaign_sources: { plural: "UTM sources", singular: "UTM source", color: "acquisition" },
  campaign_media: { plural: "UTM mediums", singular: "UTM medium", color: "acquisition" },
  campaign_content: { plural: "UTM content values", singular: "UTM content", color: "acquisition" },
  campaign_terms: { plural: "UTM terms", singular: "UTM term", color: "acquisition" },
  events: { plural: "custom events", singular: "Event", color: "custom" },
} as const satisfies Record<z.infer<typeof DimensionSchema>, unknown>

export type BreakdownDimension = keyof typeof dimensions
export type BreakdownSection = BreakdownDimension | "visible"
export type Measure = "count" | "visitors"
export type BreakdownSelection = { section: BreakdownSection; measure: Measure }

export type Stats = z.infer<typeof statsSchema>
export type Site = z.infer<typeof siteSchema>
export type HostCounts = z.infer<typeof hostCounts>
export type Range = { from: string; to: string; interval: Stats["interval"] }
export type BreakdownRow = z.infer<typeof breakdownRow>
export type Breakdowns = z.infer<typeof breakdownSchema>

export const metricDefinitions = {
  unique_visitors: {
    title: "Unique visitors",
    series: "Daily unique visitors",
    color: "unique_visitors",
  },
  total_visits: { title: "Total visits", series: "Daily visits", color: "total_visits" },
  pageviews: { title: "Pageviews", series: "Pageviews", color: "pageviews" },
  views_per_visit: { title: "Views per visit" },
  bounce_rate: { title: "Bounce rate", card: true },
  visit_duration_seconds: {
    title: "Visit duration",
    series: "Average visit duration",
    color: "engagement",
    card: true,
  },
  events: { title: "Total events", series: "Total events", color: "events", card: true },
  custom: { title: "Custom events", series: "Custom events", color: "custom", card: true },
} as const
export type ReportMetric = keyof typeof metricDefinitions
export type TrafficChartVariant = "area" | "bar"
export type ChartMetric = {
  [K in ReportMetric]: (typeof metricDefinitions)[K] extends { series: string } ? K : never
}[ReportMetric]
export const reportMetrics = Object.keys(metricDefinitions) as ReportMetric[]
export const sideMetrics = reportMetrics.filter((key) => "card" in metricDefinitions[key])
export const mainMetrics = reportMetrics.filter((key) => !("card" in metricDefinitions[key]))
export const reportMetricTitle = (metric: ReportMetric) => metricDefinitions[metric].title

export function isChartMetric(metric: ReportMetric): metric is ChartMetric {
  return "series" in metricDefinitions[metric]
}

export function hasChartSeries(stats: Stats, metric: ReportMetric): metric is ChartMetric {
  if (!isChartMetric(metric)) return false
  if (metric === "custom" || metric === "events" || metric === "pageviews") return true
  return stats.series.some((point) => point[metric] != null)
}
