SELECT (
    (SELECT coalesce(sum(total), 0) FROM archive.recent_daily_breakdowns
     WHERE $6 IS NOT NULL AND batch_end <= $5 AND day >= $7 AND day < $8
       AND site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
       AND dimension = '_referrer_total')
    + (SELECT count(*) FROM archive.events
       WHERE site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
         AND received_second >= $3 AND received_second < $4 AND seq <= $5 AND name = 'pageview'
         AND NOT coalesce(seq >= $6 AND received_second >= $7 AND received_second < $8, false))
    + (SELECT count(*) FROM report_tail WHERE name = 'pageview')
)::BIGINT;
