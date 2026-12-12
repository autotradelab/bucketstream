WITH rolled_counts AS (
    SELECT day, host, sum(total)::BIGINT AS events,
           coalesce(sum(total) FILTER (WHERE dimension = '{pageviews_bucket}'), 0)::BIGINT AS pageviews
    FROM archive.daily_counts
    WHERE $7 AND site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
      AND day >= $3 AND day < $4 AND dimension IN ('{pageviews_bucket}', '{custom_events_bucket}')
    GROUP BY day, host
), rolled_visits AS (
    SELECT day, host, max(events) AS events, max(unique_visitors) AS unique_visitors,
           max(total_visits) AS total_visits
    FROM archive.daily_visits
    WHERE $7 AND site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
      AND day >= $3 AND day < $4
    GROUP BY day, host
    HAVING count(*) = 1
)
SELECT (received_second // CAST($6 AS BIGINT)) * CAST($6 AS BIGINT) AS bucket,
       host, count(*) AS events, count(*) FILTER (WHERE {is_pageview}) AS pageviews,
       false AS rolled_up, NULL AS unique_visitors, NULL AS total_visits
FROM archive.events
WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
  AND {partition_range}
  AND received_second >= $3 AND received_second < $4 AND seq <= $5
  AND NOT ($8 IS NOT NULL AND seq >= $8
      AND received_second >= $9 AND received_second < $10)
GROUP BY 1, 2
UNION ALL
SELECT hour_start // $6 * $6, host, sum(events)::BIGINT, sum(pageviews)::BIGINT, false, NULL, NULL
FROM archive.recent_hourly_counts
WHERE $8 IS NOT NULL AND hour_start >= $9 AND hour_start < $10 AND batch_end <= $5
  AND site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
GROUP BY 1, 2
UNION ALL
SELECT c.day, c.host, c.events, c.pageviews, true, v.unique_visitors, v.total_visits
FROM rolled_counts c
LEFT JOIN rolled_visits v ON c.day = v.day AND c.host = v.host AND c.events = v.events
