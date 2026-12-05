-- An Ignition SQL historian database on SQL Server, shaped as Ignition 8.1 creates it
-- (Ignition Database Table Reference). The same rows as pg-fixture.sql, so the shared tests in
-- crates/mt-historian/tests/common/ignition.rs expect the same answers:
--   - a path with two ids (line1/pump3/running: id 2 retired 2026-11-15, id 5 from then on),
--   - a fully retired path (line1/old/flow),
--   - a gap (line1/pump3/pressure: no rows 2026-11-10 00:00 .. 06:00 UTC),
--   - bad quality (pressure: dataintegrity 600 on every 97th minute),
--   - int, float, string and date tags.
-- Run with sqlcmd by the compose service's start script. Hand-written: nothing recorded from a real
-- gateway.

CREATE DATABASE ignition;
GO
USE ignition;
GO

CREATE TABLE sqlth_drv (id INT IDENTITY(1, 1) PRIMARY KEY, name NVARCHAR(255), provider NVARCHAR(255));
CREATE TABLE sqlth_scinfo (id INT IDENTITY(1, 1) PRIMARY KEY, scname NVARCHAR(255), drvid INT);
CREATE TABLE sqlth_sce (scid INT, rate INT, start_time BIGINT, end_time BIGINT);
CREATE TABLE sqlth_te (
    id INT IDENTITY(1, 1) PRIMARY KEY, tagpath NVARCHAR(255), scid INT NOT NULL, datatype INT NOT NULL,
    querymode INT NOT NULL, created BIGINT NOT NULL, retired BIGINT
);
CREATE TABLE sqlth_partitions (
    pname NVARCHAR(255), drvid INT, start_time BIGINT, end_time BIGINT, blocksize INT, flags INT
);

SET IDENTITY_INSERT sqlth_drv ON;
INSERT INTO sqlth_drv (id, name, provider) VALUES (1, 'ignition-gw', 'default'), (2, 'ignition-gw', 'edge');
SET IDENTITY_INSERT sqlth_drv OFF;
SET IDENTITY_INSERT sqlth_scinfo ON;
INSERT INTO sqlth_scinfo (id, scname, drvid) VALUES (1, '_exempt_', 1), (2, '_exempt_', 2);
SET IDENTITY_INSERT sqlth_scinfo OFF;

-- 2026-10-01 = 1790812800000, 2026-11-01 = 1793491200000, 2026-11-15 = 1794700800000,
-- 2026-12-01 = 1796083200000, 2026-12-05 = 1796428800000, 2027-01-01 = 1798761600000
SET IDENTITY_INSERT sqlth_te ON;
INSERT INTO sqlth_te (id, tagpath, scid, datatype, querymode, created, retired) VALUES
    (1, 'line1/pump3/pressure',    1, 1, 3, 1790812800000, NULL),
    (2, 'line1/pump3/running',     1, 0, 3, 1790812800000, 1794700800000),
    (3, 'line1/tank2/level',       1, 1, 3, 1790812800000, NULL),
    (4, 'line1/pump3/mode',        1, 2, 3, 1790812800000, NULL),
    (5, 'line1/pump3/running',     1, 0, 3, 1794700800000, NULL),
    (6, 'line1/old/flow',          1, 1, 3, 1790812800000, 1793491200000),
    (7, 'line1/pump3/lastservice', 1, 3, 3, 1790812800000, NULL),
    (8, 'edge/temp',               2, 1, 3, 1796083200000, NULL);
SET IDENTITY_INSERT sqlth_te OFF;

INSERT INTO sqlth_partitions (pname, drvid, start_time, end_time, blocksize, flags) VALUES
    ('sqlt_data_1_2026_10', 1, 1790812800000, 1793491200000, 0, 0),
    ('sqlt_data_1_2026_11', 1, 1793491200000, 1796083200000, 0, 0),
    ('sqlt_data_1_2026_12', 1, 1796083200000, 1798761600000, 0, 0),
    ('sqlt_data_2_2026_12', 2, 1796083200000, 1798761600000, 0, 0);

CREATE TABLE sqlt_data_1_2026_10 (
    tagid INT NOT NULL, intvalue BIGINT, floatvalue FLOAT, stringvalue NVARCHAR(255),
    datevalue DATETIME, dataintegrity INT, t_stamp BIGINT NOT NULL, PRIMARY KEY (tagid, t_stamp)
);
CREATE INDEX sqlt_data_1_2026_10t_stampndx ON sqlt_data_1_2026_10 (t_stamp);
CREATE TABLE sqlt_data_1_2026_11 (
    tagid INT NOT NULL, intvalue BIGINT, floatvalue FLOAT, stringvalue NVARCHAR(255),
    datevalue DATETIME, dataintegrity INT, t_stamp BIGINT NOT NULL, PRIMARY KEY (tagid, t_stamp)
);
CREATE TABLE sqlt_data_1_2026_12 (
    tagid INT NOT NULL, intvalue BIGINT, floatvalue FLOAT, stringvalue NVARCHAR(255),
    datevalue DATETIME, dataintegrity INT, t_stamp BIGINT NOT NULL, PRIMARY KEY (tagid, t_stamp)
);
CREATE TABLE sqlt_data_2_2026_12 (
    tagid INT NOT NULL, intvalue BIGINT, floatvalue FLOAT, stringvalue NVARCHAR(255),
    datevalue DATETIME, dataintegrity INT, t_stamp BIGINT NOT NULL, PRIMARY KEY (tagid, t_stamp)
);

