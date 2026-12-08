export function normalizeDomain(value: string) {
  const trimmed = value.trim().toLowerCase()
  try {
    return new URL(trimmed.includes("://") ? trimmed : `https://${trimmed}`).hostname
      .replace(/\.$/, "")
      .replace(/^www\./, "")
  } catch {
    return trimmed
  }
}
