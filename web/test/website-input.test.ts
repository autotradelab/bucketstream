import assert from "node:assert/strict"
import { test } from "node:test"
import { normalizeDomain } from "../src/lib/website-input.ts"

test("domain input accepts pasted URLs normalizing www while keeping subdomains", () => {
  assert.equal(normalizeDomain(" HTTPS://WWW.Example.com/path?q=1 "), "example.com")
  assert.equal(normalizeDomain("app.example.com"), "app.example.com")
  assert.equal(normalizeDomain("www.app.example.com"), "app.example.com")
})
