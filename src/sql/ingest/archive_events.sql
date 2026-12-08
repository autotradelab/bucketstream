INSERT INTO archive.events BY NAME
WITH decoded AS (
    SELECT *, json_extract_string(details, [
        '$.visitor_id', '$.session_id', '$.channel', '$.source',
        '$.campaign', '$.country', '$.region', '$.city',
        '$.browser', '$.operating_system', '$.device', '$.campaign_source',
        '$.campaign_medium', '$.campaign_content', '$.campaign_term', '$.referrer_host',
        '$.referrer_host_recorded'
    ]) AS meta
    FROM stage
), identities AS (
    SELECT *, TRY_CAST(meta[1] AS UUID) AS visitor, TRY_CAST(meta[2] AS UBIGINT) AS session
    FROM decoded
)
SELECT seq, CAST(event_id AS UUID) AS event_id, site, host, name, path,
       received_second, true AS typed_event,
       CASE WHEN visitor::VARCHAR = meta[1] THEN visitor END AS visitor_id,
       CASE WHEN visitor::VARCHAR IS DISTINCT FROM meta[1] THEN meta[1] END AS legacy_visitor_id,
       CASE WHEN session::VARCHAR = meta[2] THEN session END AS session_id,
       CASE WHEN session::VARCHAR IS DISTINCT FROM meta[2] THEN meta[2] END AS legacy_session_id,
       meta[3] AS channel, meta[4] AS source, meta[5] AS campaign, meta[6] AS country,
       meta[7] AS region, meta[8] AS city, meta[9] AS browser, meta[10] AS operating_system,
       meta[11] AS device, meta[12] AS campaign_source, meta[13] AS campaign_medium, meta[14] AS campaign_content,
       meta[15] AS campaign_term, meta[16] AS referrer_host, meta[17] AS referrer_host_recorded
FROM identities;
