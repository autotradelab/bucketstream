import { EmptyState } from "@astryxdesign/core/EmptyState"
import { Heading } from "@astryxdesign/core/Heading"
import { VStack } from "@astryxdesign/core/Layout"
import { Tab, TabList } from "@astryxdesign/core/TabList"
import { Text } from "@astryxdesign/core/Text"
import { memo, useId, useMemo } from "react"
import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  CartesianGrid,
  Line,
  LineChart,
  Pie,
  PieChart,
  XAxis,
  YAxis,
} from "recharts"
import type { Stats } from "../lib/api"
import { chartColors } from "../lib/chart-colors"
import { formatAxisNumber, formatBucket, number } from "../lib/range"
import {
  type ChartMetric,
  isChartMetric,
  mainMetrics,
  metricDefinitions,
  type ReportMetric,
  reportMetrics,
  reportMetricTitle,
  type TrafficChartVariant,
} from "../lib/reporting"
import {
  type ChartConfig,
  ChartContainer,
  ChartLegend,
  ChartLegendContent,
  ChartTooltip,
  ChartTooltipContent,
} from "./ui/chart"

const chartConfig: ChartConfig = Object.fromEntries(
  reportMetrics.flatMap((key) => {
    const definition = metricDefinitions[key]
    return "series" in definition
      ? [[key, { label: definition.series, color: chartColors[definition.color] }]]
      : []
  }),
)

const TrafficChart = memo(function TrafficChart({
  stats,
  metric,
  compact = false,
  short = false,
  revealAxes = false,
  variant = "area",
}: {
  stats: Stats
  metric: ChartMetric
  compact?: boolean
  short?: boolean
  revealAxes?: boolean
  variant?: TrafficChartVariant
}) {
  const fillId = useId()
  const seriesColor = `var(--color-${metric})`
  const duration = metric === "visit_duration_seconds"
  const Plot = variant === "bar" ? BarChart : duration ? LineChart : AreaChart
  const data = useMemo(
    () => stats.series.map((point) => ({ ...point, custom: point.events - point.pageviews })),
    [stats.series],
  )
  const hasTraffic = data.some((point) => (point[metric] ?? 0) > 0)

  return (
    <ChartContainer
      config={chartConfig}
      className={
        revealAxes
          ? "aspect-auto h-40 w-full [&_.recharts-cartesian-axis-tick-value]:opacity-0 group-hover/traffic-card:[&_.recharts-cartesian-axis-tick-value]:opacity-100"
          : compact
            ? "aspect-auto h-40 w-full"
            : short
              ? "aspect-auto h-48 w-full"
              : "aspect-auto h-64 sm:h-72 w-full"
      }
    >
      <Plot
        data={data}
        accessibilityLayer={!compact}
        margin={{ top: 8, right: 8, bottom: 8, left: 0 }}
      >
        {variant === "area" ? (
          <defs>
            <linearGradient id={fillId} x1="0" x2="0" y1="0" y2="1">
              <stop offset="0%" stopColor={seriesColor} stopOpacity={0.28} />
              <stop offset="100%" stopColor={seriesColor} stopOpacity={0.03} />
            </linearGradient>
          </defs>
        ) : null}
        <CartesianGrid vertical={false} stroke="var(--color-border)" />
        <XAxis
          dataKey="start"
          hide={compact && !revealAxes}
          tickLine={false}
          axisLine={false}
          mirror={revealAxes}
          height={revealAxes ? 16 : undefined}
          minTickGap={revealAxes ? 10 : 28}
          tickMargin={revealAxes ? 3 : 10}
          tickFormatter={(start: string) => formatBucket(start, stats.interval)}
          tick={{ fill: "var(--color-text-secondary)", fontSize: revealAxes ? 10 : 12 }}
        />
        <YAxis
          hide={compact && !revealAxes}
          mirror={revealAxes}
          width={revealAxes ? 26 : 40}
          tickCount={revealAxes ? 3 : undefined}
          tickLine={false}
          axisLine={false}
          allowDecimals={false}
          domain={[0, hasTraffic ? "auto" : 1]}
          tickFormatter={(value: number) =>
            revealAxes && value === 0
              ? ""
              : duration
                ? formatDuration(value)
                : formatAxisNumber(value)
          }
          tick={{ fill: "var(--color-text-secondary)", fontSize: revealAxes ? 10 : 12 }}
        />
        <ChartTooltip
          isAnimationActive={false}
          content={
            <ChartTooltipContent
              color={seriesColor}
              formatter={
                duration
                  ? (value) =>
                      `${metricDefinitions.visit_duration_seconds.series} · ${formatDuration(Number(value))}`
                  : undefined
              }
              labelFormatter={(start) =>
                typeof start === "string" ? formatBucket(start, stats.interval) : start
              }
            />
          }
        />
        {variant === "bar" ? (
          <Bar
            dataKey={metric}
            fill={seriesColor}
            fillOpacity={0.8}
            maxBarSize={32}
            isAnimationActive={false}
          />
        ) : duration ? (
          <Line
            dataKey={metric}
            type="linear"
            stroke={seriesColor}
            dot={{ r: compact ? 2 : 3 }}
            strokeWidth={compact ? 1.5 : 2}
            isAnimationActive={false}
          />
        ) : (
          <Area
            type="monotone"
            dataKey={metric}
            stroke={seriesColor}
            fill={`url(#${fillId})`}
            fillOpacity={1}
            strokeWidth={compact ? 1.5 : 2}
            baseValue={0}
            activeDot={{ r: 4 }}
            isAnimationActive={false}
          />
        )}
      </Plot>
    </ChartContainer>
  )
})

