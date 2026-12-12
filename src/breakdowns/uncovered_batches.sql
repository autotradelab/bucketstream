SELECT DISTINCT (seq - 1) // $6 AS batch FROM archive.events
WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
  AND {{partition_range}} AND received_second >= $3 AND received_second < $4 AND seq <= $5
  AND {{is_pageview}}
  AND NOT coalesce(seq >= $7 AND received_second >= $8 AND received_second < $9, false)
  {sequence_guard}
UNION
SELECT DISTINCT (seq - 1) // $6 FROM report_tail WHERE {{is_pageview}}
ORDER BY 1
