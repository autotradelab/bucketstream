CREATE OR REPLACE TEMP TABLE report_visits AS
WITH identities AS (
    -- Read only unsummarized batches and the two partial hour edges.
    SELECT host, received_second, name, visitor_id AS visitor, session_id AS session
    FROM archive.events
    WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
      AND {partition_range}
      AND received_second >= $3 AND received_second < $4 AND seq <= $5
      AND ($6 IS NULL OR seq < $6 OR received_second < $7 OR received_second >= $8)
    UNION ALL
    SELECT host, hour_start, NULL, visitor_id, NULL
    FROM archive.recent_hourly_visitors
    WHERE NOT $9 AND $6 IS NOT NULL AND hour_start >= $7 AND hour_start < $8 AND batch_end <= $5
      AND site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
    UNION ALL
    SELECT host, received_second, name,
           json_extract_string(details, '$.visitor_id')::UUID,
           json_extract_string(details, '$.session_id')::UBIGINT
    FROM report_tail
)
SELECT host, received_second, received_second // 86400 * 86400 AS day,
       {is_pageview} AS pageview, visitor, session
FROM identities WHERE visitor IS NOT NULL OR session IS NOT NULL;
