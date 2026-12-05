-- Mapped time-series tables for the Timescale / PostgreSQL driver tests. Values are formulas of time,
-- so the tests can compute what they expect. 2026-12-01T00:00:00Z = 1796083200 s.
CREATE EXTENSION IF NOT EXISTS timescaledb;
CREATE SCHEMA plant;

-- Narrow hypertable: timestamptz, text tags, a quality column (192 Good, 0 on every 50th minute).
CREATE TABLE plant.readings (time TIMESTAMPTZ NOT NULL, tag TEXT NOT NULL, value DOUBLE PRECISION, quality INTEGER);
SELECT create_hypertable('plant.readings', 'time', chunk_time_interval => INTERVAL '1 day');
CREATE INDEX ON plant.readings (tag, time DESC);
INSERT INTO plant.readings (time, tag, value, quality)
SELECT to_timestamp(m * 60), tag,
       CASE tag WHEN 'pump1.pressure' THEN (m % 100) / 10.0 WHEN 'pump1.temp' THEN 20 + m % 10 ELSE m % 50 + 0.5 END,
       CASE WHEN m % 50 = 0 THEN 0 ELSE 192 END
FROM generate_series(1796083200 / 60, (1796083200 + 2 * 86400) / 60 - 1) m,
     unnest(ARRAY['pump1.pressure', 'pump1.temp', 'tank.level']) tag;

-- A continuous aggregate, mapped as its own narrow source (time = bucket, value = avg_value).
CREATE MATERIALIZED VIEW plant.readings_1h WITH (timescaledb.continuous) AS
SELECT time_bucket(INTERVAL '1 hour', time) AS bucket, tag, avg(value) AS avg_value, max(value) AS max_value
FROM plant.readings GROUP BY 1, 2 WITH DATA;

-- Plain table: timestamp without time zone in Asia/Jakarta (UTC+7), integer ids named by a tag table,
-- numeric values, no quality column.
CREATE TABLE plant.tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL, unit TEXT);
INSERT INTO plant.tags VALUES (1, 'Line A/Flow', 'm3/h'), (2, 'Line A/Running', NULL), (3, 'Line B/Idle', NULL);
CREATE TABLE plant.samples (ts TIMESTAMP NOT NULL, tag_id INTEGER NOT NULL, value NUMERIC(10, 3));
CREATE INDEX ON plant.samples (tag_id, ts);
INSERT INTO plant.samples (ts, tag_id, value)
SELECT to_timestamp(m * 60) AT TIME ZONE 'Asia/Jakarta', 1, (m % 60) / 4.0
FROM generate_series(1796083200 / 60, (1796083200 + 86400) / 60 - 1) m;
INSERT INTO plant.samples (ts, tag_id, value)
SELECT to_timestamp(m * 600) AT TIME ZONE 'Asia/Jakarta', 2, m % 2
FROM generate_series(1796083200 / 600, (1796083200 + 86400) / 600 - 1) m;

-- Wide plain table: epoch seconds, one column per tag, every 10 s for two hours; pump1_temp is NULL on
-- every 7th row; `note` is text and not a tag.
CREATE TABLE plant.wide (
    t BIGINT NOT NULL, pump1_pressure DOUBLE PRECISION, pump1_temp REAL, running BOOLEAN, note TEXT
);
INSERT INTO plant.wide
SELECT t, (t / 10 % 100) / 10.0, CASE WHEN t / 10 % 7 = 0 THEN NULL ELSE 25 END, t / 60 % 2 = 0, 'x'
FROM generate_series(1796083200, 1796083200 + 7200 - 10, 10) t;

-- Narrow plain table with epoch milliseconds.
CREATE TABLE plant.events_ms (t BIGINT NOT NULL, tag TEXT NOT NULL, value INTEGER);
INSERT INTO plant.events_ms VALUES (1796083200000, 'door', 1), (1796083200500, 'door', 0), (1796083201000, 'door', 1);

CREATE ROLE ts_ro LOGIN PASSWORD 'ts-ro';
GRANT USAGE ON SCHEMA plant TO ts_ro;
GRANT SELECT ON ALL TABLES IN SCHEMA plant TO ts_ro;
