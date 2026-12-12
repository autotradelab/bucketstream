import { execFileSync } from "node:child_process"
import { test } from "node:test"
import { fileURLToPath } from "node:url"

test("web validators match the published Rust report schema", () => {
  const script = fileURLToPath(new URL("../scripts/generate-reports.mjs", import.meta.url))
  execFileSync(process.execPath, [script, "--check"])
})
