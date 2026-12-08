// Provider names are resolved by the API; this helper only accepts DNS names.
export function sourceHost(value: string): string | undefined {
  const candidate = value.trim().toLowerCase().replace(/\.$/, "")
  if (
    candidate.length > 253 ||
    !candidate.includes(".") ||
    !candidate.split(".").every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))
  )
    return undefined
  return candidate
}

export function faviconUrl(value: string) {
  const host = sourceHost(value)
  return host ? `https://icons.duckduckgo.com/ip3/${encodeURIComponent(host)}.ico` : undefined
}
