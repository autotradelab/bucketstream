import { Button } from "@astryxdesign/core/Button"
import { EmptyState } from "@astryxdesign/core/EmptyState"
import { Grid } from "@astryxdesign/core/Grid"
import { Heading } from "@astryxdesign/core/Heading"
import { HStack, VStack } from "@astryxdesign/core/Layout"
import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl"
import { Selector } from "@astryxdesign/core/Selector"
import { Spinner } from "@astryxdesign/core/Spinner"
import { Tab, TabList } from "@astryxdesign/core/TabList"
import { Text } from "@astryxdesign/core/Text"
import { lazy, Suspense, useState } from "react"
import type { BreakdownRow } from "../lib/api"
import { errorMessage } from "../lib/api"
import { chartColors } from "../lib/chart-colors"
import { type BreakdownScope, useScopedBreakdown } from "../lib/report-queries"
import { type BreakdownDimension, dimensions, type Measure } from "../lib/reporting"
import { AnalyticsPanel } from "./AnalyticsPanel"
import { BrandAvatar } from "./BrandAvatar"
import { RankedBarChart } from "./RankedBarChart"

const WorldMap = lazy(() => import("./WorldMap"))
const countryNames = new Intl.DisplayNames(["en"], { type: "region" })
const PREVIEW_ROWS = 7
const campaignFields = [
  "campaigns",
  "campaign_sources",
  "campaign_media",
  "campaign_content",
  "campaign_terms",
] as const satisfies readonly BreakdownDimension[]

type View = BreakdownDimension | "map"
type PanelSpec = { title: string; tabs: readonly View[] }
const panels: readonly PanelSpec[] = [
  { title: "Acquisition", tabs: ["channels", "sources", "referrers"] },
  { title: "Pages", tabs: ["pages", "entry_pages", "exit_pages"] },
  { title: "Geography", tabs: ["map", "countries", "regions", "cities"] },
  { title: "Technology", tabs: ["browsers", "operating_systems", "devices"] },
  { title: "Campaigns", tabs: ["campaigns"] },
  { title: "Custom events", tabs: ["events"] },
]

const compactPanels: readonly PanelSpec[] = [
  { title: "Acquisition", tabs: ["sources", "channels", "referrers"] },
  panels[1],
  { title: "Technology", tabs: ["browsers", "devices", "operating_systems"] },
  { title: "Geography", tabs: ["countries", "regions", "cities", "map"] },
]
const visibleDimensions: readonly BreakdownDimension[] = [
  "channels",
  "countries",
  "browsers",
  "campaigns",
  "events",
]

function tabLabel(view: View) {
  if (view === "map") return "Map"
  if (view === "pages") return "Top pages"
  const label = dimensions[view].plural
  return label[0].toUpperCase() + label.slice(1)
}

export type BreakdownPanelsProps = {
  scope: BreakdownScope
  measure: Measure
  onMeasure: (measure: Measure) => void
  pages: ReturnType<typeof useScopedBreakdown>
  visible: ReturnType<typeof useScopedBreakdown>
}

