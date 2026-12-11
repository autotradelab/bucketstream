function escapeAttribute(value: string) {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll('"', "&quot;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
}

export function trackingSnippet(collector: string, hostname: string): string | undefined {
  if (!collector.trim() || !hostname) return undefined
  try {
    const url = new URL(collector.trim())
    if (
      !["https:", "http:"].includes(url.protocol) ||
      url.username ||
      url.password ||
      url.search ||
      url.hash
    )
      return undefined
    // The collector serves the tracker at its root, independently of dashboard routing.
    if (url.pathname !== "/") return undefined
    return `<script defer referrerpolicy="no-referrer" src="${escapeAttribute(url.origin)}/tracker.js" data-domain="${escapeAttribute(hostname)}"></script>`
  } catch {
    return undefined
  }
}
