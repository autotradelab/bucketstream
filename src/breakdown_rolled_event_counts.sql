UNION ALL
SELECT 'events', name, NULL, total, 0
FROM report_daily_counts WHERE complete AND name <> 'pageview' AND {custom_events} AND $9 IS NULL
UNION ALL
SELECT '_referrer_total', 'pageview', NULL, total, 0
FROM report_daily_counts WHERE complete AND name = 'pageview' AND {coverage} AND $9 IS NULL
UNION ALL
SELECT '_referrer_coverage', 'recorded', NULL, recorded, 0
FROM report_daily_counts WHERE complete AND name = 'pageview' AND recorded > 0 AND {coverage} AND $9 IS NULL
UNION ALL
SELECT '_referrer_coverage', 'unavailable', NULL, total - recorded, 0
FROM report_daily_counts WHERE complete AND name = 'pageview' AND total > recorded AND {coverage} AND $9 IS NULL
