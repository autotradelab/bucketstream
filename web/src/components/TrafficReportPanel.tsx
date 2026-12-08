import { Button } from "@astryxdesign/core/Button"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { Spinner } from "@astryxdesign/core/Spinner"
import { Text } from "@astryxdesign/core/Text"
import { PanelsTopLeft, RectangleHorizontal } from "lucide-react"
import { useId, useState } from "react"
import type { Stats } from "../lib/api"
import { formatRange } from "../lib/range"
import {
  hasChartSeries,
  type ReportMetric,
  reportMetricTitle,
  type TrafficChartVariant,
} from "../lib/reporting"
import { AnalyticsPanel } from "./AnalyticsPanel"
import { ChartTypeToggle } from "./ChartTypeToggle"
import { ChartMetricTabs, ReportMetricChart } from "./TrafficChart"

export function TrafficReportPanel({
  report,
  metric,
  onMetric,
  rangeLabel = "Loading report…",
  hideRange = false,
  compact = false,
  split = false,
  onToggleLayout,
  chartId: suppliedId,
  loading = false,
  emptyMessage,
  error,
}: {
  report?: Stats
  metric: ReportMetric
  onMetric: (metric: ReportMetric) => void
  rangeLabel?: string
  compact?: boolean
  split?: boolean
  onToggleLayout?: () => void
  chartId?: string
  loading?: boolean
  hideRange?: boolean
  emptyMessage: string
  error?: string
}) {
  const [chartPreference, setChartPreference] = useState<TrafficChartVariant>()
  const variant = report && hasChartSeries(report, metric) ? (chartPreference ?? "area") : undefined
  const fallbackId = useId()
  const chartId = suppliedId ?? fallbackId
  const layoutAction = split ? "Show full-width chart" : "Show metric cards"
  const metricButtons = compact || split
  return (
    <AnalyticsPanel>
      <VStack gap={compact ? 2 : 4}>
        <ChartMetricTabs
          presentation={compact ? "compact" : split ? "split" : "strip"}
          metric={metric}
          stats={report}
          id={chartId}
          onChange={onMetric}
        />
        <VStack
          gap={compact ? 2 : 4}
          id={chartId}
          role={metricButtons ? "region" : "tabpanel"}
          aria-label={metricButtons ? reportMetricTitle(metric) : undefined}
          aria-labelledby={metricButtons ? undefined : `${chartId}-${metric}`}
        >
          <HStack hAlign="end" vAlign="center" gap={2} wrap="wrap">
            {!hideRange && (
              <Text type="supporting">{report ? formatRange(report) : rangeLabel}</Text>
            )}
            {loading && report && <Spinner size="sm" aria-label="Updating traffic" />}
            {(variant || onToggleLayout) && (
              <div
                className="inline-flex items-center"
                style={{
                  backgroundColor: "var(--color-neutral)",
                  borderRadius: "var(--radius-element)",
                  columnGap: "var(--spacing-0-5)",
                  paddingInlineEnd: onToggleLayout ? "var(--spacing-1)" : undefined,
                  paddingInlineStart: variant ? undefined : "var(--spacing-1)",
                  minHeight: "var(--size-element-sm)",
                }}
              >
                {variant && <ChartTypeToggle variant={variant} onChange={setChartPreference} />}
                {onToggleLayout && (
                  <>
                    {variant && <span aria-hidden="true" className="h-4 w-px bg-border" />}
                    <Button
                      size="sm"
                      variant="ghost"
                      style={{
                        height: "calc(var(--size-element-sm) - 2 * var(--spacing-1))",
                        width: "calc(14px + 2 * var(--spacing-2))",
                        borderRadius: "calc(var(--radius-element) - var(--spacing-1))",
                      }}
                      isIconOnly
                      label={layoutAction}
                      tooltip={layoutAction}
                      icon={
                        split ? (
                          <RectangleHorizontal size={14} aria-hidden="true" />
                        ) : (
                          <PanelsTopLeft size={14} aria-hidden="true" />
                        )
                      }
                      onClick={onToggleLayout}
                    />
                  </>
                )}
              </div>
            )}
          </HStack>
          {error ? <Text role="alert">{error}</Text> : null}
          {report ? (
            <ReportMetricChart stats={report} metric={metric} variant={variant} short={compact} />
          ) : loading && !error ? (
            <VStack
              className={
                compact ? "grid h-48 place-items-center" : "grid h-64 sm:h-72 place-items-center"
              }
            >
              <Spinner label="Loading traffic" />
            </VStack>
          ) : (
            <Text>{emptyMessage}</Text>
          )}
          {report?.rolled_up ? (
            <Text type="supporting" color="secondary">
              Rolled-up days show daily visitor and visit counts where available. Deduplication
              across days and session details require raw events.
            </Text>
          ) : null}
        </VStack>
      </VStack>
    </AnalyticsPanel>
  )
}
