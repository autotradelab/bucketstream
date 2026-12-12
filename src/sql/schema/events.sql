CREATE TABLE archive.events (
    seq BIGINT NOT NULL, event_id UUID NOT NULL, site VARCHAR NOT NULL,
    host VARCHAR NOT NULL, name VARCHAR NOT NULL, path VARCHAR NOT NULL,
    received_second BIGINT NOT NULL, received_day DATE NOT NULL,
    visitor_id UUID, session_id UBIGINT,
    channel VARCHAR, source VARCHAR, campaign VARCHAR,
    country VARCHAR, region VARCHAR, city VARCHAR,
    browser VARCHAR, operating_system VARCHAR, device VARCHAR,
    campaign_source VARCHAR, campaign_medium VARCHAR, campaign_content VARCHAR,
    campaign_term VARCHAR, referrer_host VARCHAR, referrer_host_recorded VARCHAR
) WITH (data_inlining_row_limit = 0);
ALTER TABLE archive.events SET PARTITIONED BY (year(received_day), month(received_day));
ALTER TABLE archive.events SET SORTED BY (site, received_day, name, host, received_second);
