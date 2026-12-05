-- An Ignition SQL historian database on PostgreSQL, shaped as Ignition 8.1 creates it
-- (Ignition Database Table Reference). Hand-written: no rows recorded from a real gateway yet.
--
-- Two drivers (gateway/provider), monthly raw partitions for 2026-10 .. 2026-12, and on purpose:
--   - a path with two ids (line1/pump3/running: id 2 retired 2026-11-15, id 5 from then on),
--   - a fully retired path (line1/old/flow),
--   - a gap (line1/pump3/pressure: no rows 2026-11-10 00:00 .. 06:00 UTC),
--   - bad quality (pressure: dataintegrity 600 on every 97th minute),
--   - int, float, string and date tags.
-- Values are formulas of t_stamp, so the tests can compute what they expect.

CREATE TABLE sqlth_drv (id SERIAL PRIMARY KEY, name VARCHAR(255), provider VARCHAR(255));
CREATE TABLE sqlth_scinfo (id SERIAL PRIMARY KEY, scname VARCHAR(255), drvid INTEGER);
CREATE TABLE sqlth_sce (scid INTEGER, rate INTEGER, start_time BIGINT, end_time BIGINT);
CREATE TABLE sqlth_te (
    id SERIAL PRIMARY KEY, tagpath VARCHAR(255), scid INTEGER NOT NULL, datatype INTEGER NOT NULL,
    querymode INTEGER NOT NULL, created BIGINT NOT NULL, retired BIGINT
);
CREATE TABLE sqlth_partitions (
    pname VARCHAR(255), drvid INTEGER, start_time BIGINT, end_time BIGINT, blocksize INTEGER, flags INTEGER
);

INSERT INTO sqlth_drv (id, name, provider) VALUES (1, 'ignition-gw', 'default'), (2, 'ignition-gw', 'edge');
INSERT INTO sqlth_scinfo (id, scname, drvid) VALUES (1, '_exempt_', 1), (2, '_exempt_', 2);

-- 2026-10-01 = 1790812800000, 2026-11-01 = 1793491200000, 2026-11-15 = 1794700800000,
-- 2026-12-01 = 1796083200000, 2026-12-05 = 1796428800000, 2027-01-01 = 1798761600000
INSERT INTO sqlth_te (id, tagpath, scid, datatype, querymode, created, retired) VALUES
    (1, 'line1/pump3/pressure',    1, 1, 3, 1790812800000, NULL),
    (2, 'line1/pump3/running',     1, 0, 3, 1790812800000, 1794700800000),
    (3, 'line1/tank2/level',       1, 1, 3, 1790812800000, NULL),
    (4, 'line1/pump3/mode',        1, 2, 3, 1790812800000, NULL),
    (5, 'line1/pump3/running',     1, 0, 3, 1794700800000, NULL),
    (6, 'line1/old/flow',          1, 1, 3, 1790812800000, 1793491200000),
    (7, 'line1/pump3/lastservice', 1, 3, 3, 1790812800000, NULL),
    (8, 'edge/temp',               2, 1, 3, 1796083200000, NULL);
SELECT setval('sqlth_te_id_seq', 8);

INSERT INTO sqlth_partitions (pname, drvid, start_time, end_time, blocksize, flags) VALUES
    ('sqlt_data_1_2026_10', 1, 1790812800000, 1793491200000, 0, 0),
    ('sqlt_data_1_2026_11', 1, 1793491200000, 1796083200000, 0, 0),
    ('sqlt_data_1_2026_12', 1, 1796083200000, 1798761600000, 0, 0),
    ('sqlt_data_2_2026_12', 2, 1796083200000, 1798761600000, 0, 0);

CREATE TABLE sqlt_data_1_2026_10 (
    tagid INTEGER NOT NULL, intvalue BIGINT, floatvalue DOUBLE PRECISION, stringvalue VARCHAR(255),
    datevalue TIMESTAMP, dataintegrity INTEGER, t_stamp BIGINT NOT NULL, PRIMARY KEY (tagid, t_stamp)
);
CREATE INDEX sqlt_data_1_2026_10t_stampndx ON sqlt_data_1_2026_10 (t_stamp);
CREATE TABLE sqlt_data_1_2026_11 (LIKE sqlt_data_1_2026_10 INCLUDING ALL);
CREATE TABLE sqlt_data_1_2026_12 (LIKE sqlt_data_1_2026_10 INCLUDING ALL);
CREATE TABLE sqlt_data_2_2026_12 (LIKE sqlt_data_1_2026_10 INCLUDING ALL);

