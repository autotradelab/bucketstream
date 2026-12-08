tokens AS (
    SELECT step.kind = 'page' AS is_page, step.value AS label, idx - 1 AS token
    FROM unnest($6::JSON::STRUCT(kind VARCHAR, value VARCHAR)[]) WITH ORDINALITY AS t(step, idx)
), bounded AS (
    SELECT host, seq, CASE WHEN typed_attributes IS NOT NULL THEN typed_attributes.session_id
                          ELSE json_extract_string(details, '$.session_id') END AS session_id, token
    FROM {source} JOIN tokens ON ({{is_pageview}}) = is_page
        AND CASE WHEN {{is_pageview}} THEN path ELSE name END = label
    WHERE session_id IS NOT NULL
    LIMIT $7
)
SELECT host, session_id, token, count(*) OVER () AS matched FROM bounded
QUALIFY matched < $7 OR row_number() OVER () = 1
ORDER BY host, session_id, seq
