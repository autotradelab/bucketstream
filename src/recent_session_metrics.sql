INSERT INTO archive.recent_session_metrics
WITH identified AS (
    SELECT received_second // 86400 * 86400 AS day, site, host, received_second, name,
           json_extract_string(details, '$.session_id') AS session_id
    FROM stage
)
SELECT day, site, host, $1, session_id, count(*), count(*) FILTER (WHERE name = 'pageview'),
       min(received_second), max(received_second)
FROM identified WHERE session_id IS NOT NULL
GROUP BY day, site, host, session_id;
