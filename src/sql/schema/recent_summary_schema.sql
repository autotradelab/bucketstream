CREATE TABLE IF NOT EXISTS archive.recent_hourly_counts (
    hour_start BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    batch_end BIGINT NOT NULL, events BIGINT NOT NULL, pageviews BIGINT NOT NULL,
    first_seq BIGINT NOT NULL, last_seq BIGINT NOT NULL,
    first_visitor_seq BIGINT, last_visitor_seq BIGINT
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_hourly_state (
    first_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_session_metrics (
    hour_start BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    session_id UBIGINT NOT NULL, events BIGINT NOT NULL, views BIGINT NOT NULL,
    first_second BIGINT NOT NULL, last_second BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_hourly_visitors (
    hour_start BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    visitor_id UUID NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.visitor_sketches (
    hour_start BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    batch_end BIGINT NOT NULL, slot USMALLINT NOT NULL, rank UTINYINT NOT NULL
) WITH (data_inlining_row_limit = 10);
