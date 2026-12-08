import { Button } from "@astryxdesign/core/Button"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, Layout, LayoutContent, VStack } from "@astryxdesign/core/Layout"
import { Link } from "@astryxdesign/core/Link"
import { Text } from "@astryxdesign/core/Text"
import { Activity, Download, FileText, Globe, Plus } from "lucide-react"
import { type ReactNode, useState } from "react"
import { Link as RouterLink } from "react-router"
import {
  Bar,
  BarChart,
  CartesianGrid,
  Line,
  LineChart,
  ResponsiveContainer,
  Tooltip,
  XAxis,
} from "recharts"
import { AppFooter } from "./AppFooter"

import { BrandAvatar } from "./BrandAvatar"

const palette = {
  traffic: "var(--color-icon-blue)",
  visitors: "var(--color-icon-teal)",
  engagement: "var(--color-icon-orange)",
  sources: "var(--color-icon-purple)",
  countries: "var(--color-icon-teal)",
  devices: "var(--color-icon-blue)",
}
const muted = "var(--color-text-secondary)"
const line = "var(--color-border)"
const fmt = new Intl.NumberFormat("en-US")
const ranges = ["24h", "7d", "30d"] as const
const dimensions = {
  Sources: [
    ["Direct", 43],
    ["Google", 31],
    ["GitHub", 14],
    ["Hacker News", 8],
    ["Other", 4],
  ],
  Countries: [
    ["Germany", 34],
    ["United States", 29],
    ["United Kingdom", 18],
    ["Netherlands", 12],
    ["Other", 7],
  ],
  Browsers: [
    ["Chrome", 54],
    ["Safari", 28],
    ["Firefox", 12],
    ["Edge", 6],
  ],
  Systems: [
    ["macOS", 42],
    ["Windows", 31],
    ["iOS", 16],
    ["Android", 9],
    ["Linux", 2],
  ],
  Devices: [
    ["Desktop", 68],
    ["Mobile", 27],
    ["Tablet", 5],
  ],
} satisfies Record<string, [string, number][]>
const pages: [string, number][] = [
  ["/", 41],
  ["/docs", 26],
  ["/pricing", 17],
  ["/changelog", 10],
  ["/about", 6],
]

function Frame({ children, className = "" }: { children: ReactNode; className?: string }) {
  return (
    <VStack gap={0} className={`relative border border-border ${className}`}>
      {["-top-2 -left-2", "-top-2 -right-2", "-bottom-2 -left-2", "-bottom-2 -right-2"].map(
        (position) => (
          <Plus
            key={position}
            aria-hidden="true"
            strokeWidth={1}
            className={`absolute z-10 size-4 text-muted-foreground pointer-events-none ${position}`}
          />
        ),
      )}
      {children}
    </VStack>
  )
}

function Label({ children }: { children: ReactNode }) {
  return (
    <Text type="code" color="secondary" className="text-sm">
      {children}
    </Text>
  )
}

const countryFlags: Record<string, string> = {
  Germany: "🇩🇪",
  "United States": "🇺🇸",
  "United Kingdom": "🇬🇧",
  Netherlands: "🇳🇱",
}
const sourceHosts: Record<string, string> = {
  Google: "google.com",
  GitHub: "github.com",
  "Hacker News": "news.ycombinator.com",
}
const dimensionColors = {
  Sources: palette.sources,
  Countries: palette.countries,
  Devices: palette.devices,
  Browsers: palette.sources,
  Systems: palette.visitors,
}

function RowIcon({ name, dimension }: { name: string; dimension?: keyof typeof dimensions }) {
  if (dimension === "Countries") {
    return countryFlags[name] ? (
      <Text aria-hidden="true" size="lg">
        {countryFlags[name]}
      </Text>
    ) : (
      <Globe aria-hidden="true" className="size-5 text-muted-foreground" />
    )
  }
  if (!dimension) return <FileText aria-hidden="true" className="size-5 text-muted-foreground" />
  const kind =
    dimension === "Devices"
      ? "device"
      : dimension === "Browsers"
        ? "browser"
        : dimension === "Systems"
          ? "operating-system"
          : "origin"
  return <BrandAvatar label={name} kind={kind} iconHost={sourceHosts[name]} />
}

