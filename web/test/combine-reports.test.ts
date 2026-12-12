import assert from "node:assert/strict"
import { test } from "node:test"
import type { Stats } from "../src/lib/api.ts"
import { combineReports } from "../src/lib/combine-reports.ts"

const site: Stats = {
  site: "one",
  from: "2026-01-01",
  to: "2026-01-02",
  interval: "day",
  events: 10,
  pageviews: 10,
  unique_visitors: 1,
  total_visits: 1,
  session_pageviews: 2,
  views_per_visit: 2,
  bounce_rate: 0,
  visit_duration_seconds: 10,
  hosts: [],
  series: [{ start: "2026-01-01", events: 10, pageviews: 10, total_visits: 1, unique_visitors: 1 }],
}

test("overview weights session-linked pageviews and excludes known empty sites from ratios", () => {
  const empty = { ...site, total_visits: 0, session_pageviews: 0, bounce_rate: null }
  const combined = combineReports([site, empty])
  assert.equal(combined?.views_per_visit, 2)
  assert.equal(combined?.bounce_rate, 0)
})

test("unknown coverage propagates in either site order", () => {
  const unknown = {
    ...site,
    views_per_visit: null,
    session_pageviews: null,
    bounce_rate: null,
    visit_duration_seconds: null,
    series: [{ ...site.series[0], total_visits: undefined, unique_visitors: undefined }],
  }
  for (const reports of [
    [site, unknown],
    [unknown, site],
  ]) {
    const combined = combineReports(reports)
    assert.ok(combined)
    assert.equal(combined.views_per_visit, null)
    assert.equal(combined.bounce_rate, null)
    assert.equal(combined.visit_duration_seconds, null)
    assert.equal(combined.series[0].unique_visitors, undefined)
    assert.equal(combined.series[0].total_visits, undefined)
  }
})

test("overview pageviews reconcile with every site's totals and chart buckets", () => {
  const firstSite = {
    ...site,
    pageviews: 5,
    series: [{ ...site.series[0], pageviews: 5 }],
  }
  const lastSite = {
    ...site,
    site: "last",
    pageviews: 2,
    series: [{ ...site.series[0], start: "2026-01-02", pageviews: 2 }],
  }
  const reports = [
    firstSite,
    ...Array.from({ length: 14 }, (_, i) => ({
      ...site,
      site: `empty-${i}`,
      events: 0,
      pageviews: 0,
      unique_visitors: 0,
      total_visits: 0,
      session_pageviews: 0,
      views_per_visit: null,
      bounce_rate: null,
      visit_duration_seconds: null,
      series: [],
    })),
    lastSite,
  ]

  const combined = combineReports(reports)
  assert.ok(combined)
  assert.equal(combined.pageviews, 7)
  assert.deepEqual(combined.series.map((point) => point.pageviews), [5, 2])
})

test("visitor estimates survive validation and aggregation", async () => {
  const { statsSchema } = await import("../src/lib/reporting.ts")
  const report = statsSchema.parse({
    ...site, from: "2026-01-01T00:00:00Z", to: "2026-01-02T00:00:00Z",
    series: [], approximate_visitors: true,
  })
  assert.equal(combineReports([site, report])?.approximate_visitors, true)
})
