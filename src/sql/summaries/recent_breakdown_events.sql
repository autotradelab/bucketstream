INSERT INTO archive.recent_daily_breakdowns
WITH events AS (
    SELECT seq, site, host, received_second // 86400 * 86400 AS day, path, name, details,
           NULL::VARCHAR AS visitor,
           NULL::STRUCT(
               session_id VARCHAR, channel VARCHAR, source VARCHAR, campaign VARCHAR,
               country VARCHAR, region VARCHAR, city VARCHAR, browser VARCHAR,
               operating_system VARCHAR, device VARCHAR, campaign_source VARCHAR,
               campaign_medium VARCHAR, campaign_content VARCHAR, campaign_term VARCHAR,
               referrer_host VARCHAR, referrer_host_recorded VARCHAR
           ) AS typed_attributes
    FROM stage
),
