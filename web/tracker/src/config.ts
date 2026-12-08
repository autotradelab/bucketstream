import type { TrackerConfig } from "./types"

export function readConfig(script: HTMLScriptElement): TrackerConfig | undefined {
  try {
    let referrer = ""
    try {
      referrer = document.referrer ? new URL(document.referrer).origin : ""
    } catch {
      // Invalid referrers are treated as direct visits.
    }

    return {
      domain: script.dataset.domain || location.hostname,
      endpoint: new URL(script.dataset.endpoint || "/api/event", script.src),
      visitors: script.hasAttribute("data-visitors"),
      referrer,
    }
  } catch {
    // A malformed endpoint must not interrupt the host page.
    return undefined
  }
}
