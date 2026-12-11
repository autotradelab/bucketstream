import { sendEvent } from "./networking"
import type { Track, TrackerConfig } from "./types"
import { readVisitor } from "./visitor"

export function createTrack(config: TrackerConfig): Track {
  const visitor = readVisitor(config)

  return (name) => {
    const url = new URL(location.href)
    return sendEvent(config.endpoint, {
      domain: config.domain,
      name,
      url: url.origin + url.pathname,
      event_id: crypto.randomUUID(),
      visitor_id: visitor,
      referrer: config.referrer,
      campaign: {
        source: url.searchParams.get("utm_source"),
        medium: url.searchParams.get("utm_medium"),
        name: url.searchParams.get("utm_campaign"),
        content: url.searchParams.get("utm_content"),
        term: url.searchParams.get("utm_term"),
      },
    })
  }
}
