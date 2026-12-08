CREATE TABLE IF NOT EXISTS archive.recent_breakdown_state (
    first_seq BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_daily_breakdowns (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    dimension VARCHAR NOT NULL, label VARCHAR NOT NULL, country VARCHAR, total BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_session_pages (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    session_id VARCHAR NOT NULL, first_seq BIGINT NOT NULL, entry VARCHAR NOT NULL,
    last_seq BIGINT NOT NULL, exit VARCHAR NOT NULL
) WITH (data_inlining_row_limit = 10);
