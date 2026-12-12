CREATE OR REPLACE TEMP TABLE report_sessions AS
WITH pieces AS (
    SELECT day, host, session, count(*) AS events, count(*) FILTER (WHERE pageview) AS views,
           min(received_second) AS first_second, max(received_second) AS last_second
    FROM report_visits WHERE session IS NOT NULL GROUP BY day, host, session
    UNION ALL
    SELECT hour_start // 86400 * 86400, host, session_id, events, views, first_second, last_second
    FROM archive.recent_session_metrics
    WHERE $1 IS NOT NULL AND batch_end <= $2 AND hour_start >= $3 AND hour_start < $4
      AND site = $5 AND host IN (SELECT unnest($6::VARCHAR[]))
)
SELECT day, host, session, sum(events)::BIGINT AS events, sum(views)::BIGINT AS views,
       min(first_second) AS first_second, max(last_second) AS last_second
FROM pieces GROUP BY day, host, session
