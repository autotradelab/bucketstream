WITH sessions AS (
    SELECT sum(events) AS events, sum(views) AS views, max(last_second) - min(first_second) AS duration
    FROM report_sessions GROUP BY host, session
)
SELECT count(*) AS visits, coalesce(sum(views), 0)::BIGINT AS views,
       count(*) FILTER (WHERE events = 1 AND views = 1) AS bounces,
       coalesce(sum(duration), 0)::DOUBLE AS duration
FROM sessions
