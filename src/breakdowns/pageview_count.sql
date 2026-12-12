SELECT (
    (SELECT coalesce(sum(pageviews), 0) FROM archive.recent_hourly_counts
     WHERE $6 IS NOT NULL AND batch_end <= $5 AND hour_start >= $7 AND hour_start < $8
       AND site = $1 AND host IN (SELECT unnest($2::VARCHAR[])))
    + (SELECT count(*) FROM archive.events
       WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
         AND {partition_range} AND received_second >= $3 AND received_second < $4 AND seq <= $5 AND {is_pageview}
         AND NOT coalesce(seq >= $6 AND received_second >= $7 AND received_second < $8, false))
    + (SELECT count(*) FROM report_tail WHERE {is_pageview})
)::BIGINT;