export function BreakdownPanels({
  scope,
  measure,
  onMeasure,
  pages,
  visible,
  compact = false,
}: BreakdownPanelsProps & { compact?: boolean }) {
  const accuracy = (pages.data ?? visible.data)?.data.visitor_count_accuracy
  const hasVisitors = accuracy !== "unavailable"
  const error = pages.error ?? visible.error
  return (
    <VStack as="section" gap={compact ? 2 : 4} id="breakdowns" aria-labelledby="breakdowns-title">
      <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap">
        <Heading level={2} id="breakdowns-title">
          Traffic breakdowns
        </Heading>
        {hasVisitors ? (
          <SegmentedControl
            label="Breakdown measure"
            value={measure}
            onChange={(value) => onMeasure(value as Measure)}
            size="sm"
          >
            <SegmentedControlItem value="count" label="Pageviews" />
            <SegmentedControlItem
              value="visitors"
              label={
                accuracy === "estimated"
                  ? "Tracked visitors · Estimated"
                  : accuracy === "exact"
                    ? "Tracked visitors · Exact"
                    : "Tracked visitors"
              }
            />
          </SegmentedControl>
        ) : null}
      </HStack>
      {measure === "visitors" && accuracy === "estimated" ? (
        <Text type="supporting" color="secondary">
          Visitor counts are estimated for this date range. Pageviews are counted exactly.
        </Text>
      ) : null}
      {error ? (
        <AnalyticsPanel variant="red" padding={3}>
          <Text color="inherit" role="alert">
            {errorMessage(error)}
          </Text>
        </AnalyticsPanel>
      ) : null}
      <Grid
        columns={{ minWidth: compact ? 225 : 260, max: compact ? 4 : 3, repeat: "fit" }}
        gap={compact ? 2 : 4}
      >
        {(compact ? compactPanels : panels).map((panel) => (
          <BreakdownPanel
            key={panel.title}
            panel={panel}
            scope={scope}
            pages={pages}
            visible={visible}
            measure={hasVisitors ? measure : "count"}
            compact={compact}
          />
        ))}
      </Grid>
      {compact && (
        <details className="rounded border border-border p-3">
          <summary className="cursor-pointer">Campaigns and custom events</summary>
          <Grid columns={{ minWidth: 225, max: 2, repeat: "fit" }} gap={2} className="pt-3">
            {panels.slice(4).map((panel) => (
              <BreakdownPanel
                key={panel.title}
                panel={panel}
                scope={scope}
                pages={pages}
                visible={visible}
                measure={hasVisitors ? measure : "count"}
                compact
              />
            ))}
          </Grid>
        </details>
      )}
    </VStack>
  )
}

