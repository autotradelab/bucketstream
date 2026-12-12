INSERT INTO archive.recent_session_pages
SELECT received_second // 3600 * 3600 AS bucket, site, host, $1, session_id,
       min(seq), arg_min(path, seq), max(seq), arg_max(path, seq)
FROM batch WHERE {is_pageview} AND session_id IS NOT NULL
GROUP BY bucket, site, host, session_id;
