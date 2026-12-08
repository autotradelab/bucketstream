import { AppShell } from "@astryxdesign/core/AppShell"
import { Button } from "@astryxdesign/core/Button"
import { EmptyState } from "@astryxdesign/core/EmptyState"
import { Heading } from "@astryxdesign/core/Heading"
import { Icon } from "@astryxdesign/core/Icon"
import { HStack, Layout, LayoutContent, VStack } from "@astryxdesign/core/Layout"
import { Link } from "@astryxdesign/core/Link"
import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl"
import { Selector } from "@astryxdesign/core/Selector"
import { StatusDot } from "@astryxdesign/core/StatusDot"
import { Text } from "@astryxdesign/core/Text"
import { Tooltip } from "@astryxdesign/core/Tooltip"
import { skipToken, useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import { LoaderCircle } from "lucide-react"
import { useQueryStates } from "nuqs"
import { useEffect, useMemo, useState } from "react"
import { Link as RouterLink, useLocation, useNavigate } from "react-router"
import { AddSite } from "./components/AddSite"
import { AnalyticsPanel } from "./components/AnalyticsPanel"
import { AppFooter } from "./components/AppFooter"
import { BrandAvatar } from "./components/BrandAvatar"
import { FunnelReport } from "./components/Funnels"
import { SiteOnboarding } from "./components/SiteOnboarding"
import { SiteOverview } from "./components/SiteOverview"
import { GoalCounts, SiteSettings } from "./components/SiteSettings"
import { WebsiteHeader } from "./components/WebsiteHeader"
import { WebsiteReport } from "./components/WebsiteReport"
import {
  canCreateSites,
  errorMessage,
  type Range,
  readBreakdowns,
  readRealtime,
  readSites,
  readStats,
  type Site,
  statsKey,
} from "./lib/api"
import { useBranding } from "./lib/branding"
import { type DashboardView, dashboardHref, dashboardSearch } from "./lib/dashboard-search"
import { formatRange, makeRange, number, type Preset, presets } from "./lib/range"
import {
  reportCacheOptions,
  scopeKey,
  statsQueryOptions,
  useScopedBreakdown,
} from "./lib/report-queries"
import type { Measure, ReportMetric } from "./lib/reporting"

const viewPreferenceKey = "bucketstream.dashboardView"
const initialPreset = presets[1]
const dateOptions = presets.map(({ label, description }) => ({ value: label, label: description }))
const ALL_SITES = "__all_sites__"
const sitesKey = ["bucketstream", "sites"] as const
const realtimeKey = (site: string | undefined, host?: string) =>
  ["bucketstream", "realtime", site, host] as const

export default function App() {
  const client = useQueryClient()

  const [
    { site: selectedSite, host: selectedHost, range: rangeLabel, view, settings },
    setFilters,
  ] = useQueryStates(dashboardSearch)
  const [preferredView, setPreferredView] = useState<DashboardView>(() => {
    try {
      return window.localStorage.getItem(viewPreferenceKey) === "compact" ? "compact" : "detailed"
    } catch {
      return "detailed"
    }
  })
  const activeView = view ?? preferredView
  const compact = activeView === "compact"

  function selectView(value: string) {
    if (value !== "detailed" && value !== "compact") return
    setPreferredView(value)
    void setFilters({ view: value, range: rangeLabel })
    try {
      window.localStorage.setItem(viewPreferenceKey, value)
    } catch {
      // The URL still stores the selected view.
    }
  }

  const { pathname, search, hash } = useLocation()
  const navigate = useNavigate()
  const [metric, setMetric] = useState<ReportMetric>("pageviews")
  const range = useMemo(
    () => makeRange(presets.find(({ label }) => label === rangeLabel) ?? initialPreset),
    [rangeLabel],
  )

  const discovery = useQuery({
    queryKey: sitesKey,
    queryFn: ({ signal }) => readSites(signal),
    staleTime: Infinity,
    retry: 1,
  })
  const siteAdmin = useQuery({
    queryKey: ["bucketstream", "site-admin"],
    queryFn: ({ signal }) => canCreateSites(signal),
    staleTime: Infinity,
  })
  const sites = discovery.data ?? []
  const selectedHostname = selectedHost ?? selectedSite
  const currentSite =
    sites.find(({ host }) => host === selectedHostname) ??
    sites.find(({ id }) => id === selectedSite)
  const site = currentSite?.id
  const host = currentSite?.host

  useEffect(() => {
    if (
      host &&
      (selectedSite !== host ||
        selectedHost ||
        (!settings && (!view || new URLSearchParams(search).get("range") !== rangeLabel)))
    ) {
      void setFilters({ site: host, host: null, view: activeView, range: rangeLabel })
    }
  }, [host, selectedSite, selectedHost, settings, view, activeView, search, rangeLabel, setFilters])

  const historical = useQuery({
    enabled: !settings,
    ...statsQueryOptions(site, range, host),
  })
  const [measure, setMeasure] = useState<Measure>("count")
  const scope = { site: currentSite, host, range }
  const pages = useScopedBreakdown(scope, "pages", measure, !settings)
  const visible = useScopedBreakdown(scope, "visible", measure, !settings)
  const breakdownKey = [
    "bucketstream",
    "breakdowns",
    site,
    range,
    settings ? undefined : host,
    currentSite?.goals,
    settings ? false : currentSite?.funnels,
  ]
  const breakdown = useQuery({
    enabled: !!settings && settings !== "installation",
    queryKey: breakdownKey,
    queryFn: site
      ? ({ signal }) => readBreakdowns(site, range, settings ? undefined : host, signal, !settings)
      : skipToken,
    ...reportCacheOptions,
    retry: 1,
  })
  const refresh = useMutation({
    gcTime: 0,
    mutationFn: async (input: { site: string; range: Range; host?: string }) => {
      const key = statsKey(input.site, input.range, input.host)
      await client.cancelQueries({ queryKey: key, exact: true })
      return readStats(input.site, input.range, input.host, true)
    },
    onSuccess: (report, input) => {
      const key = statsKey(input.site, input.range, input.host)
      if (client.getQueryState(key)) client.setQueryData(key, report)
    },
  })
  const resetRefresh = refresh.reset

  const refreshInput = refresh.variables
  const refreshIsCurrent =
    refreshInput?.site === site && refreshInput?.host === host && refreshInput?.range === range
  useEffect(() => {
    if (refreshInput && !refreshIsCurrent) resetRefresh()
  }, [refreshInput, refreshIsCurrent, resetRefresh])

  function selectSite(id: string) {
    const nextSite = id === ALL_SITES ? null : id
    if (selectedSite === nextSite && !selectedHost) return
    void navigate(
      dashboardHref(`${pathname}${search}${hash}`, { site: nextSite, host: null, settings: null }),
    )
  }

  async function siteCreated(created: Site) {
    await client.cancelQueries({ queryKey: sitesKey })
    client.setQueryData<Site[]>(sitesKey, (current = []) =>
      current.some(({ id }) => id === created.id) ? current : [...current, created],
    )
    void navigate(
      dashboardHref(`/${search}`, { site: created.host, host: null, settings: "installation" }),
    )
    void client.invalidateQueries({ queryKey: sitesKey })
  }

  function selectPreset(preset: Preset) {
    void setFilters({ range: preset.label })
  }

  function refreshReport() {
    if (!site) return
    refresh.mutate({ site, range, host })
    void client.refetchQueries({ queryKey: realtimeKey(site, host), exact: true })
    void client.invalidateQueries({ queryKey: scopeKey(scope), type: "active" })
  }

  const report = historical.data?.data
  const refreshing = refreshIsCurrent && refresh.isPending
  const backgroundRefresh = [historical, pages, visible].some(
    (query) => query.data?.stale && !query.isError,
  )
  const busy = discovery.isFetching || historical.isFetching || refreshing
  const chartError =
    discovery.error ?? (refreshIsCurrent ? refresh.error : null) ?? historical.error

  const websitePicker = sites.length ? (
    <Selector
      label={site ? "Switch website" : "Website"}
      isLabelHidden
      value={host ?? ALL_SITES}
      options={[
        { value: ALL_SITES, label: "All websites" },
        ...sites.map(({ host }) => ({
          value: host,
          label: host,
          icon: site ? <BrandAvatar label={host} kind="origin" /> : undefined,
        })),
      ]}
      onChange={selectSite}
      controlClassName={site ? "website-switcher" : undefined}
      size={site ? "md" : "sm"}
      variant="secondary"
    />
  ) : null
  const datePicker = (
    <Selector
      label="Date range"
      isLabelHidden
      value={rangeLabel}
      options={dateOptions}
      onChange={(value) => {
        const preset = presets.find(({ label }) => label === value)
        if (preset) selectPreset(preset)
      }}
      size="sm"
      variant="secondary"
    />
  )
  const brand = useBranding()
  const productHome = (
    <RouterLink
      className="product-home"
      aria-label={`${brand.name} · All websites`}
      to={dashboardHref(`/${search}`, { site: null, host: null, settings: null })}
    >
      <img src={brand.logo} alt="" width={24} height={24} />
      {brand.name}
    </RouterLink>
  )
  const siteActions = (
    <>
      {site && (
        <Link as={RouterLink} href={dashboardHref(`/${search}`, { settings: "installation" })}>
          Settings
        </Link>
      )}
      <AddSite
        tile={!site && sites.length > 0}
        onCreated={siteCreated}
        canCreate={siteAdmin.data === true}
        checking={siteAdmin.isPending}
        availabilityError={siteAdmin.error}
        onRetry={() => void siteAdmin.refetch()}
      />
    </>
  )

  const engagementReports =
    currentSite?.funnels?.length || currentSite?.goals?.length ? (
      <>
        {currentSite?.funnels?.length ? (
          <FunnelReport report={visible.data?.data} error={visible.error} />
        ) : null}
        {currentSite?.goals?.length ? (
          <GoalCounts
            goals={currentSite.goals}
            events={visible.data?.data.sections.events}
            loaded={visible.isSuccess}
            error={visible.error}
          />
        ) : null}
      </>
    ) : null

  return (
    <AppShell height="auto" variant="surface" contentPadding={0} className="dashboard-shell">
      <Layout
        height="auto"
        className="dashboard-frame container mx-auto max-w-6xl print:max-w-full"
        padding={6}
        content={
          <LayoutContent>
            <VStack
              gap={4}
              className={
                settings
                  ? undefined
                  : site
                    ? "dashboard-sections website-report"
                    : "dashboard-sections"
              }
            >
              {currentSite && settings ? (
                <SiteSettings
                  key={currentSite.id}
                  site={currentSite}
                  section={settings}
                  pages={breakdown.data?.data.sections.pages}
                  search={search}
                  admin={siteAdmin.data === true}
                  events={breakdown.data?.data.sections.events}
                  loaded={breakdown.isSuccess}
                  error={breakdown.error}
                  range={rangeLabel}
                  onSaved={() => client.invalidateQueries({ queryKey: sitesKey })}
                />
              ) : (
                <>
                  {site ? (
                    <WebsiteHeader
                      identity={
                        <>
                          <Heading level={1} id="overview" className="sr-only">
                            {host ?? site}
                          </Heading>
                          <HStack className="min-w-0" gap={3} vAlign="center" wrap="wrap">
                            {productHome}
                            {websitePicker ?? <Text>{host ?? site}</Text>}
                          </HStack>
                        </>
                      }
                      activity={<RecentActivity site={site} host={host} />}
                      date={
                        <HStack gap={2} vAlign="center" wrap="wrap">
                          <Text type="supporting">{formatRange(report ?? range)}</Text>
                          {datePicker}
                          <SegmentedControl
                            label="Dashboard view"
                            size="sm"
                            value={activeView}
                            onChange={selectView}
                          >
                            <SegmentedControlItem value="detailed" label="Detailed" />
                            <SegmentedControlItem value="compact" label="Compact" />
                          </SegmentedControl>
                        </HStack>
                      }
                      actions={
                        <HStack gap={2} wrap="wrap" vAlign="center">
                          <HStack gap={0} vAlign="center">
                            <span
                              role="status"
                              className="inline-flex size-4 items-center justify-center"
                            >
                              {(backgroundRefresh || refreshing) && (
                                <>
                                  <LoaderCircle
                                    aria-hidden
                                    size={14}
                                    className="motion-safe:animate-spin"
                                  />
                                  <span className="sr-only">Refreshing traffic data</span>
                                </>
                              )}
                            </span>
                            <Button
                              label="Refresh"
                              tooltip={
                                backgroundRefresh || refreshing
                                  ? "Refreshing traffic data"
                                  : "Refresh traffic reports"
                              }
                              variant="ghost"
                              size="sm"
                              isDisabled={busy}
                              onClick={refreshReport}
                            />
                          </HStack>
                          {siteActions}
                        </HStack>
                      }
                    />
                  ) : (
                    <HStack
                      hAlign="between"
                      vAlign="center"
                      gap={3}
                      wrap="wrap"
                      className="dashboard-header pb-2"
                    >
                      <HStack gap={3} vAlign="center" wrap="wrap">
                        {productHome}
                        <Heading level={1} className="text-xl">
                          Traffic overview
                        </Heading>
                      </HStack>
                      <HStack gap={2} vAlign="center" wrap="wrap">
                        {websitePicker}
                        {datePicker}
                        {sites.length === 0 && !discovery.isSuccess && siteActions}
                      </HStack>
                    </HStack>
                  )}

                  {site ? (
                    <WebsiteReport
                      compact={compact}
                      report={report}
                      breakdownPanels={{ scope, measure, onMeasure: setMeasure, pages, visible }}
                      loading={busy}
                      chartError={chartError}
                      metric={metric}
                      onMetric={setMetric}
                    />
                  ) : discovery.isPending ? (
                    <ReportEmpty title="Loading sites" />
                  ) : discovery.isError ? (
                    <AnalyticsPanel>
                      <VStack role="alert">
                        <ReportEmpty
                          title={errorMessage(discovery.error)}
                          action={
                            <Button label="Try again" onClick={() => void discovery.refetch()} />
                          }
                        />
                      </VStack>
                    </AnalyticsPanel>
                  ) : sites.length === 0 ? (
                    <SiteOnboarding canAdd={siteAdmin.data === true} onCreated={siteCreated} />
                  ) : (
                    <SiteOverview sites={sites} range={range} addWebsite={siteActions} />
                  )}

                  {compact && engagementReports ? (
                    <details className="rounded border border-border p-3">
                      <summary className="cursor-pointer">Funnels and event goals</summary>
                      <VStack gap={3} className="pt-3">
                        {engagementReports}
                      </VStack>
                    </details>
                  ) : (
                    engagementReports
                  )}
                </>
              )}

              <AppFooter>
                <Link as={RouterLink} href="/licenses.html" type="supporting" hasUnderline>
                  Licenses & acknowledgements
                </Link>
              </AppFooter>
            </VStack>
          </LayoutContent>
        }
      />
    </AppShell>
  )
}

function RecentActivity({ site, host }: { site: string; host?: string }) {
  const { data, dataUpdatedAt, isError } = useQuery({
    queryKey: realtimeKey(site, host),
    queryFn: ({ signal }) => readRealtime(site, host, signal),
    staleTime: 10_000,
    refetchInterval: 15_000,
  })
  const liveWindow = (data?.window_seconds ?? 300) / 60

  return (
    <Tooltip
      hasHoverIndication={false}
      content={
        isError
          ? "Recent activity could not be refreshed."
          : dataUpdatedAt
            ? `Updated at ${new Date(dataUpdatedAt).toLocaleTimeString()}. Refreshes every 15 seconds while this page is active.`
            : "Loading recent activity…"
      }
    >
      <HStack gap={2} vAlign="center" tabIndex={0}>
        <StatusDot variant={data && !isError ? "success" : "neutral"} label="Recent activity" />
        <Text type="supporting" color="secondary">
          {isError
            ? "Recent activity unavailable"
            : data
              ? `${number.format(data.pageviews)} ${data.pageviews === 1 ? "pageview" : "pageviews"} in the last ${liveWindow} min`
              : "Loading recent activity…"}
        </Text>
      </HStack>
    </Tooltip>
  )
}

function ReportEmpty({ title, action }: { title: string; action?: React.ReactNode }) {
  return (
    <EmptyState
      title={title}
      icon={<Icon icon="info" />}
      actions={action}
      headingLevel={3}
      isCompact
    />
  )
}
