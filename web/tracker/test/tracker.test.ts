import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { readFileSync } from "node:fs"
import { test } from "node:test"
import { createContext, runInContext } from "node:vm"

const bundle = readFileSync(new URL("../../public/tracker.js", import.meta.url), "utf8")

interface Options {
  domain?: string
  endpoint?: string
  visitors?: boolean
  storageBlocked?: boolean
  store?: Map<string, string>
  hidden?: boolean
  prerendering?: boolean
  referrer?: string
  fetchFails?: boolean
  noCrypto?: boolean
  noScript?: boolean
}

type SimulatedEvent = { persisted?: boolean }

function browser(options: Options = {}) {
  const requests: { url: string; init: RequestInit; payload: Record<string, unknown> }[] = []
  const store = options.store || new Map<string, string>()
  const listeners = new Map<string, ((event: SimulatedEvent) => void)[]>()
  let storageReads = 0

  class Script {
    src = "https://collect.example.com/assets/tracker.js"
    dataset = { domain: options.domain, endpoint: options.endpoint }
    hasAttribute(name: string) {
      return name === "data-visitors" && Boolean(options.visitors)
    }
  }

  const location = new URL(
    "https://site.example.com/pricing?utm_source=news&utm_medium=email&utm_campaign=launch&utm_content=cta&utm_term=analytics&secret=private#top",
  )
  const document = {
    currentScript: options.noScript ? null : new Script(),
    referrer: options.referrer ?? "https://referrer.example.com/article?secret=private#part",
    visibilityState: options.hidden ? "hidden" : "visible",
    prerendering: Boolean(options.prerendering),
    addEventListener,
  }
  function addEventListener(name: string, callback: (event: SimulatedEvent) => void) {
    listeners.set(name, [...(listeners.get(name) || []), callback])
  }
  function dispatch(name: string, event: SimulatedEvent = {}) {
    for (const callback of listeners.get(name) || []) callback(event)
  }
  const history = {
    calls: 0,
    pushState(_state: unknown, _unused: string, url?: string | URL | null) {
      this.calls++
      if (url != null) location.href = new URL(url, location).href
    },
    replaceState(_state: unknown, _unused: string, url?: string | URL | null) {
      this.calls++
      if (url != null) location.href = new URL(url, location).href
    },
  }
  const context = createContext({
    document,
    location,
    history,
    URL,
    HTMLScriptElement: Script,
    queueMicrotask,
    crypto: options.noCrypto ? undefined : { randomUUID },
    addEventListener,
    fetch: async (url: URL, init: RequestInit) => {
      requests.push({ url: String(url), init, payload: JSON.parse(String(init.body)) })
      if (options.fetchFails) throw new Error("offline")
      return { status: 202 }
    },
    get localStorage() {
      storageReads++
      if (options.storageBlocked) throw new Error("storage disabled")
      return {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => store.set(key, value),
      }
    },
  })
  context.window = context
  const load = () => runInContext(bundle, context)
  load()
  return {
    requests,
    store,
    dispatch,
    document,
    location,
    history,
    context,
    load,
    storageReads: () => storageReads,
  }
}

const flush = () => new Promise<void>((resolve) => queueMicrotask(resolve))

test("standalone bundle preserves payloads, attribution, and privacy defaults", () => {
  const b = browser({ domain: "group.example.com" })
  assert.equal(b.requests.length, 1)
  const { url, init, payload } = b.requests[0]
  assert.equal(url, "https://collect.example.com/api/event")
  assert.equal(init.method, "POST")
  assert.equal(init.keepalive, true)
  assert.equal(init.credentials, "omit")
  assert.equal(init.referrer, "")
  assert.equal((init.headers as Record<string, string>)["Content-Type"], "text/plain")
  assert.equal(payload.domain, "group.example.com")
  assert.equal(payload.name, "pageview")
  assert.equal(payload.url, "https://site.example.com/pricing")
  assert.equal(payload.referrer, "https://referrer.example.com")
  assert.deepEqual(payload.campaign, {
    source: "news",
    medium: "email",
    name: "launch",
    content: "cta",
    term: "analytics",
  })
  assert.ok(typeof payload.event_id === "string")
  assert.match(payload.event_id, /^[0-9a-f-]{36}$/)
  assert.equal("visitor_id" in payload, false)
  assert.equal(b.storageReads(), 0)
})

