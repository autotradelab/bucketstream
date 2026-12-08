CREATE TABLE IF NOT EXISTS archive.daily_counts (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    dimension VARCHAR NOT NULL, label VARCHAR NOT NULL, country VARCHAR,
    total BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS archive.retention_state (
    rolled_up_before BIGINT NOT NULL, revision BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS archive.daily_visits (
    day BIGINT NOT NULL, site VARCHAR NOT NULL, host VARCHAR NOT NULL,
    events BIGINT NOT NULL, unique_visitors BIGINT NOT NULL, total_visits BIGINT NOT NULL
);