export default TrafficChart

function formatDuration(value: number) {
  const seconds = Math.round(value)
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`
}

export function metricValue(stats: Stats | undefined, metric: ReportMetric): string {
  if (!stats) return "—"
  const value = metric === "custom" ? stats.events - stats.pageviews : stats[metric]
  if (value == null) return "—"
  if (metric === "views_per_visit") return value.toFixed(2)
  if (metric === "bounce_rate") return `${value.toFixed(1)}%`
  if (metric === "visit_duration_seconds") return formatDuration(value)
  return number.format(value)
}

export function ChartMetricTabs({
  metric,
  stats,
  id,
  onChange,
  presentation = "strip",
}: {
  presentation?: "strip" | "split" | "compact"
  metric: ReportMetric
  stats?: Stats
  id: string
  onChange: (metric: ReportMetric) => void
}) {
  if (presentation !== "strip")
    return (
      <fieldset
        aria-label="Chart metric"
        className={
          presentation === "compact"
            ? "grid grid-cols-2 sm:grid-cols-4 xl:grid-cols-8 border-b border-border"
            : "grid grid-cols-4 border-b border-border"
        }
      >
        {(presentation === "compact" ? reportMetrics : mainMetrics).map((option) => (
          <button
            key={option}
            type="button"
            aria-controls={id}
            aria-pressed={metric === option}
            onClick={() => onChange(option)}
            className="cursor-pointer border-b-2 border-transparent p-2 text-left hover:bg-muted/50 aria-pressed:border-foreground focus-visible:outline-2"
          >
            <Text as="span" type="supporting" color="secondary">
              {reportMetricTitle(option)}
            </Text>
            <Text
              as="span"
              className="block"
              hasTabularNumbers
              size={presentation === "compact" ? "lg" : "xl"}
              weight="semibold"
            >
              {metricValue(stats, option)}
            </Text>
          </button>
        ))}
      </fieldset>
    )
  return (
    <TabList
      role="tablist"
      aria-label="Chart metric"
      layout="fill"
      hasDivider
      size="md"
      value={metric}
      onChange={(value) => {
        const option = reportMetrics.find((key) => key === value)
        if (option) onChange(option)
      }}
    >
      {reportMetrics.map((option) => (
        <Tab
          key={option}
          id={`${id}-${option}`}
          value={option}
          panelId={id}
          isLabelHidden
          label={`${reportMetricTitle(option)}, ${metricValue(stats, option)}`}
          endContent={
            <VStack hAlign="start" gap={1} paddingBlock={1}>
              <Text type="supporting" color="secondary">
                {reportMetricTitle(option)}
              </Text>
              <Text hasTabularNumbers size="xl" weight="semibold">
                {metricValue(stats, option)}
              </Text>
            </VStack>
          }
        />
      ))}
    </TabList>
  )
}

export function ReportMetricChart({
  stats,
  metric,
  variant,
  short = false,
}: {
  stats: Stats
  metric: ReportMetric
  variant?: TrafficChartVariant
  short?: boolean
}) {
  if (variant && isChartMetric(metric)) {
    return <TrafficChart stats={stats} metric={metric} variant={variant} short={short} />
  }
  if (metric === "bounce_rate" && stats.bounce_rate != null) {
    return <BounceRateChart rate={stats.bounce_rate} />
  }

  const value = metricValue(stats, metric)
  if (value === "—")
    return (
      <EmptyState title={`${reportMetricTitle(metric)} is unavailable for this range`} isCompact />
    )

  return (
    <VStack hAlign="center" gap={2} padding={6}>
      <Heading level={3} type="display-2">
        {value}
      </Heading>
      <Text type="supporting" color="secondary">
        Summary for the selected range
      </Text>
    </VStack>
  )
}

const bounceConfig = {
  bounced: { label: "Bounced", color: chartColors.engagement },
  continued: { label: "Did not bounce", color: chartColors.unique_visitors },
} satisfies ChartConfig

export function BounceRateChart({ rate, compact = false }: { rate: number; compact?: boolean }) {
  const data = [
    { kind: "bounced", value: rate, fill: "var(--color-bounced)" },
    { kind: "continued", value: 100 - rate, fill: "var(--color-continued)" },
  ]
  const config = {
    bounced: { ...bounceConfig.bounced, label: `Bounced · ${rate.toFixed(1)}%` },
    continued: { ...bounceConfig.continued, label: `Did not bounce · ${(100 - rate).toFixed(1)}%` },
  }
  return (
    <ChartContainer
      config={config}
      className={compact ? "aspect-auto w-full" : "aspect-auto h-56 w-full"}
      aria-label={`Bounce rate: ${rate.toFixed(1)}%`}
    >
      <PieChart accessibilityLayer={!compact}>
        {!compact && <ChartLegend content={<ChartLegendContent nameKey="value" />} />}
        <ChartTooltip
          content={
            <ChartTooltipContent
              hideLabel
              nameKey="kind"
              formatter={(value, name) =>
                `${name === "bounced" ? bounceConfig.bounced.label : bounceConfig.continued.label}: ${Number(value).toFixed(1)}%`
              }
            />
          }
        />
        <Pie
          data={data}
          dataKey="value"
          nameKey="kind"
          innerRadius="55%"
          outerRadius="82%"
          isAnimationActive={false}
        />
      </PieChart>
    </ChartContainer>
  )
}
