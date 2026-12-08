CREATE TABLE IF NOT EXISTS archive.recent_daily_report_counts (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    name VARCHAR NOT NULL, batch_end BIGINT NOT NULL, first_seq BIGINT NOT NULL,
    last_seq BIGINT NOT NULL, first_detail_seq BIGINT, last_detail_seq BIGINT,
    total BIGINT NOT NULL, recorded BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_report_scope_progress (
    first_seq BIGINT NOT NULL, last_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
