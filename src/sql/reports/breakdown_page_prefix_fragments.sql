prefix_inputs AS NOT MATERIALIZED (
    SELECT left(path, 16) AS prefix, length(path) <= 16 AS complete_label,
           CASE WHEN coalesce(seq >= $6 AND bucket >= $7 AND bucket < $8, false) THEN 0 ELSE 1 END AS total,
           $9 AND visitor IS NOT NULL AS has_visitor,
           ($12 OR NOT coalesce(seq >= $6 AND bucket >= $7 AND bucket < $8, false))
             AND coalesce(typed_attributes.session_id, json_extract_string(details, '$.session_id')::UBIGINT) IS NOT NULL AS has_session_edge
    FROM events
    WHERE {is_pageview} AND path IS NOT NULL AND seq >= $10 AND seq <= $11
      AND NOT coalesce(seq >= $13 AND bucket >= $7 AND bucket < $8, false)
)
SELECT $10, prefix, sum(total)::BIGINT, count(*), bool_and(complete_label),
       bool_or(has_visitor), bool_or(has_session_edge)
FROM prefix_inputs GROUP BY prefix;
