INSERT INTO archive.recent_hourly_counts
SELECT received_second // 3600 * 3600 AS hour_start, site, host,
       $1, count(*), count(*) FILTER (WHERE {is_pageview}), min(seq), max(seq),
       min(seq) FILTER (WHERE visitor_id IS NOT NULL), max(seq) FILTER (WHERE visitor_id IS NOT NULL)
FROM batch
GROUP BY hour_start, site, host;
