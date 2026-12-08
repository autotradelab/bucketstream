import * as z from "zod/mini"

const count = z.int().check(z.nonnegative())
const funnelStep = z.object({ kind: z.enum(["page", "event"]), value: z.string() })
const funnel = z.object({ name: z.string(), steps: z.array(funnelStep) })
export type Funnel = z.infer<typeof funnel>
export type FunnelStep = z.infer<typeof funnelStep>
export const siteSchema = z.object({
  id: z.string(),
  host: z.string(),
  funnels: z.optional(z.array(funnel)),
  goals: z.optional(z.array(z.string())),
})
export const sitesSchema = z.array(siteSchema)
const totals = z.object({ events: count, pageviews: count })
const hostCounts = z.extend(totals, { host: z.string() })
const siteCounts = z.extend(totals, { site: z.string(), hosts: z.array(hostCounts) })
export const realtimeSchema = z.extend(siteCounts, { window_seconds: z.int().check(z.positive()) })
export const statsSchema = z.extend(siteCounts, {
  rolled_up: z.optional(z.boolean()),
  unique_visitors: z.nullable(count),
  total_visits: z.nullable(count),
  session_pageviews: z.optional(z.nullable(count)),
  views_per_visit: z.nullable(z.number()),
  bounce_rate: z.nullable(z.number()),
  visit_duration_seconds: z.nullable(z.number()),
  from: z.iso.datetime({ offset: true }),
  to: z.iso.datetime({ offset: true }),
  interval: z.enum(["hour", "day"]),
  series: z.array(
    z.extend(totals, {
      start: z.iso.datetime({ offset: true }),
      unique_visitors: z.optional(count),
      total_visits: z.optional(count),
      visit_duration_seconds: z.optional(z.nullable(z.number())),
    }),
  ),
})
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
} as const

export type BreakdownDimension = keyof typeof dimensions
export type BreakdownSection = BreakdownDimension | "visible"
export type Measure = "count" | "visitors"
export type BreakdownSelection = { section: BreakdownSection; measure: Measure }

const breakdownRow = z.object({
  label: z.string(),
  country: z.nullable(z.string()),
  count,
  visitors: z.nullable(count),
  icon_host: z.optional(z.string()),
})
export const breakdownSchema = z.object({
  visitor_count_accuracy: z.optional(z.enum(["exact", "estimated", "unavailable"])),
  funnels: z.optional(z.array(z.extend(funnel, { reached: z.array(count) }))),
  funnel_limit_reached: z.optional(z.boolean()),
  funnel_raw_from: z.optional(z.int()),
  rolled_up: z.optional(z.boolean()),
  referrer_coverage: z.optional(z.object({ recorded_pageviews: count, total_pageviews: count })),
  sections: z.partialRecord(
    z.enum(Object.keys(dimensions) as BreakdownDimension[]),
    z.array(breakdownRow),
  ),
})

export const overviewSchema = z.object({ sites: sitesSchema, reports: z.array(statsSchema) })
export const dashboardSchema = z.object({ stats: statsSchema, breakdowns: breakdownSchema })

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
