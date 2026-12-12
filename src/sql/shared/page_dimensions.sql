page_dimensions AS (
    SELECT seq, site, host, bucket, attribute[1] AS dimension, attribute[2] AS label,
           attribute[3] AS country, visitor_id AS visitor
    FROM (
        SELECT seq, site, host, bucket, visitor_id, unnest(list_filter(list_zip(
            ['pages','channels','sources','campaigns','countries','regions','cities',
             'browsers','operating_systems','devices','campaign_sources','campaign_media',
             'campaign_content','campaign_terms','referrers','_referrer_coverage'],
            [{dimension_path},channel,source,campaign,country_name,region,city,browser,operating_system,device,
             campaign_source,campaign_medium,campaign_content,campaign_term,referrer_host,
             CASE WHEN referrer_host_recorded = 'true' THEN 'recorded' ELSE 'unavailable' END],
            [NULL,NULL,NULL,NULL,country_name,country_name,country_name,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL]
        ), lambda item: item[2] IS NOT NULL)) AS attribute
        FROM pageviews
    )
),