-- Fills one partition [lo, hi) of driver 1.
CREATE FUNCTION fill(tbl TEXT, lo BIGINT, hi BIGINT) RETURNS VOID LANGUAGE plpgsql AS $$
BEGIN
    -- pressure (id 1): every minute, ((t / 60000) % 100) / 10.0, bad every 97th minute, gap 2026-11-10 00:00 .. 06:00
    EXECUTE format($q$
        INSERT INTO %I (tagid, floatvalue, dataintegrity, t_stamp)
        SELECT 1, ((t / 60000) %% 100) / 10.0, CASE WHEN (t / 60000) %% 97 = 0 THEN 600 ELSE 192 END, t
        FROM generate_series(%s::BIGINT, %s - 1, 60000) t
        WHERE t < 1796428800000 AND NOT (t >= 1794268800000 AND t < 1794290400000)
    $q$, tbl, lo, hi);
    -- running (id 2 before 2026-11-15, id 5 after): every 10 minutes, (t / 600000) % 2
    EXECUTE format($q$
        INSERT INTO %I (tagid, intvalue, dataintegrity, t_stamp)
        SELECT CASE WHEN t < 1794700800000 THEN 2 ELSE 5 END, (t / 600000) %% 2, 192, t
        FROM generate_series(%s::BIGINT, %s - 1, 600000) t WHERE t < 1796428800000
    $q$, tbl, lo, hi);
    -- level (id 3): every 5 minutes, (t / 300000) % 50 + 0.5
    EXECUTE format($q$
        INSERT INTO %I (tagid, floatvalue, dataintegrity, t_stamp)
        SELECT 3, ((t / 300000) %% 50) + 0.5, 192, t
        FROM generate_series(%s::BIGINT, %s - 1, 300000) t WHERE t < 1796428800000
    $q$, tbl, lo, hi);
    -- mode (id 4): every hour, AUTO on even hours, MANUAL on odd ones
    EXECUTE format($q$
        INSERT INTO %I (tagid, stringvalue, dataintegrity, t_stamp)
        SELECT 4, CASE WHEN (t / 3600000) %% 2 = 0 THEN 'AUTO' ELSE 'MANUAL' END, 192, t
        FROM generate_series(%s::BIGINT, %s - 1, 3600000) t WHERE t < 1796428800000
    $q$, tbl, lo, hi);
    -- lastservice (id 7): daily at 00:00, the date of that day
    EXECUTE format($q$
        INSERT INTO %I (tagid, datevalue, dataintegrity, t_stamp)
        SELECT 7, to_timestamp(t / 1000) AT TIME ZONE 'UTC', 192, t
        FROM generate_series(%s::BIGINT, %s - 1, 86400000) t WHERE t < 1796428800000
    $q$, tbl, lo, hi);
END $$;

SELECT fill('sqlt_data_1_2026_10', 1790812800000, 1793491200000);
SELECT fill('sqlt_data_1_2026_11', 1793491200000, 1796083200000);
SELECT fill('sqlt_data_1_2026_12', 1796083200000, 1798761600000);
DROP FUNCTION fill(TEXT, BIGINT, BIGINT);

-- old/flow (id 6): October only, every 10 minutes, 1.0
INSERT INTO sqlt_data_1_2026_10 (tagid, floatvalue, dataintegrity, t_stamp)
SELECT 6, 1.0, 192, t FROM generate_series(1790812800000::BIGINT, 1793491200000 - 1, 600000) t;

-- edge/temp (id 8, driver 2): every minute 2026-12-01 .. 12-05, 20.0
INSERT INTO sqlt_data_2_2026_12 (tagid, floatvalue, dataintegrity, t_stamp)
SELECT 8, 20.0, 192, t FROM generate_series(1796083200000::BIGINT, 1796428800000 - 1, 60000) t;

-- A read-only login, as the docs recommend for historians.
CREATE ROLE historian_ro LOGIN PASSWORD 'ro pass with spaces';
GRANT SELECT ON ALL TABLES IN SCHEMA public TO historian_ro;
