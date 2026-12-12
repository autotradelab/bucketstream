SELECT (
    SELECT count(*) FROM archive.events
    WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
      AND {{partition_range}} AND received_second >= $3 AND received_second < $4 AND seq <= $5
      AND {{is_pageview}} AND {filter}
      AND NOT (seq >= $6 AND received_second >= $7 AND received_second < $8)
) + (SELECT count(*) FROM report_tail WHERE {{is_pageview}})
