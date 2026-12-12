counts AS (
    SELECT bucket, site, host, dimension, label, country, count(*) AS total
    FROM page_dimensions
    GROUP BY bucket, site, host, dimension, label, country
    UNION ALL
    SELECT bucket, site, host, CASE WHEN {is_pageview} THEN '_referrer_total' ELSE 'events' END,
           name, NULL, count(*)
    FROM events GROUP BY bucket, site, host, name
)
SELECT bucket, site, host, $1, dimension, label, country, total FROM counts;
