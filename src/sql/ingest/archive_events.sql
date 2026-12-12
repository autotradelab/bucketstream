CREATE TEMP TABLE batch AS
WITH decoded AS (
    SELECT *, json_extract_string(details, [
        '$.visitor_id', '$.session_id', '$.channel', '$.source',
        '$.campaign', '$.country', '$.region', '$.city',
        '$.browser', '$.operating_system', '$.device', '$.campaign_source',
        '$.campaign_medium', '$.campaign_content', '$.campaign_term', '$.referrer_host',
        '$.referrer_host_recorded'
    ]) AS meta
    FROM stage
)
SELECT seq, CAST(event_id AS UUID) AS event_id, site, host, name, path,
       received_second, DATE '1970-01-01' + CAST(floor(received_second / 86400) AS INTEGER) AS received_day,
       meta[1]::UUID AS visitor_id, meta[2]::UBIGINT AS session_id,
       meta[3] AS channel, meta[4] AS source, meta[5] AS campaign, meta[6] AS country,
       meta[7] AS region, meta[8] AS city, meta[9] AS browser, meta[10] AS operating_system,
       meta[11] AS device, meta[12] AS campaign_source, meta[13] AS campaign_medium, meta[14] AS campaign_content,
       meta[15] AS campaign_term, meta[16] AS referrer_host, meta[17] AS referrer_host_recorded
FROM decoded;
