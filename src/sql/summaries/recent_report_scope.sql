INSERT INTO archive.recent_daily_report_counts
SELECT day, site, host, name, $1, min(seq), max(seq),
       min(seq) FILTER (WHERE has_details), max(seq) FILTER (WHERE has_details),
       count(*), count(*) FILTER (WHERE referrer_recorded)
FROM report_scope_events
GROUP BY ALL;
