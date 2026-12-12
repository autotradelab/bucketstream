INSERT INTO archive.recent_hourly_breakdowns
WITH events AS (
    SELECT *, received_second // 3600 * 3600 AS bucket FROM batch
),
