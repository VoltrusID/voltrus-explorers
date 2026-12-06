# Historian client: design note

Status: approved by the owner, 2026-12-05 (decisions below). Phase 1 complete (2026-12-06); phase 2 (AVEVA) to come: see [Build status](#build-status).

A Historian connection in Voltrus Tools reads tag history from a SQL-backed
historian. You connect, pick tags, choose a time range, see a trend and a
table, and export CSV. You can also put a live point from any open
connection on the same chart, which shows whether the historian stores what
the PLC says. It replaces the retired terminal apps PostgresTUI, MSSQLTui
and Sqltui.

Backends, in two phases:

- **Phase 1:** the **Ignition SQL historian** (8.1 and 8.3) on PostgreSQL,
  SQL Server or MySQL/MariaDB, and **TimescaleDB or plain PostgreSQL** tables
  the user maps (time, tag and value columns).
- **Phase 2 (Beta):** the **AVEVA (Wonderware) Historian** through its SQL
  Server `Runtime` database. No AVEVA system is available to test against,
  so it ships labelled Beta, like FANUC and SECS/GEM.

## Owner decisions (2026-12-05)

1. MySQL/MariaDB is in v1 (phase 1).
2. Historian-only and read-only: no free SQL console or table browser.
3. Every protocol's passwords (MQTT, OPC UA, NATS, and the historian's) move
   to the Keychain / Credential Manager; that move ships with 1.1.2 (sync),
   so the historian uses the vault from the start.
4. No AVEVA test system: AVEVA ships Beta, in phase 2.
5. Community: 3 tags, the last 7 days, no CSV export, no compare with live.
6. Ignition 8.1 and 8.3 (the SQL historian on both).

