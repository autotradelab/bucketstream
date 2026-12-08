CREATE TEMP TABLE report_visits AS
WITH archived AS NOT MATERIALIZED (
    SELECT host, received_second, seq, name, visitor_id, legacy_visitor_id, details, typed_event, session_id, legacy_session_id
    FROM archive.events
    WHERE site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
      AND received_second >= $3 AND received_second < $4 AND seq <= $5
),
-- Separate file-prunable ranges keep JSON out of fully summarized, typed files.
-- The two date edges can meet when the request contains no whole UTC day.
raw_events AS (
    SELECT *, true AS needs_session FROM archived WHERE $6 IS NULL OR seq < $6
    UNION ALL
    SELECT *, true FROM archived WHERE seq >= $6 AND received_second < $7
    UNION ALL
    SELECT *, true FROM archived WHERE seq >= $6 AND received_second >= greatest($7, $8)
    UNION ALL
    SELECT *, false FROM archived WHERE seq >= $6 AND received_second >= $7 AND received_second < $8
                                    AND visitor_id IS NULL AND ($9 IS NULL OR seq < $9)
),
identities AS (
    SELECT host, received_second, name, visitor_id::VARCHAR AS visitor, NULL::VARCHAR AS session
    FROM archived WHERE seq >= $6 AND received_second >= $7 AND received_second < $8
                    AND visitor_id IS NOT NULL AND ($9 IS NULL OR seq < $9)
    UNION ALL
    SELECT host, received_second, name,
           coalesce(visitor_id::VARCHAR, legacy_visitor_id, json_extract_string(details, '$.visitor_id')),
           CASE WHEN needs_session THEN
               CASE WHEN typed_event THEN coalesce(session_id::VARCHAR, legacy_session_id)
                    ELSE json_extract_string(details, '$.session_id') END
           END
    FROM raw_events
    UNION ALL
    SELECT host, day, NULL::VARCHAR, coalesce(visitor_id::VARCHAR, legacy_id), NULL::VARCHAR
    FROM archive.recent_daily_visitors
    WHERE $9 IS NOT NULL AND day >= $7 AND day < $8 AND batch_end <= $5
      AND site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
    UNION ALL
    SELECT host, received_second, name, json_extract_string(details, '$.visitor_id'),
           json_extract_string(details, '$.session_id')
    FROM stats_tail
)
SELECT host, received_second, received_second // 86400 * 86400 AS day,
       name = 'pageview' AS pageview, visitor, session
FROM identities WHERE visitor IS NOT NULL OR session IS NOT NULL;
