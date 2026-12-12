import type { Stats } from "./api"

export function combineReports(reports: Stats[]): Stats | undefined {
  const first = reports[0]
  if (!first) return undefined
  const events = sum(reports, (report) => report.events)
  const pageviews = sum(reports, (report) => report.pageviews)
  const visits = nullableSum(reports.map((report) => report.total_visits))
  const visitors = nullableSum(reports.map((report) => report.unique_visitors))
  const linkedViews = nullableSum(reports.map((report) => report.session_pageviews ?? null))
  const bounceRate = weightedAverage(reports, "bounce_rate", "total_visits")
  const visitDuration = weightedAverage(reports, "visit_duration_seconds", "total_visits")
  const buckets = new Map<string, Stats["series"][number]>()

  for (const report of reports) {
    for (const point of report.series) {
      const current = buckets.get(point.start)
      buckets.set(point.start, {
        start: point.start,
        events: (current?.events ?? 0) + point.events,
        pageviews: (current?.pageviews ?? 0) + point.pageviews,
        unique_visitors: current
          ? addKnownCounts(current.unique_visitors, point.unique_visitors)
          : point.unique_visitors,
        total_visits: current
          ? addKnownCounts(current.total_visits, point.total_visits)
          : point.total_visits,
      })
    }
  }

  return {
    site: "all-sites",
    from: first.from,
    to: first.to,
    interval: first.interval,
    events,
    pageviews,
    unique_visitors: visitors,
    total_visits: visits,
    session_pageviews: linkedViews,
    views_per_visit:
      linkedViews != null && visits != null && visits > 0
        ? linkedViews / visits
        : weightedAverage(reports, "views_per_visit", "total_visits"),
    bounce_rate: bounceRate,
    visit_duration_seconds: visitDuration,
    hosts: reports.flatMap((report) => report.hosts),
    series: [...buckets.values()].sort((a, b) => a.start.localeCompare(b.start)),
    approximate_visitors: reports.some((report) => report.approximate_visitors),
    rolled_up: reports.some((report) => report.rolled_up),
  }
}

function sum(reports: Stats[], read: (report: Stats) => number) {
  return reports.reduce((total, report) => total + read(report), 0)
}

function addKnownCounts(left?: number, right?: number) {
  return left == null || right == null ? undefined : left + right
}

function nullableSum(values: Array<number | null>) {
  return values.every((value) => value != null)
    ? values.reduce<number>((total, value) => total + (value ?? 0), 0)
    : null
}

function weightedAverage(
  reports: Stats[],
  valueKey: "views_per_visit" | "bounce_rate" | "visit_duration_seconds",
  weightKey: "total_visits",
) {
  if (
    reports.some(
      (report) =>
        report[weightKey] !== 0 && (report[weightKey] == null || report[valueKey] == null),
    )
  )
    return null
  const available = reports.filter(
    (report) => report[valueKey] != null && report[weightKey] != null && report[weightKey] > 0,
  )
  const weight = available.reduce((total, report) => total + (report[weightKey] ?? 0), 0)
  return weight
    ? available.reduce(
        (total, report) => total + (report[valueKey] ?? 0) * (report[weightKey] ?? 0),
        0,
      ) / weight
    : null
}
