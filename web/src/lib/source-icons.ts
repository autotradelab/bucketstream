import { parse } from "tldts"

// Only use explicit icon metadata. A display label can contain a private hostname.
export function sourceHost(value?: string): string | undefined {
  if (!value) return undefined
  const candidate = value.trim().toLowerCase().replace(/\.$/, "")
  if (
    candidate.length > 253 ||
    !candidate.includes(".") ||
    !candidate.split(".").every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))
  )
    return undefined
  const { domain, isIcann } = parse(candidate)
  return domain && isIcann ? candidate : undefined
}

export function faviconUrl(value?: string, template?: string | null) {
  const host = sourceHost(value)
  if (!host || !template?.includes("{{domain}}")) return undefined
  try {
    const url = new URL(template.replace("{{domain}}", encodeURIComponent(host)))
    return url.protocol === "https:" && !url.username && !url.password ? url.href : undefined
  } catch {
    return undefined
  }
}
