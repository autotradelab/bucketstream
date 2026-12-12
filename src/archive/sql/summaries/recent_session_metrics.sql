INSERT INTO archive.recent_session_metrics
SELECT received_second // 3600 * 3600 AS hour_start, site, host, $1, session_id,
       count(*), count(*) FILTER (WHERE {is_pageview}), min(received_second), max(received_second)
FROM batch WHERE session_id IS NOT NULL
GROUP BY hour_start, site, host, session_id;
