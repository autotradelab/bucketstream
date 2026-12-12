import assert from "node:assert/strict"
import { test } from "node:test"
import { focusManager, QueryClient, QueryObserver } from "@tanstack/react-query"
import {
  canCreateSites,
  DashboardAccessDenied,
  InvalidReportRange,
  readOverview,
  staleReportInterval,
} from "../src/lib/api.ts"
import { dashboardClient } from "../src/lib/dashboard-client.ts"
import { dashboardQueryOptions, overviewQueryOptions, settingsQueryOptions, sitesKey } from "../src/lib/report-queries.ts"
import { makeRange, presets } from "../src/lib/range.ts"

test("a new overview card refreshes full site discovery without dropping goals", async (t) => {
  const client = new QueryClient()
  const first = { id: "one", host: "one.test", goals: ["signup"] }
  const second = { id: "two", host: "two.test" }
  const sites = [first]
  client.setQueryData(sitesKey, sites)
  t.mock.method(globalThis, "fetch", async () => Response.json({
    sites: [{ id: first.id, host: first.host }, second],
    reports: [],
  }))
  const overview = await client.fetchQuery(overviewQueryOptions(sites, makeRange(presets[1])))
  assert.equal(overview.data.sites.length, 2)
  assert.equal(client.getQueryState(sitesKey)?.isInvalidated, true)
  assert.deepEqual(client.getQueryData(sitesKey), sites)
  client.clear()
})

test("a permanent range error stops polling a cached stale report", async (t) => {
  const data = { stale: true }
  assert.equal(staleReportInterval({ state: { data, error: null } }), 5_000)
  t.mock.method(globalThis, "fetch", async () =>
    Response.json({ error: "rolled-up history requires daily intervals" }, { status: 400 }),
  )
  await assert.rejects(readOverview(makeRange(presets[0])), (error) => {
    assert.ok(error instanceof InvalidReportRange)
    assert.equal(staleReportInterval({ state: { data, error } }), false)
    return true
  })
})

test("rolling updates preserve the previous report only for the same website", () => {
  const first = { id: "one", host: "one.test" }
  const second = { id: "two", host: "two.test" }
  const previous = makeRange(presets[0], new Date("2026-12-11T12:00:00Z"))
  const current = makeRange(presets[0], new Date("2026-12-11T12:01:00Z"))
  const report = { stale: false }
  const options = dashboardQueryOptions(first, current, first.host)
  assert.equal(options.placeholderData(report, dashboardQueryOptions(first, previous, first.host)), report)
  assert.equal(options.placeholderData(report, dashboardQueryOptions(second, previous, second.host)), undefined)
})

test("a denied report or sign-in redirect clears cached sites and reports without retry", async (t) => {
  const site = { id: "one", host: "one.test", goals: ["signup"] }
  const range = makeRange(presets[1])
  const options = dashboardQueryOptions(site, range, site.host)
  const responses = [
    new Response(null, { status: 401 }),
    new Response(null, { status: 403 }),
    new Response(null, { status: 302 }),
    { type: "opaqueredirect", status: 0 },
  ]
  let index = 0
  const fetch = t.mock.method(globalThis, "fetch", async (_url, init) => {
    assert.equal(init.redirect, "manual")
    return responses[index++]
  })
  const denied = t.mock.fn()
  const client = dashboardClient(denied)
  for (let i = 0; i < responses.length; i++) {
    client.setQueryData(sitesKey, [site])
    client.setQueryData(options.queryKey, { data: { stats: { pageviews: 10 } }, stale: true })
    client.setQueryData(["bucketstream", "overview"], { data: { sites: [site] } })
    await assert.rejects(client.fetchQuery({ ...options, staleTime: 0 }), DashboardAccessDenied)
    assert.equal(client.getQueryCache().getAll().length, 0)
  }
  assert.equal(denied.mock.callCount(), 4)
  assert.equal(fetch.mock.callCount(), 4)
})

test("read-only viewers keep site data when only administration is denied", async (t) => {
  const denied = t.mock.fn()
  const client = dashboardClient(denied)
  const sites = [{ id: "one", host: "one.test" }]
  client.setQueryData(sitesKey, sites)
  t.mock.method(globalThis, "fetch", async () => new Response(null, { status: 403 }))
  await assert.rejects(
    client.fetchQuery({ queryKey: ["bucketstream", "site-admin"], queryFn: () => canCreateSites() }),
    /administer sites/,
  )
  assert.equal(denied.mock.callCount(), 0)
  assert.deepEqual(client.getQueryData(sitesKey), sites)
  client.clear()
})

