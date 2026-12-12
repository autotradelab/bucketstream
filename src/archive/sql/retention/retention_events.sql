INSERT INTO archive.daily_counts (day, site, host, dimension, label, country, total)
WITH events AS MATERIALIZED (
    SELECT *, $1 AS bucket FROM archive.events
    WHERE received_second >= $1 AND received_second < $2
),
