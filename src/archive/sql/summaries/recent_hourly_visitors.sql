INSERT INTO archive.recent_hourly_visitors
SELECT DISTINCT received_second // 3600 * 3600, site, host, $1, visitor_id
FROM batch WHERE visitor_id IS NOT NULL;
