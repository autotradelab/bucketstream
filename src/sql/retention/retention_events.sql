INSERT INTO archive.daily_counts (day, site, host, dimension, label, country, total)
WITH events AS MATERIALIZED (
    SELECT seq, site, host, received_second // 86400 * 86400 AS day, path, name, details, NULL::VARCHAR AS visitor,
           CASE WHEN typed_event THEN struct_pack(session_id := coalesce(session_id::VARCHAR, legacy_session_id),
               channel := channel, source := source, campaign := campaign,
               country := country, region := region, city := city,
               browser := browser, operating_system := operating_system, device := device,
               campaign_source := campaign_source, campaign_medium := campaign_medium, campaign_content := campaign_content,
               campaign_term := campaign_term, referrer_host := referrer_host, referrer_host_recorded := referrer_host_recorded) END AS typed_attributes
    FROM archive.events
    WHERE received_second >= $1 AND received_second < $2
),
