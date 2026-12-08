counts AS (
    SELECT site, host, dimension, label, country, count(*) AS total
    FROM page_dimensions WHERE label IS NOT NULL
    GROUP BY site, host, dimension, label, country
    UNION ALL
    SELECT site, host, CASE WHEN name = 'pageview' THEN 'pageviews' ELSE 'events' END,
           name, NULL, count(*)
    FROM events
    GROUP BY site, host, name
)
SELECT $1, site, host, dimension, label, country, total FROM counts;
