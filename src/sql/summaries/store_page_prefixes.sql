INSERT INTO archive.recent_daily_page_prefixes
SELECT day, site, host, first_seq, batch_end, prefix, sum(pageviews)::BIGINT,
       bool_and(exact_label), bool_or(has_visitor), bool_or(has_session)
FROM page_prefix_batch
GROUP BY day, site, host, first_seq, batch_end, prefix;