test("daily reports poll while visible and refresh stale data on focus", async (t) => {
  const site = { id: "one", host: "one.test" }
  const range = makeRange(presets[1])
  const daily = overviewQueryOptions([site], range)
  const report = { data: { sites: [site], reports: [] }, stale: false }
  const state = { data: report, error: null }
  for (const options of [daily, dashboardQueryOptions(site, range, site.host)]) {
    assert.equal(options.refetchInterval({ state }), 60_000)
    assert.equal(options.refetchInterval({ state: { ...state, data: { stale: true } } }), 5_000)
    assert.equal(options.refetchInterval({ state: { ...state, error: new InvalidReportRange() } }), false)
  }
  const hourly = overviewQueryOptions([site], makeRange(presets[0]))
  assert.equal(hourly.refetchInterval({ state }), false)

  const client = dashboardClient(() => assert.fail("unexpected denial"))
  client.mount()
  client.setQueryData(daily.queryKey, report, { updatedAt: Date.now() - 3_600_000 })
  const fetch = t.mock.method(globalThis, "fetch", async () => Response.json(report.data))
  const observer = new QueryObserver(client, { ...daily, refetchOnMount: false })
  const unsubscribe = observer.subscribe(() => {})
  t.after(() => {
    unsubscribe()
    client.unmount()
    client.clear()
    focusManager.setFocused(undefined)
  })
  assert.equal(fetch.mock.callCount(), 0)
  focusManager.setFocused(false)
  focusManager.setFocused(true)
  await new Promise(resolve => setImmediate(resolve))
  assert.equal(fetch.mock.callCount(), 1)
  assert.equal(observer.getCurrentResult().isStale, false)
})

test("settings load only event counts and share them with the funnel editor", async (t) => {
  const client = new QueryClient()
  t.after(() => client.clear())
  const site = { id: "one", host: "one.test", goals: ["signup"] }
  const range = makeRange(presets[1])
  const calls: string[] = []
  t.mock.method(globalThis, "fetch", async (path: string) => {
    const url = new URL(path, "https://example.test")
    assert.equal(url.pathname, "/api/v1/sites/one/breakdowns")
    const params = url.searchParams
    assert.equal(params.get("include_funnels"), "false")
    assert.equal(params.has("host"), false)
    const section = params.get("section")
    assert.ok(section)
    calls.push(`${section}:${params.get("measure")}`)
    return Response.json({ sections: { [section]: [] } })
  })

  const observer = new QueryObserver(client, settingsQueryOptions(site, range, "pages", false))
  const unsubscribe = observer.subscribe(() => {})
  t.after(unsubscribe)
  assert.deepEqual(calls, [])
  await client.fetchQuery(settingsQueryOptions(site, range, "events", true))
  assert.deepEqual(calls, ["events:count"])
  await Promise.all([
    client.fetchQuery(settingsQueryOptions(site, range, "events", true)),
    client.fetchQuery(settingsQueryOptions(site, range, "pages", true)),
  ])
  assert.deepEqual(calls, ["events:count", "pages:visitors"])
  const changed = { ...site, goals: ["paid"] }
  await client.fetchQuery(settingsQueryOptions(changed, range, "events", true))
  await client.fetchQuery(settingsQueryOptions(changed, range, "pages", true))
  assert.deepEqual(calls, ["events:count", "pages:visitors", "events:count"])
})

test("reports use stable error codes and still handle message-only API responses", async (t) => {
  const failures = [
    { code: "REPORT_CAPACITY_REACHED", error: "Server is busy" },
    { error: "historical query capacity reached" },
    { code: "BREAKDOWNS_UNAVAILABLE", error: "historical query capacity reached" },
  ]
  t.mock.method(globalThis, "fetch", async () =>
    Response.json(failures.shift(), { status: 503, headers: { "Retry-After": "7" } }),
  )
  const request = () => readOverview(makeRange(presets[1]))
  await assert.rejects(request(), /Try again in 7 seconds/)
  await assert.rejects(request(), /Try again in 7 seconds/)
  await assert.rejects(request(), /Traffic breakdowns could not be calculated/)
})

test("dashboard counts and visitor rankings use distinct requests and cache keys", async (t) => {
  const site = { id: "one", host: "one.test" }
  const range = makeRange(presets[1])
  const counts = dashboardQueryOptions(site, range, site.host)
  const visitors = dashboardQueryOptions(site, range, site.host, "visitors")
  assert.notDeepEqual(counts.queryKey, visitors.queryKey)
  const data = {
    data: { stats: { pageviews: 10 }, breakdowns: { sections: { pages: [{ count: 10 }], events: [] } } },
  }
  const placeholder = visitors.placeholderData(data, counts)
  assert.equal(placeholder.data.stats.pageviews, 10)
  assert.deepEqual(placeholder.data.breakdowns.sections.events, [])
  assert.equal(placeholder.data.breakdowns.sections.pages, undefined)
  assert.equal(visitors.placeholderData(data, dashboardQueryOptions(site, makeRange(presets[2]), site.host)), undefined)
  const measures = []
  t.mock.method(globalThis, "fetch", async (url) => {
    measures.push(new URL(url, "https://example.test").searchParams.get("measure"))
    return new Response(null, { status: 403 })
  })
  const client = new QueryClient()
  for (const options of [counts, visitors]) {
    await assert.rejects(client.fetchQuery(options), DashboardAccessDenied)
  }
  assert.deepEqual(measures, ["count", "visitors"])
  client.clear()
})
