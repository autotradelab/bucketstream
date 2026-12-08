INSERT INTO archive.recent_daily_counts
SELECT received_second // 86400 * 86400 AS day, site, host,
       $1, count(*), count(*) FILTER (WHERE name = 'pageview')
FROM stage
GROUP BY day, site, host;
