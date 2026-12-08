WITH prefix_inputs AS NOT MATERIALIZED (
    SELECT prefix, total, labels, complete_label, has_visitor FROM report_page_prefix_fragments
    UNION ALL
    SELECT left(label, 16), total, 1, length(label) <= 16, false
    FROM archive.recent_daily_breakdowns
    WHERE dimension = 'pages' AND $8 IS NOT NULL AND batch_end <= $5
      AND day >= $9 AND day < $10 AND site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
    UNION ALL
    SELECT left(label, 16), total, 1, length(label) <= 16, false
    FROM archive.daily_counts
    WHERE dimension = 'pages' AND $7 AND day >= $3 AND day < $4
      AND site = $1 AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
),
prefix_totals AS MATERIALIZED (
    SELECT prefix, sum(total) AS upper_bound, sum(labels) = 1 OR bool_and(complete_label) AS one_label,
           bool_or(has_visitor) AS has_visitor
    FROM prefix_inputs GROUP BY prefix
),
cutoff AS (
    SELECT prefix, upper_bound FROM prefix_totals WHERE one_label
    ORDER BY upper_bound DESC, prefix LIMIT 1 OFFSET ($6 - 1)
)
SELECT p.prefix
FROM prefix_totals p LEFT JOIN cutoff c ON true
WHERE p.has_visitor OR c.prefix IS NULL OR p.upper_bound > c.upper_bound
   OR (p.upper_bound = c.upper_bound AND p.prefix <= c.prefix);
