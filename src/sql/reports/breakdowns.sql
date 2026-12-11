session_pieces AS (
    SELECT host, session_id, seq AS first_seq, path AS entry, seq AS last_seq, path AS exit
    FROM pageviews
    WHERE NOT $7 AND session_id IS NOT NULL
      AND NOT coalesce(seq >= $9 AND day >= $10 AND day < $11, false)
    UNION ALL
    SELECT host, session_id, first_seq, entry, last_seq, exit
    FROM archive.recent_session_pages
    WHERE NOT $7 AND $9 IS NOT NULL AND batch_end <= $5 AND day >= $10 AND day < $11
      AND site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
),
session_pages AS (
    SELECT arg_min(entry, first_seq) AS entry, arg_max(exit, last_seq) AS exit
    FROM session_pieces GROUP BY host, session_id
),
session_dimensions AS (
    SELECT unnest(['entry_pages','exit_pages']) AS dimension, unnest([entry,exit]) AS label
    FROM session_pages
),
counts AS (
    SELECT dimension, label, country,
           count(*) FILTER (WHERE NOT coalesce(seq >= $9 AND day >= $10 AND day < $11, false) {page_count_guard}) AS total,
           {visitor_count} AS visitors
    FROM page_dimensions
    WHERE {page_labels} AND dimension <> '_referrer_coverage'
      AND (NOT $7 OR NOT coalesce(seq >= $9 AND day >= $10 AND day < $11, false))
    GROUP BY dimension, label, country
    UNION ALL
    SELECT '_referrer_coverage',
           CASE WHEN referrer_host_recorded = 'true' THEN 'recorded' ELSE 'unavailable' END,
           NULL, count(*), 0
    FROM {coverage_input}
    WHERE {coverage} AND NOT coalesce(seq >= $9 AND day >= $10 AND day < $11, false) {daily_count_guard}
    GROUP BY 2
    UNION ALL
    SELECT dimension, label, NULL, count(*), 0
    FROM session_dimensions WHERE {sessions}
    GROUP BY dimension, label
    UNION ALL
    SELECT 'events', name, NULL, count(*), 0
    FROM events WHERE {custom_events} AND {{is_custom_event}}
      AND NOT coalesce(seq >= $9 AND day >= $10 AND day < $11, false) {daily_count_guard}
    GROUP BY name
    UNION ALL
    SELECT '_referrer_total', '{{pageview_name}}', NULL, count(*), 0
    FROM {coverage_input}
    WHERE {coverage} AND NOT coalesce(seq >= $9 AND day >= $10 AND day < $11, false) {daily_count_guard}
    UNION ALL
    SELECT dimension, label, country, total, 0
    FROM archive.recent_daily_breakdowns
    WHERE $9 IS NOT NULL AND batch_end <= $5 AND day >= $10 AND day < $11
      AND site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
    UNION ALL
    SELECT CASE WHEN dimension = '{{pageviews_bucket}}' THEN '_referrer_total' ELSE dimension END,
           label, country, total, 0
    FROM archive.daily_counts
    WHERE $7 AND site = $1
      AND day >= $3 AND day < $4
      AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
    {daily_counts}
    {short_page_counts}
),
totals AS (
    SELECT dimension, label, country, sum(total)::BIGINT AS total,
           CASE WHEN {with_visitors} AND NOT $7 AND dimension NOT IN ('events', 'entry_pages', 'exit_pages')
                THEN least(sum(visitors), sum(total))::BIGINT END AS visitors
    FROM counts WHERE {section_filter}
    GROUP BY dimension, label, country
)
SELECT dimension, label, country, total, visitors
FROM totals
QUALIFY dimension = 'countries'
    OR (dimension = 'events' AND label IN (SELECT unnest($8::JSON::VARCHAR[])))
    OR row_number() OVER (PARTITION BY dimension ORDER BY total DESC, label, country) <= $6
    OR (visitors > 0 AND row_number() OVER (PARTITION BY dimension ORDER BY visitors DESC, label, country) <= $6)
ORDER BY dimension, total DESC, label, country;
