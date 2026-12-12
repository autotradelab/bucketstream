decoded_pageviews AS NOT MATERIALIZED (
    SELECT seq, site, host, bucket, {input_paths}, visitor, typed_attributes, CASE WHEN typed_attributes IS NULL THEN json_extract_string(details, [
        '$.session_id', '$.channel', '$.source', '$.campaign',
        '$.country', '$.region', '$.city', '$.browser', '$.operating_system', '$.device',
        '$.campaign_source', '$.campaign_medium', '$.campaign_content', '$.campaign_term',
        '$.referrer_host', '$.referrer_host_recorded'
    ]) END AS meta
    FROM {source} WHERE {{is_pageview}} {guard}
), pageviews AS MATERIALIZED (
    SELECT seq, site, host, bucket, {output_paths},
           coalesce(typed_attributes.session_id, meta[1]::UBIGINT) AS session_id,
           visitor AS visitor_id,
           coalesce(typed_attributes.channel, meta[2]) AS channel,
           coalesce(typed_attributes.source, meta[3]) AS source,
           coalesce(typed_attributes.campaign, meta[4]) AS campaign,
           coalesce(typed_attributes.country, meta[5]) AS country_name,
           coalesce(typed_attributes.region, meta[6]) AS region,
           coalesce(typed_attributes.city, meta[7]) AS city,
           coalesce(typed_attributes.browser, meta[8]) AS browser,
           coalesce(typed_attributes.operating_system, meta[9]) AS operating_system,
           coalesce(typed_attributes.device, meta[10]) AS device,
           coalesce(typed_attributes.campaign_source, meta[11]) AS campaign_source,
           coalesce(typed_attributes.campaign_medium, meta[12]) AS campaign_medium,
           coalesce(typed_attributes.campaign_content, meta[13]) AS campaign_content,
           coalesce(typed_attributes.campaign_term, meta[14]) AS campaign_term,
           coalesce(typed_attributes.referrer_host, meta[15]) AS referrer_host,
           coalesce(typed_attributes.referrer_host_recorded, meta[16]) AS referrer_host_recorded
    FROM decoded_pageviews
),
