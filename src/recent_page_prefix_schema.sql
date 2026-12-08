CREATE TABLE IF NOT EXISTS archive.recent_daily_page_prefixes (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    first_seq BIGINT NOT NULL, batch_end BIGINT NOT NULL, prefix VARCHAR NOT NULL,
    pageviews BIGINT NOT NULL, complete_label BOOLEAN NOT NULL,
    has_visitor BOOLEAN NOT NULL, has_session BOOLEAN NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_page_prefix_progress (
    first_seq BIGINT NOT NULL, last_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
