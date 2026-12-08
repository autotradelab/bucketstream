CREATE TABLE IF NOT EXISTS archive.recent_daily_prefix_shortlist (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    first_seq BIGINT NOT NULL, batch_end BIGINT NOT NULL, prefix VARCHAR,
    pageviews BIGINT NOT NULL, has_visitor BOOLEAN NOT NULL, has_session BOOLEAN NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_prefix_shortlist_progress (
    first_seq BIGINT NOT NULL, last_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
