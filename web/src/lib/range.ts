import type { Range } from "./api"

export const presets = [
  { label: "24h", days: 1, description: "Last 24 hours" },
  { label: "7d", days: 7, description: "Last 7 days" },
  { label: "30d", days: 30, description: "Last 30 days" },
  { label: "90d", days: 90, description: "Last 90 days" },
] as const
export type Preset = (typeof presets)[number]

const day = 86_400_000
export const rollingReportRefreshMs = 60_000
const dateLabel = new Intl.DateTimeFormat("en", { month: "short", day: "numeric", timeZone: "UTC" })
const hourLabel = new Intl.DateTimeFormat("en-GB", {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
  timeZone: "UTC",
})
export const number = new Intl.NumberFormat("en")
const compactNumber = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 })

export function makeRange(preset: Preset, now = new Date()): Range {
  if (preset.days === 1) {
    const exclusiveEnd = Math.floor(now.getTime() / 1_000) * 1_000 + 1_000
    const iso = (timestamp: number) => new Date(timestamp).toISOString().replace(".000Z", "Z")
    return { from: iso(exclusiveEnd - day), to: iso(exclusiveEnd), interval: "hour" }
  }
  const midnight = Math.floor(now.getTime() / day) * day
  const date = (timestamp: number) => new Date(timestamp).toISOString().slice(0, 10)
  return {
    from: date(midnight - (preset.days - 1) * day),
    to: date(midnight + day),
    interval: "day",
  }
}

export function formatRange(range: Range) {
  const start = new Date(range.from)
  const end = new Date(new Date(range.to).getTime() - (range.interval === "day" ? day : 0))
  return `${dateLabel.format(start)} – ${dateLabel.format(end)} UTC`
}

export function formatBucket(start: string, interval: Range["interval"]) {
  const date = new Date(start)
  return interval === "hour"
    ? `${dateLabel.format(date)}, ${hourLabel.format(date)}`
    : dateLabel.format(date)
}

export function formatAxisNumber(value: number) {
  return compactNumber.format(value)
}