test("custom events keep the API and return the response promise", async () => {
  const b = browser({ endpoint: "../events" })
  const result = await b.context.bucketstream.track("signup")
  assert.equal(result.status, 202)
  assert.equal(b.requests[1].payload.name, "signup")
  assert.equal(b.requests[1].url, "https://collect.example.com/events")
  assert.equal(b.requests[1].payload.domain, "site.example.com")
  assert.notEqual(b.requests[0].payload.event_id, b.requests[1].payload.event_id)
})

test("history navigation tracks paths once and preserves native calls", async () => {
  const b = browser()
  b.history.pushState({}, "", "/about?secret=private")
  await flush()
  b.history.replaceState({}, "", "/about?different=query#section")
  await flush()
  b.dispatch("popstate")
  b.location.pathname = "/pricing"
  b.dispatch("popstate")
  assert.equal(b.history.calls, 2)
  assert.deepEqual(
    b.requests.map(({ payload }) => payload.url),
    [
      "https://site.example.com/pricing",
      "https://site.example.com/about",
      "https://site.example.com/pricing",
    ],
  )
})

test("hidden and prerendered pages wait until visible and activated", () => {
  const b = browser({ hidden: true, prerendering: true })
  assert.equal(b.requests.length, 0)
  b.document.visibilityState = "visible"
  b.dispatch("visibilitychange")
  assert.equal(b.requests.length, 0)
  b.document.prerendering = false
  b.dispatch("prerenderingchange")
  b.dispatch("visibilitychange")
  assert.equal(b.requests.length, 1)
  b.document.visibilityState = "hidden"
  b.location.pathname = "/about"
  b.dispatch("popstate")
  assert.equal(b.requests.length, 1)
  b.document.visibilityState = "visible"
  b.dispatch("visibilitychange")
  assert.equal(b.requests.length, 2)
})

test("back/forward cache restores count another visit; ordinary pageshow does not", () => {
  const b = browser()
  b.dispatch("pageshow", { persisted: false })
  assert.equal(b.requests.length, 1)
  b.dispatch("pageshow", { persisted: true })
  assert.equal(b.requests.length, 2)
})

test("loading the script twice does not double-track or wrap history twice", async () => {
  const b = browser()
  const pushState = b.history.pushState
  b.load()
  assert.equal(b.requests.length, 1)
  assert.equal(b.history.pushState, pushState)
  b.history.pushState({}, "", "/next")
  await flush()
  assert.equal(b.requests.length, 2)
})

test("visitor IDs are opt-in, persistent, and isolated by domain", () => {
  const store = new Map<string, string>()
  const first = browser({ visitors: true, store })
  const second = browser({ visitors: true, store })
  const other = browser({ visitors: true, store, domain: "other.example.com" })
  const visitorId = first.requests[0].payload.visitor_id
  assert.ok(typeof visitorId === "string")
  assert.match(visitorId, /^[0-9a-f-]{36}$/)
  assert.equal(first.requests[0].payload.visitor_id, second.requests[0].payload.visitor_id)
  assert.notEqual(first.requests[0].payload.visitor_id, other.requests[0].payload.visitor_id)
})

test("malformed opt-in visitor IDs are replaced before the first request", () => {
  const key = "bucketstream:visitor:site.example.com"
  const store = new Map([[key, "invalid"]])
  const first = browser({ visitors: true, store })
  const repaired = store.get(key)
  assert.match(repaired ?? "", /^[0-9a-f-]{36}$/)
  assert.equal(first.requests[0].payload.visitor_id, repaired)
  assert.equal(browser({ visitors: true, store }).requests[0].payload.visitor_id, repaired)
})

test("blocked storage and malformed referrers do not prevent collection", () => {
  const b = browser({ visitors: true, storageBlocked: true, referrer: "not a url" })
  assert.equal(b.requests.length, 1)
  assert.equal("visitor_id" in b.requests[0].payload, false)
  assert.equal(b.requests[0].payload.referrer, "")
})

test("network errors resolve without rejecting the host page's promise", async () => {
  const b = browser({ fetchFails: true })
  assert.equal(await b.context.bucketstream.track("signup"), undefined)
})

test("missing script, unsupported crypto, and invalid endpoints safely skip initialization", () => {
  for (const options of [{ noScript: true }, { noCrypto: true }, { endpoint: "http://[" }]) {
    const b = browser(options)
    assert.equal(b.requests.length, 0)
    assert.equal(b.context.bucketstream, undefined)
  }
})
