INSERT INTO archive.recent_daily_visitors
WITH extracted AS (
    SELECT received_second // 86400 * 86400 AS day, site, host,
           json_extract_string(details, '$.visitor_id') AS stored
    FROM stage
), typed AS (
    SELECT *, TRY_CAST(stored AS UUID) AS parsed FROM extracted WHERE stored IS NOT NULL
)
SELECT DISTINCT day, site, host, $1,
       CASE WHEN parsed::VARCHAR = stored THEN parsed END,
       CASE WHEN parsed::VARCHAR IS DISTINCT FROM stored THEN stored END
FROM typed;
