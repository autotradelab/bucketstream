INSERT INTO archive.recent_session_pages
WITH pageviews AS (
    SELECT received_second // 86400 * 86400 AS day, site, host, seq, path,
           json_extract_string(details, '$.session_id') AS session_id
    FROM stage
    WHERE name = 'pageview'
)
SELECT day, site, host, $1, session_id, min(seq), arg_min(path, seq), max(seq), arg_max(path, seq)
FROM pageviews WHERE session_id IS NOT NULL
GROUP BY day, site, host, session_id;