function Ranking({
  rows,
  total,
  dimension,
}: {
  rows: [string, number][]
  total: number
  dimension?: keyof typeof dimensions
}) {
  return (
    <VStack gap={0} role="list">
      {rows.map(([name, share]) => (
        <HStack
          role="listitem"
          key={name}
          hAlign="between"
          vAlign="center"
          gap={4}
          className="relative border-t border-border px-6 py-5"
        >
          <VStack gap={2} className="flex-1 min-w-0">
            <HStack gap={3} vAlign="center">
              <RowIcon name={name} dimension={dimension} />
              <Text type="code">{name}</Text>
            </HStack>
            <svg
              viewBox="0 0 100 2"
              preserveAspectRatio="none"
              className="w-full h-1"
              aria-hidden="true"
            >
              <rect width="100" height="2" fill="var(--color-background-muted)" />
              <rect
                width={share}
                height="2"
                fill={dimension ? dimensionColors[dimension] : palette.traffic}
                opacity={0.8}
              />
            </svg>
          </VStack>
          <VStack gap={1} className="text-right shrink-0">
            <Text hasTabularNumbers>{fmt.format(Math.round((total * share) / 100))}</Text>
            <Text type="supporting">{share}%</Text>
          </VStack>
        </HStack>
      ))}
    </VStack>
  )
}

