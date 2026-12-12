import assert from "node:assert/strict"
import { after, before, test } from "node:test"
import { setTimeout as delay } from "node:timers/promises"
import { chromium } from "playwright-core"
import { trackingSnippet } from "../../web/src/lib/tracking-snippet.ts"

const dashboard = `http://127.0.0.1:${process.env.BUCKETSTREAM_DASHBOARD_PORT ?? 19385}`
const collector = `http://127.0.0.1:${process.env.BUCKETSTREAM_COLLECTOR_PORT ?? 19384}`
let browser

async function pageview(domain) {
  const response = await fetch(`${collector}/api/event`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ domain, name: "pageview", url: `https://${domain}/`, location: { country: "NL" } }),
  })
  assert.equal(response.status, 202, `collector rejected a pageview for ${domain}`)
}

before(async () => {
  browser = await chromium.launch({
    channel: "chrome",
    args: ["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  })
  for (const [site, count] of [["one.test", 5], ["two.test", 2]]) {
    for (let i = 0; i < count; i++) await pageview(site)
  }
})
after(async () => browser?.close())

async function openPage(t) {
  const page = await browser.newPage({ viewport: { width: 1800, height: 1550 }, reducedMotion: "reduce" })
  t.after(() => page.close())
  return page
}

test("tracker loads and posts without the page URL in Referer while retaining Origin", async t => {
  const site = "https://site.example.com"
  for (const origin of [site, "https://collect.example.com"]) {
    const page = await openPage(t)
    let scriptHeaders
    await page.route("**/*", async route => {
      const request = route.request()
      if (request.resourceType() === "document") {
        return route.fulfill({
          contentType: "text/html",
          headers: { "Referrer-Policy": "unsafe-url" },
          body: trackingSnippet(origin, "site.example.com"),
        })
      }
      if (request.resourceType() === "script") {
        scriptHeaders = await request.allHeaders()
        return route.fulfill({ path: "web/public/tracker.js", contentType: "text/javascript" })
      }
      return route.fulfill({ status: 202, headers: { "Access-Control-Allow-Origin": site } })
    })
    const received = page.waitForRequest(`${origin}/api/event`)
    await page.goto(`${site}/private?token=secret`)
    const headers = await (await received).allHeaders()
    assert.equal(headers.origin, site)
    assert.equal(headers.referer, undefined)
    assert.equal(scriptHeaders.referer, undefined)
  }
})

test("the open 24-hour report advances without navigation", async t => {
  const page = await openPage(t)
  await page.clock.install({ time: new Date() })
  const initial = page.waitForResponse("**/api/v1/sites/one.test/dashboard?*")
  await page.goto(`${dashboard}/?site=one.test&range=24h&view=compact`)
  const first = new URL((await initial).url()).searchParams
  await page.getByText("Pageviews", { exact: true }).first().waitFor()
  await page.waitForFunction(() => document.visibilityState === "visible")
  const advanced = page.waitForRequest(request => {
    const url = new URL(request.url())
    return url.pathname === "/api/v1/sites/one.test/dashboard" &&
      url.searchParams.get("to") > first.get("to")
  })
  await page.clock.fastForward(61_000)
  const second = new URL((await advanced).url()).searchParams
  assert.ok(Date.parse(second.get("to")) - Date.parse(first.get("to")) >= 60_000)
  assert.equal(Date.parse(second.get("to")) - Date.parse(second.get("from")), 86_400_000)
})

test("new overview cards open with current rolling dates and full site settings", async t => {
  const page = await openPage(t)
  const now = Date.now()
  await page.clock.setFixedTime(new Date(now - 2 * 60 * 60 * 1000))
  let reads = 0
  await page.route("**/api/v1/sites", route => {
    // Simulate another administrator adding two.test just after initial discovery.
    const sites = [{ id: "one.test", host: "one.test" }, { id: "empty.test", host: "empty.test" }]
    if (++reads > 1) sites.splice(1, 0, { id: "two.test", host: "two.test", goals: ["signup"] })
    return route.fulfill({ json: sites })
  })
  await page.goto(`${dashboard}/?range=24h`)
  const card = page.getByRole("link", { name: "two.test", exact: true })
  await card.waitFor()
  await page.clock.setFixedTime(new Date(now))
  const request = page.waitForRequest("**/api/v1/sites/two.test/dashboard?*")
  await card.click()
  const params = new URL((await request).url()).searchParams
  assert.equal(Date.parse(params.get("to")), Math.floor(now / 1000) * 1000 + 1000)
  await page.getByText("signup", { exact: true }).waitFor()
  assert.equal(reads, 2)
})

// Runs inside Chrome. Record every DOM commit, including a disappearing value or popup
// after the first complete render. Polling only the final counts would miss a split update.
function observeCounts(view) {
  const hosts = ["one.test", "two.test", "empty.test"]
  const popup = view === "popup" && document.querySelector(".maplibregl-popup")
  const history = []
  window.reportHistory = history
  function record() {
    const lines = (document.body?.innerText ?? "").split("\n").map(line => line.trim())
    const valueAfter = (label, pattern) => {
      const index = lines.indexOf(label)
      const match = index >= 0 && lines[index + 1]?.match(pattern)
      return match ? Number(match[1]) : null
    }
    const headline = valueAfter("Pageviews", /^(\d+)$/)
    const counts = view === "overview"
      ? [headline, ...hosts.map(host => valueAfter(host, /^(\d+) pageviews$/))]
      : [headline, valueAfter("Netherlands", /^(\d+) pageviews$/),
         popup?.isConnected && document.querySelector(".maplibregl-popup") === popup]
    if (history.length === 0 && counts.includes(null)) return
    if (JSON.stringify(history.at(-1)) !== JSON.stringify(counts)) history.push(counts)
  }
  record()
  new MutationObserver(record).observe(document, { subtree: true, childList: true, characterData: true })
}

async function expectCounts(page, expected) {
  await page.waitForFunction(counts => JSON.stringify(window.reportHistory?.at(-1)) === JSON.stringify(counts), expected)
}

test("all-sites cards and combined headline advance together through cache revalidation", async t => {
  const page = await openPage(t)
  const before = [7, 5, 2, 0]
  const after = [8, 5, 3, 0]
  await page.addInitScript(observeCounts, "overview")
  await page.goto(`${dashboard}/?range=7d`)
  await expectCounts(page, before)
  await pageview("two.test")

  async function reloadOverview(cacheStatus) {
    const [response] = await Promise.all([
      page.waitForResponse(res => new URL(res.url()).pathname === "/api/v1/overview"),
      page.reload(),
    ])
    assert.equal(await response.headerValue("x-bucketstream-report-cache"), cacheStatus)
  }
  await reloadOverview("HIT")
  await expectCounts(page, before)
  // Exercise the real 30-second server cache and the UI's automatic retry of STALE.
  await delay(31_000)
  await reloadOverview("STALE")
  await expectCounts(page, after)
  assert.deepEqual(await page.evaluate(() => window.reportHistory), [before, after])
})

test("an open Netherlands popup advances with the headline on dashboard refresh", async t => {
  const page = await openPage(t)
  await page.goto(`${dashboard}/?site=one.test&range=7d&view=detailed`)
  const canvas = page.locator(".maplibregl-canvas")
  await canvas.waitFor()
  // The Netherlands is the only shaded country in this fixture. Use the actual
  // painted pixels so map projection, padding and WebGL timing can vary.
  await page.getByRole("button", { name: "Zoom in", exact: true }).click()
  const popup = page.locator(".maplibregl-popup").filter({ hasText: "Netherlands" })
  const deadline = Date.now() + 15_000
  while (!(await popup.isVisible()) && Date.now() < deadline) {
    const png = await canvas.screenshot()
    const position = await page.evaluate(async base64 => {
      const image = new Image()
      image.src = "data:image/png;base64," + base64
      await image.decode()
      const context = new OffscreenCanvas(image.width, image.height).getContext("2d")
      context.drawImage(image, 0, 0)
      const { data } = context.getImageData(0, 0, image.width, image.height)
      const blue = []
      for (let i = 0; i < data.length; i += 4) {
        if (data[i + 2] - data[i] > 65) blue.push(i / 4)
      }
      if (!blue.length) return null
      const pixel = blue[Math.floor(blue.length / 2)]
      return { x: pixel % image.width, y: Math.floor(pixel / image.width) }
    }, png.toString("base64"))
    if (position) await canvas.click({ position })
    await delay(150)
  }
  assert.ok(await popup.isVisible(), "clicking the shaded country should open the Netherlands popup")
  await page.evaluate(observeCounts, "popup")
  const before = [5, 5, true], after = [6, 6, true]
  await expectCounts(page, before)
  await pageview("one.test")
  assert.deepEqual(await page.evaluate(() => window.reportHistory), [before])
  await page.getByRole("button", { name: "Refresh", exact: true }).click()
  await expectCounts(page, after)
  assert.deepEqual(await page.evaluate(() => window.reportHistory), [before, after])
})

test("a gateway sign-in redirect clears the previously visible dashboard", async t => {
  const page = await openPage(t)
  await page.goto(`${dashboard}/?site=one.test&range=7d&view=compact`)
  const breakdowns = page.getByRole("heading", { name: "Traffic breakdowns" })
  await breakdowns.waitFor()

  await page.route("**/api/v1/sites/one.test/dashboard?*", route =>
    route.fulfill({ status: 302, headers: { Location: `${dashboard}/sign-in` } }),
  )
  await page.getByRole("button", { name: "Refresh", exact: true }).click()
  await page.getByText("Dashboard access was denied. Sign in again and reload.", { exact: true }).waitFor()
  assert.equal(await breakdowns.count(), 0)
  assert.equal(await page.getByRole("button", { name: "Refresh", exact: true }).count(), 0)
})

test("site aliases reuse a cached report only after host validation", async () => {
  const url = new URL("/api/v1/sites/one.test/stats?from=2026-01-01&to=2026-01-02", dashboard)
  const first = await fetch(url)
  assert.equal(first.status, 200)
  const stats = await first.json()
  for (const host of ["one.test", "www.one.test"]) {
    url.searchParams.set("host", host)
    const alias = await fetch(url)
    assert.equal(alias.headers.get("X-Bucketstream-Report-Cache"), "HIT")
    assert.deepEqual(await alias.json(), stats)
  }
  url.searchParams.set("host", "two.test")
  const rejected = await fetch(url)
  assert.equal(rejected.status, 404)
  assert.equal((await rejected.json()).code, "UNKNOWN_SITE")
})

test("settings request only the suggestions used by the active editor", async t => {
  const page = await openPage(t)
  const requests = []
  page.on("request", request => {
    const { pathname, searchParams } = new URL(request.url())
    if (pathname.endsWith("/dashboard")) requests.push("dashboard")
    if (pathname.endsWith("/breakdowns")) {
      requests.push(["section", "measure", "include_funnels"].map(key => searchParams.get(key)))
    }
  })
  await page.goto(`${dashboard}/?site=one.test&range=24h&settings=funnels`)
  const add = page.getByRole("button", { name: "Add funnel" })
  await add.waitFor()
  assert.deepEqual(requests, [])
  const events = page.waitForResponse("**/breakdowns?*section=events*")
  const pages = page.waitForResponse("**/breakdowns?*section=pages*")
  await add.click()
  for (const response of await Promise.all([events, pages])) assert.equal(response.status(), 200)
  assert.deepEqual(requests.sort(), [["events", "count", "false"], ["pages", "visitors", "false"]])
})

test("collector, site administration and every report agree on a new site's events", async t => {
  const request = async (base, path, status, options) => {
    const response = await fetch(base + path, options)
    assert.equal(response.status, status, `${options?.method ?? "GET"} ${path}`)
    return response
  }
  const get = async (path) => (await request(dashboard, path, 200)).json()
  const write = (method, body) => ({
    method,
    headers: { "Content-Type": "application/json", "X-Bucketstream-Admin": "1" },
    body: JSON.stringify(body),
  })
  await request(collector, "/healthz", 204)
  await request(collector, "/readyz", 204)
  if (process.env.BUCKETSTREAM_E2E_METRICS_URL) {
    const metrics = await request(process.env.BUCKETSTREAM_E2E_METRICS_URL, "", 200)
    assert.match(await metrics.text(), /^# (HELP|TYPE) bucketstream_/m)
  }
  const tracker = await request(collector, "/tracker.js", 200)
  assert.match(tracker.headers.get("content-type"), /javascript/)
  const domain = "e2e.test"
  assert.ok("collector_url" in await get("/api/v1/tracking-setup"))
  assert.ok("favicon_url" in await get("/api/v1/favicon-config"))
  await request(dashboard, "/api/admin/sites", 204)
  const site = await (await request(dashboard, "/api/admin/sites", 201, write("POST", { host: domain }))).json()
  const preflight = await request(collector, "/api/event", 204, {
    method: "OPTIONS",
    headers: { Origin: `https://${domain}`, "Access-Control-Request-Method": "POST" },
  })
  assert.equal(preflight.headers.get("access-control-allow-origin"), `https://${domain}`)
  const admin = `/api/admin/sites/${site.id}`
  const goal = { name: "signup", enabled: true }
  const steps = [{ kind: "page", value: "/start" }, { kind: "event", value: "signup" }]
  const funnel = { name: "Signup", steps }
  await request(dashboard, admin + "/goals", 204, write("PUT", goal))
  await request(dashboard, admin + "/funnels", 204, write("PUT", funnel))

  const event = {
    domain, name: "pageview", url: `https://${domain}/start`,
    visitor_id: "9d885cc6-d924-4e26-a12b-f0d99fb43781", session_id: 1,
    event_id: "85bab9d9-cb94-4ec1-9ae3-e89e1f8767bc",
  }
  const collect = (body, status = 202) => request(collector, "/api/event", status, write("POST", body))
  await collect(event)
  assert.equal((await (await collect(event)).json()).duplicate, true)
  assert.equal((await (await collect({ ...event, name: "signup" }, 409)).json()).code, "DUPLICATE_EVENT_CONFLICT")
  await collect({ ...event, name: "signup", event_id: "85bab9d9-cb94-4ec1-9ae3-e89e1f8767bd" })

  const now = Math.ceil(Date.now() / 1000) * 1000 + 1000
  const range = new URLSearchParams({
    from: new Date(now - 86_400_000).toISOString(),
    to: new Date(now).toISOString(),
    interval: "hour",
  })
  const api = `/api/v1/sites/${site.id}`
  const realtime = await get(api + "/realtime")
  assert.equal(realtime.events, 2)
  assert.equal(realtime.pageviews, 1)
  const stats = await get(`${api}/stats?${range}`)
  assert.equal(stats.events, 2)
  assert.equal(stats.pageviews, 1)
  assert.equal(stats.total_visits, 1)
  const breakdowns = await get(`${api}/breakdowns?${range}`)
  assert.equal(breakdowns.sections.events[0].label, "signup")
  assert.equal(breakdowns.sections.pages[0].label, "/start")
  assert.deepEqual(breakdowns.funnels[0].reached, [1, 1])
  const combined = await get(`${api}/dashboard?${range}`)
  assert.deepEqual(combined, { stats, breakdowns })
  const overview = await get(`/api/v1/overview?${range}`)
  assert.deepEqual(overview.reports.find(report => report.site === site.id), stats)

  const page = await openPage(t)
  await page.goto(`${dashboard}/?site=${domain}&range=24h&view=detailed`)
  await page.getByRole("heading", { name: "Traffic breakdowns" }).waitFor()
  await page.getByText("Signup", { exact: true }).waitFor()
  await page.goto(`${dashboard}/?site=${domain}&range=24h&settings=installation`)
  await page.getByRole("heading", { name: "Install the tracking script" }).waitFor()
  await page.getByRole("link", { name: "Custom events" }).click()
  await page.getByText("signup", { exact: true }).first().waitFor()
  await page.getByRole("link", { name: "Funnels", exact: true }).click()
  await page.getByText("Signup", { exact: true }).waitFor()
  await request(dashboard, admin + "/funnels", 204, write("PUT", { name: funnel.name, previous: steps, steps: null }))
  await request(dashboard, admin + "/goals", 204, write("PUT", { ...goal, enabled: false }))
  const updated = (await get("/api/v1/sites")).find(row => row.id === site.id)
  assert.deepEqual(updated.goals ?? [], [])
  assert.deepEqual(updated.funnels ?? [], [])
})
