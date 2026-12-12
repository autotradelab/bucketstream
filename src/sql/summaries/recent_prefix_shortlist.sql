INSERT INTO archive.recent_hourly_prefix_shortlist
SELECT bucket, site, host, first_seq, batch_end, prefix, pageviews, has_visitor, has_session
FROM page_prefix_batch WHERE exact_label
UNION ALL
SELECT bucket, site, host, first_seq, batch_end, NULL,
       max(pageviews), bool_or(has_visitor), bool_or(has_session)
FROM page_prefix_batch WHERE NOT exact_label
GROUP BY bucket, site, host, first_seq, batch_end;
