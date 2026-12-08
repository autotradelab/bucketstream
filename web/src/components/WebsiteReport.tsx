import { Heading } from "@astryxdesign/core/Heading"
import { VStack } from "@astryxdesign/core/Layout"
import { Text } from "@astryxdesign/core/Text"
import { useId, useState, useSyncExternalStore } from "react"
import { errorMessage, type Stats } from "../lib/api"
import { hasChartSeries, type ReportMetric, reportMetricTitle, sideMetrics } from "../lib/reporting"
import { AnalyticsPanel } from "./AnalyticsPanel"
import { BreakdownPanels, type BreakdownPanelsProps } from "./BreakdownPanels"
import TrafficChart, { BounceRateChart, metricValue } from "./TrafficChart"

import { TrafficReportPanel } from "./TrafficReportPanel"

const layoutQueries = ["(min-width: 64rem)", "(min-width: 80rem)"]
const preferenceKey = "bucketstream.chartLayout"

function subscribeToWidth(update: () => void) {
  const queries = layoutQueries.map((query) => window.matchMedia(query))
  for (const media of queries) media.addEventListener("change", update)
  return () => {
    for (const media of queries) media.removeEventListener("change", update)
  }
}
const widthTier = () => layoutQueries.filter((query) => window.matchMedia(query).matches).length

export function WebsiteReport({
  report,
  compact = false,
  breakdownPanels,
  loading,
  chartError,
  metric,
  onMetric,
}: {
  report?: Stats
  compact?: boolean
  breakdownPanels: BreakdownPanelsProps
  loading: boolean
  chartError: unknown
  metric: ReportMetric
  onMetric: (metric: ReportMetric) => void
}) {
  const width = useSyncExternalStore(subscribeToWidth, widthTier, () => 0)
  const [layout, setLayout] = useState(() => {
    try {
      return window.localStorage.getItem(preferenceKey)
    } catch {
      return null
    }
  })
  const split = !compact && width > 0 && (layout === "cards" || (layout !== "full" && width === 2))
  function toggleLayout() {
    const next = split ? "full" : "cards"
    setLayout(next)
    try {
      window.localStorage.setItem(preferenceKey, next)
    } catch {
      /* Storage is optional. */
    }
  }
  const chartId = useId()
  return (
    <VStack gap={compact ? 3 : 5}>
      <VStack gap={4} className={split ? "grid grid-cols-3 items-stretch" : "grid grid-cols-1"}>
        <VStack gap={0} className={split ? "min-w-0 col-span-2" : "min-w-0"}>
          <TrafficReportPanel
            compact={compact}
            split={split}
            onToggleLayout={!compact && width > 0 ? toggleLayout : undefined}
            chartId={chartId}
            loading={loading}
            hideRange
            report={report}
            metric={metric}
            onMetric={onMetric}
            error={chartError ? errorMessage(chartError) : undefined}
            emptyMessage={
              chartError
                ? "Traffic report unavailable"
                : loading
                  ? "Loading traffic…"
                  : "No events in this range"
            }
          />
        </VStack>
        {split && (
          <VStack
            gap={4}
            className="grid grid-cols-2 grid-rows-2 [&_[data-chart]]:h-0 [&_[data-chart]]:flex-1"
          >
            {sideMetrics.map((key) => (
              <AnalyticsPanel
                key={key}
                role="button"
                aria-controls={chartId}
                tabIndex={0}
                aria-label={`Show ${reportMetricTitle(key).toLowerCase()} in the main chart`}
                aria-pressed={metric === key}
                onClick={() => onMetric(key)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault()
                    onMetric(key)
                  }
                }}
                className="relative min-w-0 border border-border bg-background cursor-pointer text-left transition-colors hover:bg-muted/50 aria-pressed:bg-muted aria-pressed:border-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
              >
                <VStack gap={2} className="group/traffic-card min-h-0 flex-1">
                  <Text type="supporting" className="min-w-0">
                    {reportMetricTitle(key)}
                  </Text>
                  <Heading level={3} type="display-3">
                    {metricValue(report, key)}
                  </Heading>
                  {report && hasChartSeries(report, key) && (
                    <TrafficChart stats={report} metric={key} compact revealAxes />
                  )}
                  {key === "bounce_rate" && report?.bounce_rate != null && (
                    <BounceRateChart rate={report.bounce_rate} compact />
                  )}
                </VStack>
              </AnalyticsPanel>
            ))}
          </VStack>
        )}
      </VStack>
      {(breakdownPanels.report || breakdownPanels.loading) && (
        <BreakdownPanels {...breakdownPanels} compact={compact} />
      )}
    </VStack>
  )
}
