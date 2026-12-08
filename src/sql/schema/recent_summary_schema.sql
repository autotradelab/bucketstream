CREATE TABLE IF NOT EXISTS archive.recent_daily_counts (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    batch_end BIGINT NOT NULL, events BIGINT NOT NULL, pageviews BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_daily_state (
    first_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_session_state (
    first_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_session_metrics (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    session_id VARCHAR NOT NULL, events BIGINT NOT NULL, views BIGINT NOT NULL,
    first_second BIGINT NOT NULL, last_second BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_summary_progress (
    last_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_visitor_state (
    first_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_daily_visitors (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    visitor_id UUID, legacy_id VARCHAR
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_visitor_progress (
    last_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
