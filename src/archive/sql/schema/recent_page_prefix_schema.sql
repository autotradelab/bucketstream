CREATE TABLE IF NOT EXISTS archive.recent_hourly_page_prefixes (
    bucket BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    first_seq BIGINT NOT NULL, batch_end BIGINT NOT NULL, prefix VARCHAR NOT NULL,
    pageviews BIGINT NOT NULL, complete_label BOOLEAN NOT NULL,
    has_visitor BOOLEAN NOT NULL, has_session BOOLEAN NOT NULL
) WITH (data_inlining_row_limit = 10);