export default function AnalyticsConcept() {
  const [range, setRange] = useState<(typeof ranges)[number]>("7d")
  const [metric, setMetric] = useState<"pageviews" | "visitors">("pageviews")
  const [dimension, setDimension] = useState<keyof typeof dimensions>("Sources")
  const count = range === "24h" ? 24 : range === "7d" ? 56 : 60
  const multiplier = range === "30d" ? 4.3 : range === "24h" ? 0.18 : 1
  const series = Array.from({ length: count }, (_, index) => {
    const wave = 0.45 + Math.abs(Math.sin(index * 0.28)) * 0.5 + Math.sin(index * 1.7) * 0.13
    const pageviews = Math.round((540 + index * 6) * wave * multiplier)
    const date = new Date(
      Date.UTC(2026, 11, 2) -
        (count - 1 - index) * (range === "24h" ? 3600000 : range === "7d" ? 10800000 : 43200000),
    )
    return {
      label: date.toLocaleString("en-GB", {
        month: "short",
        day: "numeric",
        hour: "2-digit",
        timeZone: "UTC",
      }),
      pageviews,
      visitors: Math.round(pageviews * 0.62),
      duration: Math.round(120 + wave * 65),
      custom: Math.round(pageviews * 0.12),
    }
  })
  const total = series.reduce((sum, point) => sum + point.pageviews, 0)
  const visitors = series.reduce((sum, point) => sum + point.visitors, 0)
  const custom = series.reduce((sum, point) => sum + point.custom, 0)
  const period =
    range === "24h"
      ? "01–02 Dec 2026"
      : range === "7d"
        ? "25 Nov–02 Dec 2026"
        : "02 Nov–02 Dec 2026"

  function exportReport() {
    const csv = [
      "Time (UTC),Pageviews,Visitors,Custom events",
      ...series.map(
        (point) => `"${point.label}",${point.pageviews},${point.visitors},${point.custom}`,
      ),
    ].join("\n")
    const url = URL.createObjectURL(new Blob([csv], { type: "text/csv;charset=utf-8" }))
    const anchor = document.createElement("a")
    anchor.href = url
    anchor.download = `bucketstream-concept-${range}.csv`
    anchor.click()
    setTimeout(() => URL.revokeObjectURL(url), 1000)
  }

  return (
    <Layout
      height="auto"
      contentWidth={1440}
      content={
        <LayoutContent padding={6}>
          <VStack gap={6} className="bg-background text-foreground pb-8">
            <HStack
              as="header"
              hAlign="between"
              vAlign="center"
              wrap="wrap"
              gap={4}
              className="border-b border-border pb-6"
            >
              <HStack gap={3} vAlign="center">
                <Activity aria-hidden="true" className="size-6" />
                <Text weight="semibold" size="lg">
                  bucketstream
                </Text>
                <Text color="secondary">/</Text>
                <Text color="secondary">Analytics</Text>
              </HStack>
              <HStack gap={4} vAlign="center">
                <Label>Design preview · Sample data</Label>
                <Link as={RouterLink} href="/" hasUnderline>
                  Original dashboard
                </Link>
              </HStack>
            </HStack>
            <HStack hAlign="between" vAlign="end" gap={6} wrap="wrap" className="py-6">
              <VStack gap={3}>
                <Label>example.com</Label>
                <Heading level={1} type="display-2">
                  Traffic, in focus.
                </Heading>
                <Text color="secondary">A little perspective on every visit.</Text>
              </VStack>
              <VStack gap={3}>
                <HStack gap={2} wrap="wrap">
                  <HStack gap={1} className="rounded-lg border border-border p-1">
                    {ranges.map((value) => (
                      <Button
                        key={value}
                        label={value}
                        variant={range === value ? "primary" : "ghost"}
                        aria-pressed={range === value}
                        onClick={() => setRange(value)}
                      />
                    ))}
                  </HStack>
                  <Button
                    label="Export"
                    icon={<Download className="size-4" />}
                    onClick={exportReport}
                  />
                </HStack>
                <Label>{period} · UTC</Label>
              </VStack>
            </HStack>
            <Frame>
              <HStack gap={0} wrap="wrap" className="border-b border-border">
                {[
                  ["Pageviews", fmt.format(total)],
                  ["Visitor observations", fmt.format(visitors)],
                  ["Views / visit", "2.41"],
                  ["Bounce rate", "32.8%"],
                ].map(([label, value]) => (
                  <VStack
                    key={label}
                    gap={3}
                    className="flex-1 min-w-40 px-6 py-6 border-r border-border last:border-r-0"
                  >
                    <Label>{label}</Label>
                    <Text type="display-3" hasTabularNumbers>
                      {value}
                    </Text>
                  </VStack>
                ))}
              </HStack>
              <VStack gap={6} className="p-6 sm:p-8">
                <HStack hAlign="between" vAlign="center" wrap="wrap" gap={3}>
                  <Heading level={2}>The shape of your traffic</Heading>
                  <HStack gap={1}>
                    <Button
                      label="Pageviews"
                      size="sm"
                      variant={metric === "pageviews" ? "primary" : "ghost"}
                      aria-pressed={metric === "pageviews"}
                      onClick={() => setMetric("pageviews")}
                    />
                    <Button
                      label="Visitors"
                      size="sm"
                      variant={metric === "visitors" ? "primary" : "ghost"}
                      aria-pressed={metric === "visitors"}
                      onClick={() => setMetric("visitors")}
                    />
                  </HStack>
                </HStack>
                <VStack className="h-64 sm:h-72 min-w-0" aria-label={`${metric} over ${range}`}>
                  <ResponsiveContainer width="100%" height="100%">
                    <BarChart data={series} barCategoryGap="25%" accessibilityLayer>
                      <CartesianGrid vertical={false} stroke={line} />
                      <XAxis
                        dataKey="label"
                        minTickGap={100}
                        axisLine={false}
                        tickLine={false}
                        tick={{ fill: muted, fontSize: 12 }}
                        tickMargin={16}
                        height={40}
                      />
                      <Tooltip cursor={{ fill: "var(--color-background-muted)" }} />
                      <Bar
                        dataKey={metric}
                        name={metric === "pageviews" ? "Pageviews" : "Visitor observations"}
                        fill={metric === "pageviews" ? palette.traffic : palette.visitors}
                        opacity={0.75}
                        isAnimationActive={false}
                      />
                    </BarChart>
                  </ResponsiveContainer>
                </VStack>
                <HStack hAlign="between" wrap="wrap" gap={3}>
                  <Label>
                    {range === "24h"
                      ? "Hourly"
                      : range === "7d"
                        ? "Every 3 hours"
                        : "Every 12 hours"}{" "}
                    observations
                  </Label>
                  <Label>Visitor counts are not deduplicated across buckets</Label>
                </HStack>
              </VStack>
            </Frame>
            <HStack gap={4} wrap="wrap" className="py-2 items-stretch">
              <Frame className="flex-1 min-w-64">
                <VStack gap={5} className="p-6 sm:p-8">
                  <Label>Engagement</Label>
                  <Heading level={2} type="display-3">
                    Time well spent.
                  </Heading>
                  <HStack gap={3} vAlign="end">
                    <Text type="display-2">2m 42s</Text>
                    <Text color="secondary">average visit</Text>
                  </HStack>
                  <VStack className="h-24">
                    <ResponsiveContainer width="100%" height="100%">
                      <LineChart data={series}>
                        <Tooltip />
                        <Line
                          dataKey="duration"
                          name="Duration (seconds)"
                          stroke={palette.engagement}
                          strokeWidth={2}
                          dot={false}
                          isAnimationActive={false}
                        />
                      </LineChart>
                    </ResponsiveContainer>
                  </VStack>
                  <Text type="supporting">Visit duration across the selected period.</Text>
                </VStack>
              </Frame>
              <Frame className="flex-1 min-w-64">
                <VStack gap={5} className="p-6 sm:p-8">
                  <Label>Beyond the pageview</Label>
                  <Heading level={2} type="display-3">
                    Small actions.
                    <br />A bigger picture.
                  </Heading>
                  <HStack gap={3} vAlign="end">
                    <Text type="display-2">{fmt.format(custom)}</Text>
                    <Text color="secondary">custom events</Text>
                  </HStack>
                  <Text color="secondary">
                    Downloads, sign-ups, and the moments
                    <br />
                    that make a visit count.
                  </Text>
                  <Label>
                    {((custom / (total + custom)) * 100).toFixed(1)}% of all recorded events
                  </Label>
                </VStack>
              </Frame>
            </HStack>
            <HStack hAlign="between" vAlign="end" gap={3} wrap="wrap" className="pt-6">
              <VStack gap={2}>
                <Heading level={2}>A closer look</Heading>
                <Text color="secondary">Where people come from. What they come for.</Text>
              </VStack>
              <Label>{period}</Label>
            </HStack>
            <HStack gap={4} wrap="wrap" className="items-stretch">
              <Frame className="flex-1 min-w-64">
                <HStack hAlign="between" vAlign="center" wrap="wrap" gap={3} className="p-6">
                  <Heading level={3}>Audience</Heading>
                  <HStack gap={1} wrap="wrap">
                    {(Object.keys(dimensions) as (keyof typeof dimensions)[]).map((value) => (
                      <Button
                        key={value}
                        size="sm"
                        label={value}
                        variant={dimension === value ? "primary" : "ghost"}
                        aria-pressed={dimension === value}
                        onClick={() => setDimension(value)}
                      />
                    ))}
                  </HStack>
                </HStack>
                <Ranking rows={dimensions[dimension]} total={total} dimension={dimension} />
                <Text type="supporting" className="p-6">
                  Share of pageviews by {dimension.toLowerCase()}
                </Text>
              </Frame>
              <Frame className="flex-1 min-w-64">
                <HStack hAlign="between" vAlign="center" gap={3} className="p-6">
                  <Heading level={3}>Top pages</Heading>
                  <Label>Pageviews / share</Label>
                </HStack>
                <Ranking rows={pages} total={total} />
                <Text type="supporting" className="p-6">
                  Paths across example.com
                </Text>
              </Frame>
            </HStack>
            <AppFooter>
              <Text type="supporting" color="secondary">
                An independent design study. All figures are illustrative.
              </Text>
            </AppFooter>
          </VStack>
        </LayoutContent>
      }
    />
  )
}