Later: InfluxDB and the PI Web API (see [Room for later backends](#room-for-later-backends)).

## What to reuse from the retired TUIs

The three apps are `dzulfikar08/postgrestui`, `dzulfikar08/mssqltui` and
`dzulfikar08/sqltui` on GitHub. Each is a ratatui app with an axum web mode.
All three are GPL-3.0, and the owner is the only contributor, so their code
can move into Tools (GPL-3.0-or-later) as it is.

| TUI | Crate | Worth taking | Leave behind |
| --- | --- | --- | --- |
| postgrestui | `tokio-postgres` 0.7 | Connection setup and the spawned connection task, `simple_query` row-to-text mapping | `NoTls` only; a connection string built with `format!` (a password with a space breaks it); a new connection for every query |
| mssqltui | `tiberius` 0.12 (`chrono`), `tokio-util` compat | `build_client` (host, port, database, SQL login, `trust_cert`, encryption off), `cell_from` (every `ColumnData` type to text) and `decimal_text` (fixes tiberius's display of negative decimals) | SQL logins only (no Windows auth); identifiers quoted with `format!` |
| sqltui | `rusqlite` 0.33 | `ValueRef` cell mapping | Opening the file again for every call |

The reusable part is small: about 150 lines of connect code and type
mapping. Nothing about time series came from these apps. Taking the code is
quicker than rewriting it, but the drivers need TLS, Windows auth, cancellation
and parameters, and the TUIs had none of those.

Crates for v1:

- `tokio-postgres` with `tokio-postgres-rustls` (Ignition on Postgres, Timescale).
- `tiberius` with `rustls` and `chrono` (Ignition on SQL Server, AVEVA).
- `mysql_async` with rustls (Ignition on MySQL/MariaDB). This one is new; the
  TUIs had no MySQL. `sqlx` is not an option because it dropped SQL Server.
- `rusqlite` (bundled), used only for the built-in demo historian and the
  engine tests (see [Test setup](#test-setup)).

## 1. Queries per historian

The engine works in UTC epoch milliseconds throughout. SQL below uses the
PostgreSQL dialect unless marked. `$n` are bind parameters. A value marked
"inlined" is one the engine produced itself: tag ids from an earlier query,
or a table name that passed validation.

### Ignition SQL historian

Source: Inductive Automation, *Ignition Database Table Reference* (8.1),
<https://www.docs.inductiveautomation.com/docs/8.1/appendix/reference-pages/ignition-database-table-reference>.

The tables used:

- `sqlth_te`: one row per tag configuration (`id`, `tagpath`, `scid`,
  `datatype`, `querymode`, `created`, `retired`).
- `sqlth_scinfo`: tag groups (`id`, `scname`, `drvid`).
- `sqlth_drv`: gateway and tag provider (`id`, `name`, `provider`).
- `sqlth_partitions`: `pname`, `drvid`, `start_time`, `end_time`, `blocksize`
  (0 for a raw partition) and `flags`.
- `sqlt_data_<drvid>_<yyyy>_<mm>` (monthly by default): `tagid`, `intvalue`,
  `floatvalue`, `stringvalue`, `datevalue`, `dataintegrity`, `t_stamp`
  (Unix ms) and `vtype`. Shorter partitions are named
  `sqlt_data_<drvid>_<start in epoch seconds>` (seen on 8.3.11, which had no
  `vtype` column).

`datatype` picks the value column: 0 int, 1 float, 2 string, 3 date.
Renaming a tag, deleting it, or changing its group or type retires its
`sqlth_te` row and adds a new one. So one tag path can have several ids
over time.

**Tag search** (all active tags of one gateway and provider):

```sql
SELECT te.id, te.tagpath, te.datatype, d.name AS gateway, d.provider
FROM sqlth_te te
JOIN sqlth_scinfo sc ON sc.id = te.scid
JOIN sqlth_drv d ON d.id = sc.drvid
WHERE te.retired IS NULL
  AND lower(te.tagpath) LIKE lower($1)     -- '%pump%'
ORDER BY d.provider, te.tagpath
LIMIT 200;                                 -- SQL Server: SELECT TOP 200
```

**Browse.** On connect the engine counts active tags. If there are at most
200 000, it loads every `(provider, tagpath)` once and the tag picker builds
the folder tree in memory by splitting on `/`. Larger systems get search
only. "Show retired" drops the `retired IS NULL` filter.

**Ids for a read.** These are all ids of the path on that driver whose life
overlaps the range:

```sql
SELECT te.id, te.datatype FROM sqlth_te te
JOIN sqlth_scinfo sc ON sc.id = te.scid
WHERE sc.drvid = $1 AND te.tagpath = $2
  AND te.created <= $4 AND (te.retired IS NULL OR te.retired >= $3);
```

**Partitions for the range:**

```sql
SELECT pname, start_time, end_time FROM sqlth_partitions
WHERE drvid IN (SELECT o.id FROM sqlth_drv o JOIN sqlth_drv t ON o.name = t.name WHERE t.id = $1)
  AND COALESCE(blocksize, 0) = 0
  AND start_time < $3 AND end_time > $2
ORDER BY start_time;
```

A real 8.3 gateway files its partitions under a `sqlth_drv` row of its own
with no provider (`''` on PostgreSQL, `NULL` on MariaDB), while the tags'
tag group points at the `<gateway>/<provider>` row; so the partitions of a
tag are those of every `sqlth_drv` row with the tag's gateway name. Tag ids
are unique across the database, so a table of another provider of the same
gateway only costs a lookup.

Before a `pname` is used as an identifier, it must match
`^[A-Za-z0-9_]{1,64}$`. If no partition rows exist, the provider is
unpartitioned and the table is `sqlth_1_data`. That case comes from the docs
and still needs testing.

**Raw history** for N tags, one `UNION ALL` branch per partition
(ids and the table name inlined):

```sql
SELECT tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity
FROM sqlt_data_1_2026_11
WHERE tagid IN (12, 57, 301) AND t_stamp >= $1 AND t_stamp < $2
UNION ALL
SELECT tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity
FROM sqlt_data_1_2026_12
WHERE tagid IN (12, 57, 301) AND t_stamp >= $1 AND t_stamp < $2
ORDER BY tagid, t_stamp;
```

Up to three partitions go in one UNION. Longer ranges run one partition at a
time, oldest first. That gives the read natural pages, a progress bar
("partition 4 of 14") and a cancel point between statements.

**Seed value**: the value in force at the range start, so a line doesn't
begin with a gap. It is read from the partition that holds the start (or the
one before it):

```sql
SELECT DISTINCT ON (tagid) tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity
FROM sqlt_data_1_2026_11
WHERE tagid IN (12, 57, 301) AND t_stamp < $1
ORDER BY tagid, t_stamp DESC;
-- SQL Server / MySQL: ROW_NUMBER() OVER (PARTITION BY tagid ORDER BY t_stamp DESC) = 1
```

A partition whose `flags` has bit 1 set is skipped for seeds, as Ignition
does.

**Aggregated retrieval for long ranges.** Ignition's SQL has no time-bucket
function, but integer division does the job:

```sql
SELECT tagid,
       (t_stamp / 60000) * 60000 AS bucket,          -- MySQL: t_stamp DIV 60000
       MIN(COALESCE(floatvalue, intvalue)) AS lo,
       MAX(COALESCE(floatvalue, intvalue)) AS hi,
       AVG(COALESCE(floatvalue, intvalue)) AS mean,
       COUNT(*) AS n,
       SUM(CASE WHEN dataintegrity = 192 THEN 0 ELSE 1 END) AS not_good,
       MIN(t_stamp) AS first_at, MAX(t_stamp) AS last_at
FROM sqlt_data_1_2026_12
WHERE tagid IN (12, 57) AND t_stamp >= $1 AND t_stamp < $2
GROUP BY tagid, t_stamp / 60000
ORDER BY tagid, bucket;
```

The bucket size comes from a fixed ladder (1 s, 5 s, 10 s, 30 s, 1 min, 5 min,
15 min, 1 h, 6 h, 1 d). The engine picks the smallest size that gives at most
two buckets per horizontal pixel of the chart. A bucket split across two
partitions is merged in the engine: lowest of the lows, highest of the highs,
and a count-weighted mean. The chart draws each bucket's low and high in time
order, so spikes survive, and the table shows `mean`. The mean is a plain
mean of the stored samples, not a time-weighted one, and the column header
says so. Strings and dates are not aggregated: string tags always read raw,
with the row cap below.

Ignition's pre-processed partitions (`blocksize > 0`, `vtype` 0/1/2 =
average/min/max) could serve these queries much faster. Using them is a
later optimisation, not part of v1.

**Latest value**: the newest partition, then older ones for tags not found:

```sql
SELECT DISTINCT ON (tagid) tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity
FROM sqlt_data_1_2026_12 WHERE tagid IN (12, 57)
ORDER BY tagid, t_stamp DESC;
```

**Quality.** `dataintegrity = 192` is Good, per the docs. Any other code maps
to Tools' `Quality::Bad`, and the table and inspector show the raw code.
Ignition 8 stores its full quality codes in this column. Telling "uncertain"
apart from "bad" would need a third `Quality` variant in vt-protocol, which is
out of scope for v1.

**Dialect differences.** These are handled in one module per database
(`ignition/sql_pg.rs`, `_mssql.rs`, `_mysql.rs`): `LIMIT` vs `TOP`,
`DISTINCT ON` vs `ROW_NUMBER()`, `DIV`, identifier quoting (`"x"`, `[x]`,
`` `x` ``) and case-insensitive `LIKE` (SQL Server and MySQL follow the
column collation).

### AVEVA (Wonderware) Historian over SQL

Sources: *AVEVA Historian Database Reference* and *AVEVA Historian Retrieval
Guide*, both the 2020 editions. Copies are at
<https://cdn.logic-control.com/docs/aveva/historian/HistorianDatabase.pdf> and
<https://cdn.logic-control.com/docs/aveva/historian/HistorianRetrieval.pdf>
(AVEVA's own docs site needs a login).

`History`, `Live` and `AnalogSummaryHistory` are **extension tables**. The
`INSQL` OLE DB provider linked into SQL Server serves them from history
blocks (`[INSQL].Runtime.dbo.History`). Tools connects to SQL Server with
database `Runtime` and queries `Runtime.dbo.History` like any other view.
Their time-domain extensions are columns you filter on: `wwRetrievalMode`,
`wwResolution`, `wwCycleCount`, `wwTimeZone`, `wwQualityRule`,
`wwValueDeadband`, and so on.

**Tag search.** Since 2017 the tags live in the `_Tag` table, which the `Tag`
view and the older `AnalogTag`, `DiscreteTag` and `StringTag` views read.
`TagType` is 1 analog, 2 discrete, 3 string, 5 event, 7 summary:

```sql
SELECT TOP 200 t.TagName, t.Description, t.TagType, e.Unit
FROM Runtime.dbo.Tag t
LEFT JOIN Runtime.dbo.AnalogTag a ON a.TagName = t.TagName
LEFT JOIN Runtime.dbo.EngineeringUnit e ON e.EUKey = a.EUKey
WHERE t.TagName LIKE @P1 AND t.TagType IN (1, 2, 3)
ORDER BY t.TagName;
```

Browse is by name prefix, split on `.` (AVEVA tag names are flat, usually
`Area.Object.Attribute`). Exclude `Sys*` tags unless asked for.

**Raw history** (delta retrieval: every stored change):

```sql
SELECT DateTime, TagName, Value, vValue, Quality, QualityDetail, OPCQuality
FROM Runtime.dbo.History
WHERE TagName IN ('Reactor1.Temp', 'Reactor1.Level')
  AND DateTime >= '2026-12-01T00:00:00' AND DateTime < '2026-12-02T00:00:00'
  AND wwRetrievalMode = 'Delta'
  AND wwTimeZone = 'UTC';
```

`Value` is NULL for string tags, so `vValue` (text) is read for them. A query
that starts with `>=` always gets a row at the start time. When that row is
not a real change, its `Quality` is 133 (initial value), which works as the
seed. Per the Retrieval Guide, `LIKE` works only on `TagName` and `Value`,
`OR` cannot combine time-domain conditions, and joins cannot go inside an
`OPENQUERY`.

**Downsampled retrieval** for long ranges:

```sql
-- Best fit: per cycle, the first, last, minimum and maximum values, plus exceptions.
-- This is the mode for trends.
SELECT DateTime, TagName, Value, Quality, OPCQuality
FROM Runtime.dbo.History
WHERE TagName IN ('Reactor1.Temp', 'Reactor1.Level')
  AND DateTime >= '2026-11-01T00:00:00' AND DateTime < '2026-12-01T00:00:00'
  AND wwRetrievalMode = 'BestFit' AND wwCycleCount = 800
  AND wwTimeZone = 'UTC';

-- Cyclic: one value per cycle (the value in force), for the table and CSV
-- at a fixed step.
... AND wwRetrievalMode = 'Cyclic' AND wwResolution = 60000 ...
```

Send either `wwResolution` or `wwCycleCount`, never both. The Retrieval Guide
contradicts itself on what happens with both: it says once that the cycle
count is ignored and elsewhere that no rows come back. Cyclic with neither
returns 100 rows. For summary tags, `AnalogSummaryHistory` returns per-cycle
`Minimum`, `Maximum`, `Average`, `First`, `Last`, `StdDev`, `PercentGood`
and `OPCQuality` with `StartDateTime`/`EndDateTime`. The engine uses it only
when the picked tag is a summary tag (`TagType = 7`).

**Latest value**:

```sql
SELECT DateTime, TagName, Value, vValue, Quality, QualityDetail, OPCQuality
FROM Runtime.dbo.Live WHERE TagName IN ('Reactor1.Temp', 'Reactor1.Level');
```

`Live` can miss values that arrived as store-and-forward or CSV (Database
Reference, "Live"). The latest-value card shows its timestamp, so a stale
row is visible.

**Quality.** `Quality` 0 is normal and 133 is the initial value; both map to
Good, with 133 marked "initial" in the table. Any other `Quality` maps to Bad.
`OPCQuality & 255` is shown raw: 192 is good, 64–191 uncertain, below 64
bad. Only the low byte is meaningful, per the Retrieval Guide's
`OPCQualityMap` note. A NULL row for a gap comes back with `OPCQuality` 0
and `QualityDetail` 65536 and breaks the line. `QualityMap` gives the text
for a `QualityDetail` code, for the inspector.

**Literals, not parameters.** The engine writes tag names and times into the
statement as literals, after validation (quotes doubled, names at most 256
characters, times formatted by the engine). It does not use `sp_executesql`
parameters. Whether parameters reach the INSQL provider's time-domain
filtering is **unverified**. The Retrieval Guide says variables cannot be
used inside `OPENQUERY` and shows `sp_executesql` with dynamic SQL instead.
Once fixtures from a real system exist, test parameters and switch to them
if they work.

**Unverified for AVEVA, to settle against a real system:**

- Whether `Runtime.dbo.History` (a view) and `INSQL.Runtime.dbo.History`
  (four-part name) behave the same on 2014-era and 2023 releases.
- Whether `wwTimeZone = 'UTC'` also applies to the `DateTime` bounds in the
  `WHERE` clause. The Database Reference says so ("input and output") for some
  views but only mentions output for `History`.
- Whether `Tag` exists as a view on every version.

### TimescaleDB and plain PostgreSQL

The user maps a table. There are two shapes:

- **Narrow**: one row per sample, with columns `time`, `tag`, `value`, and
  optionally `quality`. The tag may also be an id joined to a tag table
  (`id`, `name`, optional `unit`).
- **Wide**: one row per time, one numeric column per tag. The tags are the
  numeric columns, read from `information_schema.columns`.

The time column may be `timestamptz`, `timestamp` (with a zone set in the
mapping) or a `bigint` of epoch s or ms. On connect the engine runs
`SELECT extversion FROM pg_extension WHERE extname = 'timescaledb'` and
checks whether the table is a hypertable (`timescaledb_information.hypertables`).

**Tag search.** With a tag table this is a `LIKE` over it. Without one,
`SELECT DISTINCT tag` over a large hypertable is slow, so the engine uses a
loose index scan (a recursive CTE stepping through the `tag` index) over the
last 7 days, capped at 10 000 tags. The editor warns when the mapping has no
tag table and no index on `tag`.

**Raw history:**

```sql
SELECT tag, time, value, quality FROM plant.readings
WHERE tag = ANY($1) AND time >= $2 AND time < $3
ORDER BY tag, time;
```

**Aggregated retrieval:**

```sql
-- TimescaleDB
SELECT tag, time_bucket($1::interval, time) AS bucket,
       min(value) AS lo, max(value) AS hi, avg(value) AS mean, count(*) AS n
FROM plant.readings
WHERE tag = ANY($2) AND time >= $3 AND time < $4
GROUP BY tag, bucket ORDER BY tag, bucket;

-- Plain PostgreSQL 14+: date_bin($1::interval, time, TIMESTAMPTZ 'epoch')
-- Older: date_trunc for whole units (minute, hour, day) only,
-- or to_timestamp(floor(extract(epoch FROM time) / $s) * $s).
```

A Timescale continuous aggregate can be mapped as its own source, for
example a 1-minute rollup.

**Latest value:**

```sql
SELECT DISTINCT ON (tag) tag, time, value, quality FROM plant.readings
WHERE tag = ANY($1) AND time > now() - interval '7 days'
ORDER BY tag, time DESC;
```

The `time >` bound lets Timescale skip old chunks. A tag with nothing in the
last 7 days shows "no value in 7 days" instead of scanning the whole table.

**Quality.** No quality column means Good. Otherwise the mapping names the
"good" value or values (for example `192`, or `'good'`) and everything else
is Bad.

## 2. Architecture

The historian is one more session kind and follows "Adding a protocol" in
[architecture.md](architecture.md):

```
vt-app ──► vt-protocol: SessionSpec::HistorianClient, Command::Historian, EventKind::Historian
   │
   └─────► vt-engine/src/historian/      session task: requests, cancel, paging, latest-value poll
                 │
                 ▼
           ../../crates/mt-historian      drivers, no app types (like the mt-* protocol crates)
              ├─ trait Historian          search / browse / read_raw / read_buckets / latest / info
              ├─ ignition/ {pg, mssql, mysql}
              ├─ aveva/
              ├─ timeseries/ (Timescale + plain Postgres)
              └─ demo/ (rusqlite, Ignition schema)
```

**`mt-historian`** holds the drivers behind one async trait. The SQL lives
in each driver as fixed templates, and every template has a unit test that
renders it. Wire types are plain: `TagRef { key, path, data_type, unit }`
and `Sample { at_ms, value: f64 | text, quality: u32 }`. Keeping it outside
vt-engine means the engine depends only on what it already depends on, plus
this crate.

**vt-protocol**

- `SessionSpec::HistorianClient(HistorianSpec)`, with `Protocol::Historian`
  and `Role::Client`.
- `HistorianSpec` has:
  - `backend`: `Ignition { db, provider filter }`, `Aveva { db }` or
    `TimeSeries { db, mapping }`.
  - `db`: kind, host, port, database, user, auth (SQL login, Windows/NTLM,
    later Kerberos), TLS (off, required, verify) and "trust server
    certificate".
  - The query timeout (default 30 s), the latest-value poll (default 5 s, or
    off) and the display time zone.
  - No password. See credentials below.
- `Command::Historian { session, request }`, where `HistorianRequest` is one
  of `Search`, `Browse`, `Read { id, tags, start_ms, end_ms, mode: Raw |
  Buckets { max } }`, `Latest`, `Export { id, path, ... }`, `Cancel { id }`
  or `Info`.
- `EventKind::Historian(HistorianEvent)`, which is one of `Tags`,
  `Chunk { id, tag, samples, progress }`, `Done { id, rows, truncated }`,
  `Failed { id, error }` or `Info`.
- This follows NATS and OPC UA (one command and one event per protocol), so
  the licence gate's exhaustive `session_of` match only gains one arm.

**Engine session**

- Each session holds two connections: one for reads and exports, one for
  search, latest value and cancel. A long read then never blocks typing in
  the tag picker. Each `Read` runs as its own task with an id.
- The picked tags are the session's `Points` (`writable: false`). The
  latest-value poll sends `Values`, so the **Points** view, the inspector and
  the live **Trend** work unchanged for "what is the historian storing right
  now".
- Every SQL statement goes into **Traffic** as a `TrafficFrame`. Tx is the
  statement (summary `SELECT sqlt_data_1_2026_12 · 3 tags`, detail the full
  SQL). Rx is the row count, bytes and duration. This view was the main use
  of the TUIs, and it is how an engineer sees why a query is slow.
- A `Write` is answered at once with "A historian connection is read-only".

**Cancellation.** `Cancel { id }` aborts the task and stops the server-side
statement:

- Postgres: `Client::cancel_token().cancel_query(...)`.
- MySQL: `KILL QUERY <thread id>` on the second connection.
- SQL Server: tiberius has no cancel call (verify with the tiberius version
  used), so the engine drops the read connection and opens a new one.

Every statement also runs under the query timeout: `SET statement_timeout`
on Postgres, `max_execution_time` on MySQL, and a client-side timeout
followed by a reconnect on SQL Server. A new `Read` from the same chart
cancels the previous one.

**Paging and large results**

- Rows stream in chunks of 5 000 per tag. The chart fills in as they arrive.
- The trend always asks for **buckets**, at most two per pixel of pane width
  (about 4 000 samples per series on a wide pane). `vt-ui::chart` paints
  every sample it is given and has no decimation of its own, so this keeps
  painting cheap.
- The table asks for **raw** rows up to a cap of 100 000 rows per read in
  Pro and 20 000 in Community. Over the cap, the read stops, says so, and
  offers a cyclic step or a shorter range.
- Historian series go in their own `Rc<History>` buffers sized to the result,
  in `model/historian.rs`. They do not use the session's 15-minute live ring
  buffers.
- Export does not go through the app. The engine streams rows from the
  database to the file, so a raw export of any size uses constant memory.

**Time zones**

- Ignition `t_stamp` is UTC ms, so no conversion is needed.
- AVEVA: every statement sets `wwTimeZone = 'UTC'`, and bounds are written in
  UTC. Without it, AVEVA converts timestamps to the historian computer's local
  time, DST included (Database Reference, `History.wwTimeZone`).
- Timescale `timestamptz` is fine as is. A `timestamp without time zone`
  column needs a zone in the mapping, which is applied in SQL with
  `AT TIME ZONE`. The editor defaults it to UTC and says so.
- Display: this computer's zone, UTC, or a named zone for the site. That
  needs `chrono-tz`. CSV carries both ISO-8601 UTC and the display time.

**Read-only by design.** No template contains anything but `SELECT` or `WITH`,
and a unit test checks every rendered template for that. v1 has no free SQL
editor. Each database also gets its own read-only setting:

- Postgres connects with `options=-c default_transaction_read_only=on`.
- MySQL runs `SET SESSION TRANSACTION READ ONLY`.
- SQL Server has no session-wide switch, so the editor recommends a login
  with only `db_datareader`, and the docs say the same.

**Credentials.** Today, protocol passwords (MQTT, OPC UA, NATS) are stored
in `workspace.json` with mode 0600. vt-store's `Vault` (the Keychain on
macOS, Credential Manager on Windows, files elsewhere) holds only the
sign-in and licence items. Historian logins are often domain accounts, so
this note proposes keeping the password in the `Vault` under
`connection/<id>`. The app reads it at `Open` and puts it in the in-memory
spec. The saved spec has no password field. This makes the historian the
first connection type to use the vault, and the other protocols can follow
later (open question 3).

**Licence gate.** See [section 4](#4-communitypro-split). Limits are
enforced in the app before a command is sent, where the gate already sits
(`model/licence.rs`). The engine stays licence-free.

## 3. Screens

The historian gets a normal sidebar connection with the usual pane views.
The Trend view gains a range mode.

**Connection editor** (sheet, as `views/editor/*`):

```
┌ New historian connection ──────────────────────────────────────────────────┐
│ Historian   (•) Ignition   ( ) AVEVA Historian   ( ) Timescale / Postgres  │
│ Database    [PostgreSQL ▾]        (Ignition: PostgreSQL, SQL Server, MySQL)│
│ Host [10.0.4.20        ]  Port [5432]  Database [ignition       ]          │
│ Auth [SQL login ▾]  User [historian_ro]  Password [••••••]                 │
│ TLS  [Required ▾]   [ ] Trust server certificate                           │
│ Ignition provider  [All ▾]  (from sqlth_drv after Test)                    │
│                                                                            │
│ Timescale / Postgres only:                                                 │
│   Table [plant.readings ▾]  Shape (•) Narrow ( ) Wide                      │
│   Time [time ▾] Zone [stored as timestamptz]  Tag [tag ▾]                  │
│   Value [value ▾]  Quality [— none — ▾]  Good = [      ]                   │
│   Tag table [— none — ▾]                                                   │
│                                                                            │
│ [Test connection]  ✓ PostgreSQL 16 · Ignition schema · 1 412 tags          │
│                    · 26 partitions (2024-11 → 2026-12)                     │
│                                  [Cancel]  [Connect]                       │
└────────────────────────────────────────────────────────────────────────────┘
```

"Test" runs `Info`: server version, schema found, tag count, partition span
or hypertable status. The column dropdowns fill from `information_schema`.

**Points view** shows a tag picker column (like the OPC UA browser column)
beside the picked tags with their latest values:

```
┌ Tags ─────────────────┐┌ Picked ───────────────────────────────────────────┐
│ [search pump…      ]  ││ Tag                      Value   Quality  Stored  │
│ ▾ default             ││ Line1/Pump3/Pressure     4.21 bar  Good  12:04:31  │
│   ▾ Line1             ││ Line1/Pump3/Running      ON        Good  12:03:58  │
│     ▸ Pump3   [+]     ││                                                   │
│     ▸ Tank2           ││                                                   │
│ [ ] show retired      ││                                                   │
└───────────────────────┘└───────────────────────────────────────────────────┘
```

**Trend view in range mode.** A range bar sits above the chart, and the
table can be split below it or hidden:

```
┌ [Last 1 h ▾] [2026-12-05 11:04] → [12:04]  ◂ ▸  ⟳ Follow   Mode [Auto ▾]  [Compare with live…] [Export CSV] ┐
│  4.5 ┤        ╭─╮                       Line1/Pump3/Pressure (historian)  ───                │
│  4.0 ┤   ╭────╯ ╰──╮      ╭──           PLC-3 · HR 40012 (live, Modbus)   ┄┄┄                │
│  3.5 ┼───╯         ╰──────╯             max |Δ| 0.04 · lag 1.2 s · stored 61 of 3 600 reads  │
│      11:10      11:25      11:40      11:55                                                  │
├──────────────────────────────────────────────────────────────────────────────────────────────┤
│ Time (UTC+7)          Tag                     Value   Quality      ⋯ 1 812 rows · raw        │
│ 2026-12-05 11:04:00   Line1/Pump3/Pressure    3.52    Good (192)                              │
└──────────────────────────────────────────────────────────────────────────────────────────────┘
```

- Presets: 15 min, 1 h, 8 h, 24 h, 7 d, 30 d, or custom. `◂ ▸` step one
  range. Dragging on the chart zooms, and every zoom re-queries buckets for
  the new span.
- **Follow** keeps the end at "now" and appends with a short `Read` every
  poll interval.
- **Mode**: Auto (buckets for the chart, raw for the table), Raw, or Step
  (a fixed interval, which is Cyclic on AVEVA).
- `vt-ui::chart::trend_chart` already takes an end time and a window. It
  needs absolute time labels (it now prints `-30 s` and `-5 min`), a hover
  cursor with values, and drag-to-zoom. All three go in vt-ui, so the live
  trend can use them too.

**Compare with live** opens a picker of the open connections and their
points, from any protocol. The picked point's `Rc<History>` is added as one
more `Series` with a dashed line, so no samples are copied. Options:

- Scale and offset, for a live raw count against a historian value in
  engineering units.
- A tolerance for the Δ statistics.

The compare panel shows:

- **max |Δ|** and **mean |Δ|**: the historian value held until its next
  change, against each live sample.
- **% within tolerance**.
- **stored N of M reads**: historian rows against distinct live changes in
  the window. A low ratio points at a deadband or a slow scan class.
- **lag**: the median offset between matching changes. Clock skew and scan
  delay both show up here.
- A warning when the historian's newest row is older than three poll
  intervals while the live value keeps changing ("historian not storing?").

Compare runs only in Follow mode, because live samples exist only since the
live session opened. A point picked for compare keeps a longer live
history: up to 24 h or 200 000 samples instead of 15 minutes, through a
per-point capacity in `model/live.rs`.

**Export CSV** opens a save dialog, like the serial terminal's log to CSV,
with options:

- Raw or the step in view.
- Long format (time, tag, value, quality) or wide (one column per tag).
- Zone.

The engine writes the file and reports progress in the status bar.

**Traffic** lists the SQL statements, as above. **Log** shows connect
attempts, schema findings ("Ignition schema, 3 drivers"), cancels and
errors. **Device view** (⌘5): partitions, drivers and providers, server
version, and for Timescale the hypertable chunk span.

## 4. Community/Pro split

Decided (2026-12-05):

| | Community | Pro (and trial) |
| --- | --- | --- |
| Backends | All | All |
| Tags on a chart | 3 | Up to 16 |
| Time range | The last 7 days | Any |
| Chart, table, latest value, Traffic, Log | Yes | Yes |
| Raw rows per read | 20 000 | 100 000 (then step or narrow) |
| Compare with live | No | Yes |
| CSV export | No (copy a table row only) | Yes |
| Saved tag sets / views per connection | No | Yes |

Rationale:

- Community's free tier today is "clients of the common protocols, no
  limits" (Modbus, MQTT, OPC UA). The historian fits that model: limits on
  depth, not on breadth. An engineer can always check a few tags from the
  last week on any historian, which is the common troubleshooting question and
  what draws people to the app.
- Multi-tag analysis, long ranges, export and comparison against live
  values are the work an integrator or reliability engineer pays for.
  Compare-with-live is also what no other tool offers.
- Limiting backends instead (for example AVEVA Pro-only) would be simpler to
  explain, but it would make Community useless at exactly the sites that
  have the most budget.

How it fits the current code (`vt-store/src/lib.rs`, `vt-app/src/model/licence.rs`):

- Add `Protocol::Historian` to `is_free`, so opening a historian connection
  is `Feature::FreeClient`.
- Add `Feature::HistorianPro` (not free). `Licence::allows` already answers
  `feature.free() || self.pro_features()`, so the trial, Pro, the fallback
  and the legacy unlock get it with no other change.
- `model/historian.rs` checks `allows(Feature::HistorianPro)` before:
  - a read with more than three tags or a start older than 7 days;
  - compare;
  - export.

  A refusal opens the upsell sheet with a new
  `Upsell::Historian(what)` that says which limit was hit.
- The licence test matrix in `model/licence.rs` gains the new feature.

## 5. Test setup

**Unit tests (every CI run, no Docker)**

- Each SQL template, rendered per dialect, is checked against expected text,
  and the SELECT-only rule is tested.
- The bucket ladder, the merge of buckets split across partitions, and the
  quality mapping.
- The Ignition driver against the **rusqlite demo historian**: Ignition's
  tables in an in-memory SQLite database, with three partitions, a retired
  tag id and gaps. The same database backs the app's demo scenario, so the
  CI screenshots cover the historian views.
- The engine session end to end against the demo driver: read, chunking,
  cancel and export. This follows the BLE `Central` trait pattern.

**Integration tests (Linux Docker, new CI job)**

The Tools workflow runs on macOS and Windows only, and GitHub's macOS
runners have no Docker. So this adds an `ubuntu-latest` job, `historian`,
that runs `cargo test -p mt-historian --features it` against
`apps/voltrus-tools/tests/historian/docker-compose.yml`:

```yaml
services:
  timescale:            # Timescale + plain Postgres tests (plain = same server, a normal table)
    image: timescale/timescaledb:latest-pg16
    environment: { POSTGRES_PASSWORD: test }
    volumes: [./timescale/init.sql:/docker-entrypoint-initdb.d/init.sql]   # narrow + wide tables, a continuous aggregate
  ignition-pg:          # Ignition-shaped fixtures: sqlth_* + sqlt_data_1_YYYY_MM, recorded from the real gateway below
    image: postgres:16
    volumes: [./ignition/pg-fixture.sql:/docker-entrypoint-initdb.d/init.sql]
  ignition-mysql:
    image: mysql:8.4
    volumes: [./ignition/mysql-fixture.sql:/docker-entrypoint-initdb.d/init.sql]
  mssql:                # Ignition-on-SQL-Server fixture and the AVEVA Runtime fixture
    image: mcr.microsoft.com/mssql/server:2022-latest
    environment: { ACCEPT_EULA: "Y", MSSQL_SA_PASSWORD: "Test-pass-1" }
    # init: a one-shot sqlcmd container runs ignition/mssql-fixture.sql and aveva/runtime-fixture.sql
```

- **AVEVA fixture.** The real `History` is an OLE DB extension table that
  can't be installed without AVEVA. The fixture `Runtime` database is
  therefore plain SQL Server objects with the same names and columns: `_Tag`
  with views `Tag`, `AnalogTag`, `StringTag` and `EngineeringUnit`, and
  `History`, `Live` and `AnalogSummaryHistory` as tables. `History` holds
  rows **recorded from a real AVEVA Historian**, one set per
  (`wwRetrievalMode`, `wwResolution`/`wwCycleCount`) the driver sends, with
  those columns stored. A `WHERE wwRetrievalMode = 'BestFit' AND
  wwCycleCount = 800` then selects the recorded answer with the same SQL the
  driver sends to a real system. The fixture tests parsing, quality,
  pagination, time zone handling and SQL validity. It does not test AVEVA's
  retrieval maths. The rows come from a one-off recording script
  (`aveva/record.ps1`, run at a site that has AVEVA). Until then, the driver
  is tested with hand-written rows taken from the Retrieval Guide's
  examples.
- The `mssql` image is x86-64 only. It is fine on the CI runner and on the
  Linux box, but needs emulation on Apple Silicon.

**Manual and nightly (not on every PR)**

A real Ignition gateway runs in `tests/historian/ignition/compose.yml`:

- Image `inductiveautomation/ignition:8.1` (8.3 later), `ACCEPT_IGNITION_EULA=Y`,
  `GATEWAY_ADMIN_PASSWORD`, `IGNITION_EDITION=standard`.
- Started with `-r /restore.gwbk`. That gateway backup, kept in the repo,
  holds a Postgres database connection and SQL historian provider, plus a
  few tags: a sine, a ramp, a boolean, a string and a memory tag for
  deadband tests. The backup only restores on a fresh container (Ignition
  Docker docs,
  <https://www.docs.inductiveautomation.com/docs/8.1/platform/docker-image>).
- Without a licence the gateway runs in trial mode. Trial mode needs a reset
  from the gateway page every 2 hours. That is general Ignition behaviour
  and was not re-checked for this note.

This setup does two jobs. It records the Ignition fixtures above, and it is
the manual test before a release: compare-with-live against an OPC UA
connection to the same gateway's OPC UA server. The 2 GB image and the trial
timer make it a poor fit for per-PR CI.

## 6. Estimate

In developer-days for one developer who knows the codebase:

| Milestone | Days | Notes |
| --- | --- | --- |
| `mt-historian` base: connect, TLS, auth, type mapping (from the TUIs), dialects | 4 | Plus MySQL, which the TUIs never had |
| Ignition driver (search, browse, ids, partitions, raw, seed, buckets, latest) | 4 | |
| AVEVA driver | 3 | Without a real system: plus 1–2 d at the first site |
| Timescale / Postgres mapping driver | 3 | Narrow and wide, timescale detection |
| vt-protocol spec, commands, events; engine session (two connections, cancel, timeouts, paging, traffic, export) | 5 | |
| Connection editor, vault secret, Test/Info | 3 | |
| Tag picker (search, browse, retired) and Points view | 3 | |
| Range bar, chart in range mode (absolute axis, cursor, zoom), Follow | 4 | The chart changes in vt-ui also help the live trend |
| Table (virtualised, raw/step) and Device view | 2 | |
| Licence split, upsell, tests | 1.5 | |
| Compare with live (picker, series, Δ statistics, longer live retention) | 4 | |
| CSV export | 1.5 | |
| Tests: demo SQLite historian, fixtures, compose, Linux CI job, Ignition gwbk | 6 | |
| Docs, demo scenario and screenshots, release note | 2 | |
| **Total** | **≈ 46** | About 9–10 weeks; add 20 % if MySQL and AVEVA auth surprise |

**Phases**

- **Phase 1 (≈ 40 days, about 8 weeks):** everything above except the AVEVA
  driver, with Ignition 8.1 and 8.3 on Postgres, SQL Server and MySQL (+2 d
  for MySQL is already in the base line), and Timescale/Postgres. The vault
  secret comes from 1.1.2, so "Connection editor, vault secret" shrinks by
  about half a day. Order inside phase 1: Ignition on Postgres end to end
  (driver, session, editor, picker, chart) as the first PR; then the table
  and export; then MySQL and SQL Server for Ignition; then Timescale; then
  compare-with-live.
- **Phase 2 (≈ 4–5 days):** the AVEVA driver (3 d) and its fixtures and
  tests, released as Beta; plus 1–2 d at the first real site if one turns up.

**Risks**

- **No AVEVA system to test against.** The whole AVEVA driver rests on 2020
  documentation and the open points listed above. Recording at a site is the
  mitigation; without it, AVEVA should ship labelled Beta, like FANUC and
  SECS/GEM.
- **Windows authentication.** AVEVA and many SQL Servers at plants allow
  only Windows logins. Tiberius has NTLM (`winauth` feature) and Kerberos
  (`integrated-auth-gssapi` on Unix), but how well they work across
  platforms, and on macOS in particular, is unverified. If they don't, Mac
  users at such sites can't connect.
- **tiberius upkeep.** Releases are infrequent and it has no cancel API.
  Check the current state before committing to it. The fallback is a
  maintained TDS crate, or ODBC, which adds a system dependency.
- **Ignition variants.** Partition naming, the unpartitioned table, 8.3's
  changes and the quality codes are taken from 8.1 docs. Recording from both
  8.1 and 8.3 gateways covers most of this.
- **Big historians.** Tag lists with millions of rows, and slow or
  unindexed custom Timescale tables. Search-only mode, limits, timeouts and
  the Traffic view keep the app responsive, but some queries will still be
  slow on the server.
- **Clock and timestamp semantics in compare.** Live samples carry Tools'
  receive time, and historian rows carry the source's or the gateway's time.
  The lag figure shows the skew but does not remove it.

## Build status

Phase 1, as built:

- `crates/mt-historian`: the `Historian` trait, a read-only SQL layer (`db::Db`: PostgreSQL over
  tokio-postgres, MySQL 8 / MariaDB 10.2+ over mysql_async, SQL Server 2012+ over tiberius 0.13, all
  with rustls), the Ignition driver on all three, and the Timescale / PostgreSQL mapping driver.
- The demo historian (`mt_historian::demo`): an Ignition database generated in a SQLite file
  (rusqlite, bundled) on first use, 30 days of seven tag ids (pressure, running, level, mode,
  temperature, and a flow tag renamed half-way) with a gap and a stretch of Bad quality. Values are
  functions of time plus deterministic noise, so one end time always gives the same file (stable
  screenshots). The engine opens it for `HistorianDbKind::Demo`, in the spec's `database` folder or a
  folder in the system's temporary directory.
- CSV export (`mt_historian::export`, `HistorianRequest::Export`): RFC 4180 (CRLF, quoting), UTF-8 without
  a BOM, one row per sample (`tag, time_utc, [time_<zone>], value, good, quality`) or per bucket. The
  engine streams the read straight into `.<name>.part` next to the chosen path and renames it when
  complete; a failed or cancelled export leaves nothing behind. Display zone: `local` or an IANA name
  (chrono-tz). Exports run in the read slot, so a new read cancels an export and the reverse.
- vt-protocol and vt-engine: the session (`SessionSpec::HistorianClient`, `Command::Historian`,
  `EventKind::Historian`), behind a Cargo feature, `historian`, which vt-app enables;
  `Protocol::Historian` is in `Protocol::ALL` with it.
- The screens (`vt-app/src/model/historian.rs`, `views/historian.rs`, the editor in
  `views/editor/historian.rs`, the form in `vt-app-core/src/forms/historian.rs`): the editor with
  Test connection (`HistorianRequest::Probe`, answered under a request id without a session), the
  tag picker beside the picked tags in the Points view, the Trend view in range mode with the table
  below, the Device view, compare with live, CSV export and saved tag sets (kept in the spec's
  `tag_sets`). The chart changes are in `vt-ui::chart` (`trend_chart_with`, `ChartOptions`: absolute
  ticks, cursor, zoom selection; dashed and scaled series; shared lanes).
- The licence split as in section 4: `Feature::HistorianPro`, `Upsell::Historian(limit)`, and the
  gate refuses a Community read past 3 tags or 7 days and any Community export as well.
- Demo scenarios `historian-points`, `-trend`, `-compare`, `-editor`, `-upsell` in the screenshots.
  The demo's clock is fixed (`HistorianSpec::demo_end_ms`) for stable captures; without a fixed end
  the demo goes on storing new samples every 5 s while connected (`mt_historian::demo::extend`), so
  Follow and compare work on it.
- The demo line's PLC: a Modbus simulator template the template list doesn't offer
  (`vt_engine::templates::HISTORIAN_DEMO_LINE`, started by `AppModel::start_historian_line`) whose
  two registers follow `mt_historian::demo::pump_pressure` and `tank_level`, the functions the demo
  historian stores for `Line1/Pump1/Pressure` and `Line1/Tank1/Level`. Comparing the two shows a
  historian that stores what the PLC says: within 0.2 bar, the change over the historian's 30 s
  storage interval. The `historian-compare` scenario runs it on a demo clock
  (`vt_engine::set_demo_clock`: the engine's and the app's clock start at 2026-12-01 12:00 UTC), so
  the capture never depends on the time of day.
- Tests: unit tests in ci.yml; the Docker integration tests and the feature build in
  `.github/workflows/historian.yml` (Linux). The Ignition cases (`tests/common/ignition.rs`) run
  unchanged on every database: PostgreSQL 16, MySQL 8.4, MariaDB 11.4 and SQL Server 2022.
  Interaction tests (`vt-app/src/ui_tests.rs`, source builds) drive the screens in gpui test windows
  with the real engine and the demo historian: tag picking and search with Community's limit, the
  presets, drag to zoom, the cursor and stepping, Follow, CSV export through the save panel, saved
  tag sets, and compare with the demo line (they must agree), each Pro feature's upsell in
  Community.

Left: phase 2, the AVEVA driver (Beta).

### Tested against a real gateway

2026-12-06, on the Linux box: Ignition **8.3.11** (`inductiveautomation/ignition:8.3`, trial) with
SQL tag history (a database connection plus an SQL historian provider, not the Core historian) to
**PostgreSQL 16** (10-minute partitions) and to **MariaDB 11.4** (15-minute partitions), logging
six registers of a Modbus TCP simulator (analog values changing every second, booleans, an Int4
counter) and two memory tags, on change, for 21 minutes. Setup and notes: the SCADA comparison
lab, `products/ignition/NOTES.md` ("SQL tag history for Voltrus Tools").

| | PostgreSQL 16 | MariaDB 11.4 |
| --- | --- | --- |
| Test connection, tag count, providers | ✓ | ✓ |
| Tag picker: search, folder tree (`hist/pg/…`, lower case as Ignition writes it), retired tags | ✓ | ✓ |
| Latest values | ✓ (after the fix below) | ✓ (after the fix below) |
| Range chart, raw and Step (bucketed); Step means and counts equal the SQL | ✓ | ✓ |
| Reads across 2–3 partitions; seeds from the previous partition | ✓ | ✓ |
| Quality: 192 Good, 0 Bad (a lost device connection is one Bad row, then a gap) | ✓ | ✓ |
| Renamed tag: old path retired, new path from the rename | ✓ | ✓ |
| Compare with live, same Modbus register read by Tools | ✓ turbidity: 100 % within ±1 NTU, mean \|Δ\| 0.07 | ✓ flow: 100 % within ±20 m³/h, mean \|Δ\| 0.44 |
| CSV export (engine writer on the real rows) | ✓ | ✓ |

What broke and was fixed: every read came back empty (Points showed each tag Bad with no value)
because the driver looked for partitions under the tag provider's `sqlth_drv` id; 8.3 keeps them
under the gateway's provider-less row (above). Test connection also showed the newest partition's
planned end as the newest stored time; it now reads the newest row. And the chart dropped the seed
(the row in force at the range's start, which lies before it): Ignition logs on change, so a pump
state not stored within a 15-minute range showed no line at all. The seed is now drawn at the range's
start. The seed also looked back only two partitions; with 15-minute partitions a pump state stored
an hour earlier was missed, so it now looks back up to 24, stopping once every tag has one. Booleans are stored as integers (`datatype` 0), so the picker lists them as `int`.

Coverage in CI: `record-real.py` dumped both databases as the gateway created them into
`tests/historian/ignition/real-pg.sql` and `real-mysql.sql` (database `ignition_real`; the MySQL
one also loads on MySQL 8.4), and `crates/mt-historian/tests/ignition_real.rs` checks every read
against those rows. `tests/ignition_live.rs` runs the same checks against a database a gateway is
writing to (`HISTORIAN_IT_LIVE=postgres://…`).

Not tested against a real gateway: Ignition 8.1, Ignition on SQL Server, MySQL (as opposed to
MariaDB) written by the gateway, and an unpartitioned provider.

Differences from this note, decided while building:

- Integration tests are gated by `HISTORIAN_IT=1`, not a cargo feature `it`.
- Read-only and the statement timeout are set with `SET` after connecting, not the startup
  `options` (some connection poolers refuse them).
- The Ignition templates are one dialect-parameterised module (`ignition/sql.rs`), not one file per
  database.
- Partition tables are inlined unquoted after validation, so PostgreSQL folds them to lower case
  as Ignition creates them.
- `time_bucket` gets an explicit epoch origin: its default origin (2000-01-03) shifts buckets
  that don't divide a week.
- One read runs per session; a new read or `Cancel` aborts it and cancels the statement.
- The password is one more connection secret (slot `historian.password` in vt-app-core's `secrets`,
  behind vt-app-core's `historian` feature), so the vault that 1.1.2 brought for every protocol keeps
  it: the workspace file holds only the connection's vault key, synced profiles list the slot without
  the value, a failed vault write keeps it in the owner-only file until a later save, and a missing
  item asks for it again. The spec's `password` field is therefore serialisable like the other
  protocols' (empty, it is left out), not `serde(skip)`.
- One connection settings type, `db::DbConfig`, for every database (`PgConfig` is its old name).
- MySQL has only positional `?` parameters: the templates keep `$n` and `MysqlDb` rewrites them,
  repeating a parameter a template uses twice. The ids of a read bind each path (`IN ($4, $5, …)`)
  instead of a PostgreSQL array, so the template is the same everywhere.
- MySQL's read-only session is `SET SESSION TRANSACTION READ ONLY`; the timeout is
  `max_execution_time` on MySQL and `max_statement_time` on MariaDB (told apart by `VERSION()`); the
  session time zone is UTC, so `DATETIME` values read as UTC. Cancel is `KILL QUERY <id>` from a
  short-lived second connection with the same login (a user may kill their own statements).
  MySQL 5.7 is not supported: the seed and latest-value queries need window functions.
- TLS on MySQL trusts the system store plus the webpki roots and the CA file.
- SQL Server: tiberius 0.13 has a cancel call after all (`cancel_query`, a TDS Attention), so cancel
  and the client-side query timeout stop the batch on the server; only when the Attention is not
  acknowledged within 5 s is the connection dropped (and reopened by the next statement). A statement
  whose future was dropped (the engine aborts a read's task before cancelling) leaves the connection
  marked dirty: the cancel handle, or else the next statement, sends the Attention first. The session
  asks for read-only application intent (followed once if an availability group routes it), runs at
  `READ COMMITTED`, and placeholders are `@Pn`; limits are `OFFSET 0 ROWS FETCH NEXT n ROWS ONLY`,
  which also limits a whole `UNION`. TLS "off" still encrypts the login, as SQL Server requires.
- SQL Server logins only. Windows (NTLM) and Kerberos logins are **not supported yet**: tiberius has
  them (`winauth` on Windows, `sspi-rs` NTLM on Unix, `integrated-auth-gssapi`), but there is no
  domain-joined SQL Server to test against. This is the main gap for plants that allow only Windows
  logins (see Risks).
- The Ignition cases run on hand-written fixtures; rows recorded from a real 8.3 gateway are a
  second fixture (see [Tested against a real gateway](#tested-against-a-real-gateway)). Nothing has
  been recorded from 8.1 or from Ignition on SQL Server.
- Screens: the table's Step mode reads buckets (their plain means), the same on every backend; the
  Timescale column fields are text fields (Test reports a missing column) rather than dropdowns
  filled from `information_schema`; export writes the long format with a local-time column (no
  wide format yet); the historian's demo is free (it runs no simulator); compare's Δ figures use
  the chart's samples (two per pixel, near raw for short Follow windows).

## Room for later backends

The `Historian` trait (search, browse, read raw, read buckets, latest, info)
assumes no SQL. An InfluxDB driver (Flux or InfluxQL/SQL over HTTP) and a PI
Web API driver (`/streams/{webId}/recorded`, `/interpolated`, `/plot`, which
already returns per-pixel min/max) fit behind it. Each needs:

- a new `HistorianBackend` variant;
- an editor section;
- a bearer token or basic auth in the same vault item.

The PI `/plot` call maps directly onto the bucket read. Quality fields go
into the same raw-code plus Good/Bad mapping.

## Open questions for the owner

All six were answered on 2026-12-05; see [Owner decisions](#owner-decisions-2026-12-05).
