import assert from "node:assert/strict"
import { test } from "node:test"
import { faviconUrl } from "../src/lib/source-icons.ts"

const duckDuckGo = "https://icons.duckduckgo.com/ip3/{{domain}}.ico"

test("missing, local and malformed icon hosts never generate remote requests", () => {
  for (const value of [
    undefined, "localhost", "internal.localhost", "admin.local.", "metrics.corp",
    "192.168.0.1", "[::1]", "host:80", "user@example.com", "example.com/path", "co.uk",
  ]) {
    assert.equal(faviconUrl(value, duckDuckGo), undefined, value)
  }
})

test("explicit public icon hosts keep their favicon", () => {
  assert.equal(faviconUrl("News.Example.co.uk.", duckDuckGo), "https://icons.duckduckgo.com/ip3/news.example.co.uk.ico")
  assert.equal(faviconUrl("github.com", "https://icons.example.net/?site={{domain}}"), "https://icons.example.net/?site=github.com")
})

test("no icon request is generated while loading configuration or when disabled", () => {
  assert.equal(faviconUrl("github.com"), undefined)
  assert.equal(faviconUrl("github.com", null), undefined)
  assert.equal(faviconUrl("github.com", "http://icons.example.net/{{domain}}"), undefined)
})
