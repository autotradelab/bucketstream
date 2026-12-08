WITH events AS NOT MATERIALIZED (
    SELECT seq, site, host, received_second // 86400 * 86400 AS day, path, name, details,
           coalesce(visitor_id::VARCHAR, legacy_visitor_id, json_extract_string(details, '$.visitor_id')) AS visitor,
           CASE WHEN typed_event THEN struct_pack(session_id := coalesce(session_id::VARCHAR, legacy_session_id),
               channel := channel, source := source, campaign := campaign,
               country := country, region := region, city := city,
               browser := browser, operating_system := operating_system, device := device,
               campaign_source := campaign_source, campaign_medium := campaign_medium, campaign_content := campaign_content,
               campaign_term := campaign_term, referrer_host := referrer_host, referrer_host_recorded := referrer_host_recorded) END AS typed_attributes
    FROM archive.events
    WHERE site = $1
      AND received_second >= $3 AND received_second < $4 AND seq <= $5 /* archive_filter */
      AND host IN (SELECT unnest($2::JSON::VARCHAR[]))
    UNION ALL
    SELECT seq, $1, host, NULL::BIGINT, path, name, details,
           json_extract_string(details, '$.visitor_id'), NULL FROM report_tail
),
