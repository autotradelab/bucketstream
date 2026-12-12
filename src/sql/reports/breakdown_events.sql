WITH events AS NOT MATERIALIZED (
    SELECT seq, site, host, received_second // 3600 * 3600 AS bucket, path, name, NULL::VARCHAR AS details,
           visitor_id AS visitor,
           struct_pack(session_id := session_id,
               channel := channel, source := source, campaign := campaign,
               country := country, region := region, city := city,
               browser := browser, operating_system := operating_system, device := device,
               campaign_source := campaign_source, campaign_medium := campaign_medium, campaign_content := campaign_content,
               campaign_term := campaign_term, referrer_host := referrer_host, referrer_host_recorded := referrer_host_recorded) AS typed_attributes
    FROM {archive_source}
    WHERE site = $1
      AND {{partition_range}} AND received_second >= $3 AND received_second < $4 AND seq <= $5 {archive_filter}
      AND host IN (SELECT unnest($2::VARCHAR[]))
    UNION ALL
    SELECT seq, $1, host, NULL::BIGINT, path, name, details,
           json_extract_string(details, '$.visitor_id')::UUID, NULL FROM report_tail
),
