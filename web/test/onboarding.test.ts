import assert from "node:assert/strict"
import { test } from "node:test"
import { canCreateSites, readSites } from "../src/lib/api.ts"
import { trackingSnippet } from "../src/lib/tracking-snippet.ts"

test("an empty discovery response is valid onboarding data", async (context) => {
  context.mock.method(globalThis, "fetch", async () => new Response("[]", { status: 200 }))
  assert.deepEqual(await readSites(), [])
})

test("discovery failures are not treated as an empty account", async (context) => {
  context.mock.method(globalThis, "fetch", async () => new Response(null, { status: 503 }))
  await assert.rejects(readSites(), /temporarily unavailable/)
})

test("tracker uses the supplied collector and registered hostname", () => {
  assert.equal(trackingSnippet(" https://collect.example.com/ ", "www.example.com"),
    '<script defer referrerpolicy="no-referrer" src="https://collect.example.com/tracker.js" data-domain="www.example.com"></script>')
  assert.equal(trackingSnippet("http://localhost:8080", "localhost"),
    '<script defer referrerpolicy="no-referrer" src="http://localhost:8080/tracker.js" data-domain="localhost"></script>')
})

test("incomplete and ambiguous collector addresses do not produce install snippets", () => {
  for (const address of ["", "collect.example.com", "javascript:alert(1)", "https://user:pass@example.com", "https://example.com/tracker.js", "https://example.com?token=abc", "https://example.com/#fragment"]) {
    assert.equal(trackingSnippet(address, "example.com"), undefined)
  }
  assert.equal(trackingSnippet("https://collect.example.com", ""), undefined)
})

test("hostname attributes cannot break out of the generated HTML", () => {
  assert.equal(trackingSnippet("https://collect.example.com", 'a"<>&'),
    '<script defer referrerpolicy="no-referrer" src="https://collect.example.com/tracker.js" data-domain="a&quot;&lt;&gt;&amp;"></script>')
})


test("site discovery errors do not claim a date range failed", async (context) => {
  context.mock.method(globalThis, "fetch", async () => new Response(null, { status: 400 }))
  await assert.rejects(readSites(), /Bucketstream could not load sites\./)
})

test("site discovery preserves a specific server explanation", async (context) => {
  context.mock.method(globalThis, "fetch", async () => new Response(JSON.stringify({ error: "Site configuration is invalid." }), { status: 400 }))
  await assert.rejects(readSites(), /Site configuration is invalid/)
})


test("site administration distinguishes disabled from unavailable", async (context) => {
  const fetchMock = context.mock.method(globalThis, "fetch", async () => new Response(null, { status: 204 }))
  assert.equal(await canCreateSites(), true)
  fetchMock.mock.mockImplementation(async () => new Response(null, { status: 404 }))
  assert.equal(await canCreateSites(), false)
  fetchMock.mock.mockImplementation(async () => new Response(null, { status: 503 }))
  await assert.rejects(canCreateSites(), /Could not check site administration/)
  fetchMock.mock.mockImplementation(async () => new Response(null, { status: 403 }))
  await assert.rejects(canCreateSites(), /access was denied/)
})
