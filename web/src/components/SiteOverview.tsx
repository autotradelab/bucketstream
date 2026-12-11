import { Button } from "@astryxdesign/core/Button"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Link } from "@astryxdesign/core/Link"
import { Text } from "@astryxdesign/core/Text"
import { useQuery } from "@tanstack/react-query"
import { type ReactNode, useState } from "react"
import { Link as RouterLink, useLocation } from "react-router"
import { CartesianGrid, Line, LineChart, XAxis, YAxis } from "recharts"
import type { Range, Site, Stats } from "../lib/api"
import { errorMessage, InvalidReportRange } from "../lib/api"
import { chartColors } from "../lib/chart-colors"
import { combineReports } from "../lib/combine-reports"
import { dashboardHref } from "../lib/dashboard-search"
import { formatBucket, formatRange, number } from "../lib/range"
import { overviewQueryOptions } from "../lib/report-queries"
import type { ReportMetric } from "../lib/reporting"
import { AnalyticsPanel } from "./AnalyticsPanel"
import { BrandAvatar } from "./BrandAvatar"
import { TrafficReportPanel } from "./TrafficReportPanel"
import { ChartContainer, ChartTooltip, ChartTooltipContent } from "./ui/chart"

const WEBSITES_PER_PAGE = 15

export function SiteOverview({
  sites: discoveredSites,
  range,
  addWebsite,
}: {
  sites: Site[]
  range: Range
  addWebsite: ReactNode
}) {
  const [page, setPage] = useState(0)
  const result = useQuery(overviewQueryOptions(discoveredSites, range))
  const sites = result.data?.data.sites ?? discoveredSites
  const reports = result.error instanceof InvalidReportRange ? undefined : result.data?.data.reports
  const bySite = new Map(reports?.map((report) => [report.site, report]))
  const loading = result.isFetching && !reports
  const pageCount = Math.max(1, Math.ceil(sites.length / WEBSITES_PER_PAGE))
  const currentPage = Math.min(page, pageCount - 1)
  const offset = currentPage * WEBSITES_PER_PAGE
  const pageSites = sites.slice(offset, offset + WEBSITES_PER_PAGE)
  return (
    <VStack gap={4}>
      <CombinedTraffic
        report={reports && combineReports(reports)}
        websiteCount={sites.length}
        range={range}
        loading={loading}
        error={result.error}
        onRetry={() => void result.refetch()}
      />

      <VStack gap={3} className="grid grid-cols-1 md:grid-cols-3 gap-5">
        <Heading level={2} className="col-span-full">
          Websites
        </Heading>
        {pageSites.map((website) => (
          <WebsiteCard
            key={website.id}
            website={website}
            report={bySite.get(website.id)}
            range={range}
            loading={loading}
          />
        ))}
        {addWebsite}
        {pageCount > 1 ? (
          <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap" className="col-span-full">
            <Text type="supporting" color="secondary">
              {offset + 1}–{offset + pageSites.length} of {sites.length} websites
            </Text>
            <HStack gap={2}>
              <Button
                label="Previous"
                size="sm"
                isDisabled={currentPage === 0}
                onClick={() => setPage(currentPage - 1)}
              />
              <Button
                label="Next"
                size="sm"
                isDisabled={currentPage === pageCount - 1}
                onClick={() => setPage(currentPage + 1)}
              />
            </HStack>
          </HStack>
        ) : null}
      </VStack>
    </VStack>
  )
}

function CombinedTraffic({
  report,
  range,
  websiteCount,
  loading,
  error,
  onRetry,
}: {
  report?: Stats
  range: Range
  websiteCount: number
  loading: boolean
  error: Error | null
  onRetry: () => void
}) {
  const [metric, setMetric] = useState<ReportMetric>("pageviews")

  return (
    <VStack gap={3}>
      <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap">
        <Heading level={2} id="overview">
          Combined traffic
        </Heading>
        <Text type="supporting" color="secondary">
          {websiteCount} {websiteCount === 1 ? "website" : "websites"}
        </Text>
      </HStack>
      {error ? (
        <AnalyticsPanel variant="red" padding={3}>
          <HStack hAlign="between" vAlign="center" gap={2} wrap="wrap">
            <Text color="inherit" role="alert">
              {errorMessage(error)}
            </Text>
            <Button label="Retry reports" size="sm" onClick={onRetry} />
          </HStack>
        </AnalyticsPanel>
      ) : null}
      <TrafficReportPanel
        loading={loading}
        report={report}
        metric={metric}
        onMetric={setMetric}
        rangeLabel={formatRange(range)}
        emptyMessage={
          loading
            ? "Loading combined traffic…"
            : error
              ? "Traffic unavailable"
              : "No traffic in this range"
        }
      />
    </VStack>
  )
}

function WebsiteCard({
  website,
  range,
  report,
  loading,
}: {
  website: Site
  range: Range
  report?: Stats
  loading: boolean
}) {
  const { search } = useLocation()
  const host = website.host
  const data = report?.series ?? []
  const config = { pageviews: { label: "Pageviews", color: chartColors.pageviews } }
  return (
    <AnalyticsPanel className="relative min-w-0 border border-border bg-background [&_h3]:text-lg [&_.recharts-cartesian-axis]:hidden">
      <VStack gap={4}>
        <HStack hAlign="between" vAlign="start" gap={3} wrap="wrap" className="flex-col">
          <HStack gap={2} vAlign="center">
            <BrandAvatar label={host} kind="origin" />
            <Heading level={3}>
              <Link as={RouterLink} href={dashboardHref(`/${search}`, { site: host, host: null })}>
                {host}
              </Link>
            </Heading>
          </HStack>
          <Text type="supporting">
            {report
              ? `${number.format(report.pageviews)} pageviews`
              : loading
                ? "Loading traffic…"
                : "Traffic unavailable"}
          </Text>
        </HStack>
        {data.length ? (
          <ChartContainer config={config} className="h-40 w-full">
            <LineChart
              data={data}
              accessibilityLayer
              margin={{ top: 8, right: 8, bottom: 0, left: 0 }}
            >
              <CartesianGrid vertical={false} />
              <XAxis
                dataKey="start"
                tickLine={false}
                axisLine={false}
                minTickGap={32}
                tickFormatter={(value) => formatBucket(value, range.interval)}
              />
              <YAxis width={36} tickLine={false} axisLine={false} allowDecimals={false} />
              <ChartTooltip
                content={
                  <ChartTooltipContent
                    labelFormatter={(value) =>
                      typeof value === "string" ? formatBucket(value, range.interval) : value
                    }
                  />
                }
              />
              <Line
                dataKey="pageviews"
                type="linear"
                stroke={chartColors.pageviews}
                strokeWidth={2.5}
                dot={data.length === 1}
                isAnimationActive={false}
              />
            </LineChart>
          </ChartContainer>
        ) : null}
      </VStack>
    </AnalyticsPanel>
  )
}