function BreakdownPanel({
  panel,
  scope,
  pages,
  visible,
  measure,
  compact,
}: {
  scope: BreakdownScope
  pages: BreakdownPanelsProps["pages"]
  visible: BreakdownPanelsProps["visible"]
  compact: boolean
  panel: PanelSpec
  measure: Measure
}) {
  const [selectedTab, setView] = useState<View>()
  const view = selectedTab ?? panel.tabs[0]
  const [expanded, setExpanded] = useState(false)
  const [campaignField, setCampaignField] = useState<(typeof campaignFields)[number]>(
    campaignFields[0],
  )
  const dimension = view === "map" ? "countries" : view === "campaigns" ? campaignField : view
  const base =
    dimension === "pages" ? pages : visibleDimensions.includes(dimension) ? visible : undefined
  const detail = useScopedBreakdown(
    scope,
    dimension,
    view === "entry_pages" || view === "exit_pages" ? "count" : measure,
    !base,
  )
  const active = base ?? detail
  const report = active.data?.data
  const loading = active.isPending
  const rows = report?.sections[dimension] ?? []
  const sessions = view === "entry_pages" || view === "exit_pages"
  const volume = sessions || view === "events" ? "count" : measure
  const label = sessions
    ? "Sessions"
    : view === "events"
      ? "Events"
      : volume === "visitors"
        ? "Tracked visitors"
        : "Pageviews"
  const ranked = rows
    .filter((row) => (row[volume] ?? 0) > 0)
    .sort((a, b) => (b[volume] ?? 0) - (a[volume] ?? 0) || a.label.localeCompare(b.label))
  const previewRows = compact ? 5 : PREVIEW_ROWS
  const shown = expanded ? ranked : ranked.slice(0, previewRows)

  return (
    <AnalyticsPanel padding={compact ? 2 : undefined}>
      <VStack gap={compact ? 2 : 4}>
        <TabList
          value={view}
          onChange={(value) => {
            setView(value as View)
            setExpanded(false)
          }}
          size="sm"
          hasDivider
          aria-label={`${panel.title} breakdown`}
        >
          {panel.tabs.map((tab) => (
            <Tab key={tab} value={tab} label={tabLabel(tab)} />
          ))}
        </TabList>
        {view === "campaigns" ? (
          <Selector
            label="Group by"
            value={campaignField}
            options={campaignFields.map((value) => ({
              value,
              label: dimensions[value].singular,
            }))}
            onChange={(value) => {
              const field = campaignFields.find((field) => field === value)
              if (field) {
                setCampaignField(field)
                setExpanded(false)
              }
            }}
            size="sm"
          />
        ) : null}
        {!base && detail.data?.stale ? (
          <Text role="status">Showing the last report while this tab refreshes.</Text>
        ) : null}
        {!base && detail.error ? <Text role="alert">{errorMessage(detail.error)}</Text> : null}
        {view === "map" && ranked.length ? (
          <Suspense fallback={<Spinner label="Loading map" />}>
            <WorldMap rows={ranked} measure={volume} label={label} />
          </Suspense>
        ) : ranked.length ? (
          <BreakdownChart
            view={dimension}
            rows={shown}
            measure={volume}
            label={label}
            compact={compact}
          />
        ) : loading ? (
          <div className="grid min-h-32 place-items-center">
            <Spinner label={`Loading ${panel.title.toLowerCase()}`} />
          </div>
        ) : (
          <EmptyState
            title={
              sessions
                ? report?.rolled_up
                  ? "Session breakdowns are unavailable for rolled-up ranges"
                  : "No session IDs recorded in this range"
                : ["map", "countries", "regions", "cities"].includes(view)
                  ? "No location data recorded in this range"
                  : view === "referrers"
                    ? "No external referrer hosts recorded in this range"
                    : "No matching data in this range"
            }
            headingLevel={4}
            isCompact
          />
        )}
        {view !== "map" && ranked.length > previewRows ? (
          <Button
            label={
              expanded
                ? `Show fewer ${dimensions[dimension].plural}`
                : `Show all ${ranked.length} ${dimensions[dimension].plural}`
            }
            aria-expanded={expanded}
            variant="ghost"
            size="sm"
            onClick={() => setExpanded(!expanded)}
          />
        ) : null}
        {view === "referrers" &&
        report?.referrer_coverage &&
        report.referrer_coverage.recorded_pageviews < report.referrer_coverage.total_pageviews ? (
          <Text type="supporting">
            Referrer capture is available for{" "}
            {report.referrer_coverage.recorded_pageviews.toLocaleString()} of{" "}
            {report.referrer_coverage.total_pageviews.toLocaleString()} pageviews in this range.
            Earlier events did not retain referrer hosts.
          </Text>
        ) : null}
      </VStack>
    </AnalyticsPanel>
  )
}

function BreakdownChart({
  rows,
  view,
  measure,
  label,
  compact,
}: {
  rows: BreakdownRow[]
  view: BreakdownDimension
  measure: Measure
  label: string
  compact: boolean
}) {
  const definition = dimensions[view]
  const iconKind = "icon" in definition ? definition.icon : undefined
  const data = rows.map((row) => {
    const name = view === "countries" ? (countryNames.of(row.label) ?? row.label) : row.label
    const suffix =
      row.country && (view === "regions" || view === "cities") ? ` · ${row.country}` : ""
    return {
      name: `${name}${suffix}`,
      value: row[measure] ?? 0,
      iconHost: row.icon_host,
      country: view === "countries" ? row.label : row.country,
    }
  })
  const countryCodes = new Map(data.map((row) => [row.name, row.country]))
  const color = chartColors["color" in definition ? definition.color : "pageviews"]
  const iconHosts = new Map(data.map((row) => [row.name, row.iconHost]))

  return (
    <RankedBarChart
      rows={data}
      compact={compact}
      color={color}
      label={label}
      nameLabel={definition.singular}
      renderLabel={
        iconKind
          ? (name) => (
              <HStack gap={2} vAlign="center" minHeight={compact ? 24 : 36}>
                <BrandAvatar
                  label={iconKind === "country" ? (countryCodes.get(name) ?? "") : name}
                  kind={iconKind}
                  iconHost={iconHosts.get(name)}
                />
                <Text maxLines={1}>{name}</Text>
              </HStack>
            )
          : undefined
      }
    />
  )
}
