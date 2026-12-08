import { Button } from "@astryxdesign/core/Button"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Link } from "@astryxdesign/core/Link"
import { Text } from "@astryxdesign/core/Text"
import { useQueries, useQuery } from "@tanstack/react-query"
import { type ReactNode, useState } from "react"
import { Link as RouterLink, useLocation } from "react-router"
import { CartesianGrid, Line, LineChart, XAxis, YAxis } from "recharts"
import type { Range, Site } from "../lib/api"
import { errorMessage } from "../lib/api"
import { chartColors } from "../lib/chart-colors"
import { combineReports } from "../lib/combine-reports"
import { dashboardHref } from "../lib/dashboard-search"
import { formatBucket, formatRange, number } from "../lib/range"
import { statsQueryOptions } from "../lib/report-queries"
import type { ReportMetric } from "../lib/reporting"
import { AnalyticsPanel } from "./AnalyticsPanel"
import { BrandAvatar } from "./BrandAvatar"
import { TrafficReportPanel } from "./TrafficReportPanel"
import { ChartContainer, ChartTooltip, ChartTooltipContent } from "./ui/chart"

const SITE_LIMIT = 15
const WEBSITES_PER_PAGE = 15

export function SiteOverview({
  sites,
  range,
  addWebsite,
}: {
  sites: Site[]
  range: Range
  addWebsite: ReactNode
}) {
  const [page, setPage] = useState(0)
  const pageCount = Math.max(1, Math.ceil(sites.length / WEBSITES_PER_PAGE))
  const currentPage = Math.min(page, pageCount - 1)
  const offset = currentPage * WEBSITES_PER_PAGE
  const pageSites = sites.slice(offset, offset + WEBSITES_PER_PAGE)
  return (
    <VStack gap={4}>
      <CombinedTraffic sites={sites} range={range} websiteCount={sites.length} />

      <VStack gap={3} className="grid grid-cols-1 md:grid-cols-3 gap-5">
        <Heading level={2} className="col-span-full">
          Websites
        </Heading>
        {pageSites.map((website) => (
          <WebsiteCard key={website.id} website={website} range={range} />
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
  sites,
  range,
  websiteCount,
}: {
  sites: Site[]
  range: Range
  websiteCount: number
}) {
  const [metric, setMetric] = useState<ReportMetric>("pageviews")
  const visibleSites = sites.slice(0, SITE_LIMIT)
  const results = useQueries({
    queries: visibleSites.map((site) => statsQueryOptions(site.id, range)),
  })
  const reports = results.flatMap((result) => (result.data ? [result.data.data] : []))
  const error = results.find((result) => result.error)?.error
  const loading = results.some((result) => result.isPending)
  const combined = loading ? undefined : combineReports(reports)
  const failedReports = results.filter((result) => result.isError)

  return (
    <VStack gap={3}>
      <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap">
        <Heading level={2} id="overview">
          Combined traffic
        </Heading>
        <Text type="supporting" color="secondary">
          {sites.length > SITE_LIMIT
            ? `Combined totals: first ${SITE_LIMIT} of ${sites.length} websites`
            : `${websiteCount} ${websiteCount === 1 ? "website" : "websites"}`}
        </Text>
      </HStack>
      {failedReports.length ? (
        <AnalyticsPanel variant="red" padding={3}>
          <HStack hAlign="between" vAlign="center" gap={2} wrap="wrap">
            <Text color="inherit" role="alert">
              {error && combined && reports.length < visibleSites.length
                ? `Totals include ${reports.length} of ${visibleSites.length} websites. ${errorMessage(error)}`
                : errorMessage(failedReports[0].error)}
            </Text>
            <Button
              label="Retry reports"
              size="sm"
              onClick={() => {
                for (const result of failedReports) void result.refetch({ cancelRefetch: false })
              }}
            />
          </HStack>
        </AnalyticsPanel>
      ) : null}
      <TrafficReportPanel
        loading={loading}
        report={combined}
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

function WebsiteCard({ website, range }: { website: Site; range: Range }) {
  const { search } = useLocation()
  const host = website.host
  const result = useQuery(statsQueryOptions(website.id, range))
  const data = result.data?.data.series ?? []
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
            {result.data
              ? `${number.format(result.data.data.pageviews)} pageviews`
              : result.isPending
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
        {result.isError && (
          <>
            <Text role="alert">{errorMessage(result.error)}</Text>
            <Button label="Retry" onClick={() => void result.refetch()} />
          </>
        )}
      </VStack>
    </AnalyticsPanel>
  )
}