-- 0 .. 999999, for the series below.
CREATE TABLE fixture_digits (d INT);
INSERT INTO fixture_digits VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8), (9);
CREATE TABLE fixture_seq (n BIGINT PRIMARY KEY);
INSERT INTO fixture_seq
SELECT a.d + 10 * b.d + 100 * c.d + 1000 * e.d + 10000 * f.d + 100000 * g.d
FROM fixture_digits a, fixture_digits b, fixture_digits c, fixture_digits e, fixture_digits f, fixture_digits g;
GO

-- Fills one partition [lo, hi) of driver 1.
CREATE PROCEDURE fill @tbl SYSNAME, @lo BIGINT, @hi BIGINT AS
BEGIN
    SET NOCOUNT ON;
    DECLARE @q NVARCHAR(MAX);
    DECLARE @t NVARCHAR(300) = QUOTENAME(@tbl);
    -- pressure (id 1): every minute, ((t / 60000) % 100) / 10.0, bad every 97th minute, gap 2026-11-10 00:00 .. 06:00
    SET @q = N'INSERT INTO ' + @t + N' (tagid, floatvalue, dataintegrity, t_stamp)
        SELECT 1, CAST((t / 60000) % 100 AS FLOAT) / 10.0, CASE WHEN (t / 60000) % 97 = 0 THEN 600 ELSE 192 END, t
        FROM (SELECT @lo + n * 60000 AS t FROM fixture_seq) s
        WHERE t < @hi AND t < 1796428800000 AND NOT (t >= 1794268800000 AND t < 1794290400000)';
    EXEC sp_executesql @q, N'@lo BIGINT, @hi BIGINT', @lo, @hi;
    -- running (id 2 before 2026-11-15, id 5 after): every 10 minutes, (t / 600000) % 2
    SET @q = N'INSERT INTO ' + @t + N' (tagid, intvalue, dataintegrity, t_stamp)
        SELECT CASE WHEN t < 1794700800000 THEN 2 ELSE 5 END, (t / 600000) % 2, 192, t
        FROM (SELECT @lo + n * 600000 AS t FROM fixture_seq) s WHERE t < @hi AND t < 1796428800000';
    EXEC sp_executesql @q, N'@lo BIGINT, @hi BIGINT', @lo, @hi;
    -- level (id 3): every 5 minutes, (t / 300000) % 50 + 0.5
    SET @q = N'INSERT INTO ' + @t + N' (tagid, floatvalue, dataintegrity, t_stamp)
        SELECT 3, CAST((t / 300000) % 50 AS FLOAT) + 0.5, 192, t
        FROM (SELECT @lo + n * 300000 AS t FROM fixture_seq) s WHERE t < @hi AND t < 1796428800000';
    EXEC sp_executesql @q, N'@lo BIGINT, @hi BIGINT', @lo, @hi;
    -- mode (id 4): every hour, AUTO on even hours, MANUAL on odd ones
    SET @q = N'INSERT INTO ' + @t + N' (tagid, stringvalue, dataintegrity, t_stamp)
        SELECT 4, CASE WHEN (t / 3600000) % 2 = 0 THEN ''AUTO'' ELSE ''MANUAL'' END, 192, t
        FROM (SELECT @lo + n * 3600000 AS t FROM fixture_seq) s WHERE t < @hi AND t < 1796428800000';
    EXEC sp_executesql @q, N'@lo BIGINT, @hi BIGINT', @lo, @hi;
    -- lastservice (id 7): daily at 00:00, the date of that day
    SET @q = N'INSERT INTO ' + @t + N' (tagid, datevalue, dataintegrity, t_stamp)
        SELECT 7, DATEADD(SECOND, CAST(t / 1000 AS INT), CAST(''1970-01-01'' AS DATETIME)), 192, t
        FROM (SELECT @lo + n * 86400000 AS t FROM fixture_seq) s WHERE t < @hi AND t < 1796428800000';
    EXEC sp_executesql @q, N'@lo BIGINT, @hi BIGINT', @lo, @hi;
END;
GO

EXEC fill 'sqlt_data_1_2026_10', 1790812800000, 1793491200000;
EXEC fill 'sqlt_data_1_2026_11', 1793491200000, 1796083200000;
EXEC fill 'sqlt_data_1_2026_12', 1796083200000, 1798761600000;
DROP PROCEDURE fill;

-- old/flow (id 6): October only, every 10 minutes, 1.0
INSERT INTO sqlt_data_1_2026_10 (tagid, floatvalue, dataintegrity, t_stamp)
SELECT 6, 1.0, 192, t FROM (SELECT 1790812800000 + n * 600000 AS t FROM fixture_seq) s WHERE t < 1793491200000;

-- edge/temp (id 8, driver 2): every minute 2026-12-01 .. 12-05, 20.0
INSERT INTO sqlt_data_2_2026_12 (tagid, floatvalue, dataintegrity, t_stamp)
SELECT 8, 20.0, 192, t FROM (SELECT 1796083200000 + n * 60000 AS t FROM fixture_seq) s WHERE t < 1796428800000;

DROP TABLE fixture_seq;
DROP TABLE fixture_digits;
GO

-- A read-only login, as the docs recommend: db_datareader only.
CREATE LOGIN historian_ro WITH PASSWORD = 'ro pass with spaces 1A', CHECK_POLICY = OFF;
CREATE USER historian_ro FOR LOGIN historian_ro;
ALTER ROLE db_datareader ADD MEMBER historian_ro;
GO
