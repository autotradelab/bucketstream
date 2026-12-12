path_rows AS NOT MATERIALIZED (
    SELECT seq, path,
           ($11 OR NOT coalesce(seq >= $6 AND bucket >= $7 AND bucket < $8, false))
             AND coalesce(typed_attributes.session_id, json_extract_string(details, '$.session_id')::UBIGINT) IS NOT NULL AS session_edge
    FROM events
    WHERE {is_pageview} AND path IS NOT NULL AND seq >= $9 AND seq <= $10
)
SELECT seq, CASE WHEN session_edge THEN path END,
       CASE WHEN p.prefix IS NOT NULL AND short.label IS NULL THEN path END
FROM path_rows LEFT JOIN report_page_prefixes p ON p.prefix = left(path, 16)
LEFT JOIN report_short_page_totals short ON short.label = path
WHERE session_edge OR (p.prefix IS NOT NULL AND short.label IS NULL);
