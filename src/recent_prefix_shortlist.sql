INSERT INTO archive.recent_daily_prefix_shortlist
SELECT day, site, host, first_seq, batch_end, prefix, pageviews, has_visitor, has_session
FROM page_prefix_batch WHERE exact_label
UNION ALL
SELECT day, site, host, first_seq, batch_end, NULL,
       max(pageviews), bool_or(has_visitor), bool_or(has_session)
FROM page_prefix_batch WHERE NOT exact_label
GROUP BY day, site, host, first_seq, batch_end;
