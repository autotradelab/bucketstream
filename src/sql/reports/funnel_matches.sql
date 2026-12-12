WITH tokens AS (
    SELECT step.kind = 'page' AS is_page, step.value AS label, idx - 1 AS token
    FROM unnest($6::JSON::STRUCT(kind VARCHAR, value VARCHAR)[]) WITH ORDINALITY AS t(step, idx)
), events AS (
    SELECT host, seq, session_id, name, {archive_path} AS path
    FROM archive.events
    WHERE site = $1 AND host IN (SELECT unnest($2::VARCHAR[]))
      AND {{partition_range}}
      AND received_second >= $3 AND received_second < $4 AND seq <= $5
      AND session_id IS NOT NULL
    UNION ALL
    SELECT host, seq, json_extract_string(details, '$.session_id')::UBIGINT, name, path
    FROM report_tail
), bounded AS (
    SELECT host, seq, session_id, token
    FROM events {path_join} JOIN tokens ON ({{is_pageview}}) = is_page
        AND CASE WHEN {{is_pageview}} THEN {page_path} ELSE name END = label
    WHERE session_id IS NOT NULL
    LIMIT $7
)
SELECT host, session_id, token, count(*) OVER () AS matched FROM bounded
QUALIFY matched < $7 OR row_number() OVER () = 1
ORDER BY host, session_id, seq
