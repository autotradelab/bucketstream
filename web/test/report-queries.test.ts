import assert from "node:assert/strict"
import { test } from "node:test"
import { QueryClient } from "@tanstack/react-query"
import { InvalidReportRange, readOverview, staleReportInterval } from "../src/lib/api.ts"
import { overviewQueryOptions, sitesKey } from "../src/lib/report-queries.ts"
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
