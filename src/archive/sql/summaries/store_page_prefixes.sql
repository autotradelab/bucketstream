INSERT INTO archive.recent_hourly_page_prefixes
SELECT bucket, site, host, first_seq, batch_end, prefix, sum(pageviews)::BIGINT,
       bool_and(exact_label), bool_or(has_visitor), bool_or(has_session)
FROM page_prefix_batch
GROUP BY bucket, site, host, first_seq, batch_end, prefix;
