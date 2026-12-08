SELECT day, site, host, ((seq - 1) // 65536) * 65536 + 1 AS first_seq,
       $1::BIGINT AS batch_end, left(path, 16) AS prefix, length(path) <= 16 AS exact_label,
       count(*) AS pageviews,
       bool_or(visitor IS NOT NULL) AS has_visitor, bool_or(session_id IS NOT NULL) AS has_session
FROM page_prefix_events
WHERE name = 'pageview' AND path IS NOT NULL
GROUP BY ALL;
