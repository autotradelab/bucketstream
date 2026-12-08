counts AS (
    SELECT day, site, host, dimension, label, country, count(*) AS total
    FROM page_dimensions
    GROUP BY day, site, host, dimension, label, country
    UNION ALL
    SELECT day, site, host, CASE WHEN name = 'pageview' THEN '_referrer_total' ELSE 'events' END,
           name, NULL, count(*)
    FROM events GROUP BY day, site, host, name
)
SELECT day, site, host, $1, dimension, label, country, total FROM counts;
