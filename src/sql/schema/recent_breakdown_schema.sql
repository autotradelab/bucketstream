CREATE TABLE IF NOT EXISTS archive.recent_hourly_breakdowns (
    bucket BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    dimension VARCHAR NOT NULL, label VARCHAR NOT NULL, country VARCHAR, total BIGINT NOT NULL
) WITH (data_inlining_row_limit = 10);
CREATE TABLE IF NOT EXISTS archive.recent_session_pages (
    bucket BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL, batch_end BIGINT NOT NULL,
    session_id UBIGINT NOT NULL, first_seq BIGINT NOT NULL, entry VARCHAR NOT NULL,
    last_seq BIGINT NOT NULL, exit VARCHAR NOT NULL
) WITH (data_inlining_row_limit = 10);
