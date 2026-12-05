//! Statements for a mapped TimescaleDB / PostgreSQL table.
//!
//! Every table and column name comes from the mapping, passed [`valid_ident`](crate::db::valid_ident)
//! when the mapping was resolved, and is quoted. Tag names, times and the time zone are bind
//! parameters; bucket widths and row limits are numbers the engine produced.

use crate::db::{Dialect, Param, Statement};

/// How the time column stores time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeKind {
    /// `timestamp with time zone`.
    TimestampTz,
    /// `timestamp without time zone`, in the mapping's zone.
    Timestamp,
    /// An integer of epoch seconds.
    EpochSeconds,
    /// An integer of epoch milliseconds.
    EpochMillis,
}

const EPOCH: &str = "TIMESTAMPTZ '1970-01-01 00:00:00+00'";

/// How buckets are computed for timestamp columns (integer epochs always use integer division).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BucketFn {
    /// TimescaleDB's `time_bucket`.
    TimeBucket,
    /// `date_bin` (PostgreSQL 14+).
    DateBin,
    /// `date_trunc` for whole units (second, minute, hour, day), epoch arithmetic otherwise
    /// (PostgreSQL before 14).
    DateTrunc,
}

/// The tag column's type, which decides how keys are bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKind {
    Int,
    Text,
}

/// A table or column, already checked, quoted for SQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ident(pub String);

/// The resolved shape of the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    /// One row per sample.
    Narrow {
        tag: Ident,
        tag_kind: TagKind,
        value: Ident,
        /// The value column is boolean (cast through int for aggregates).
        value_bool: bool,
        quality: Option<(Ident, Vec<String>)>,
    },
    /// One row per time, one numeric column per tag.
    Wide,
}

/// Everything the statements need about the mapped table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// `"schema"."table"`
    pub table: String,
    /// The table name for Traffic summaries.
    pub label: String,
    pub time: Ident,
    pub time_kind: TimeKind,
    /// For [`TimeKind::Timestamp`].
    pub zone: String,
    pub layout: Layout,
    pub bucket_fn: BucketFn,
}

/// Bind parameters, numbered as they are added.
#[derive(Debug, Default)]
struct Binds {
    d: Option<Dialect>,
    list: Vec<Param>,
}

impl Binds {
    fn new(d: Dialect) -> Self {
        Binds {
            d: Some(d),
            list: Vec::new(),
        }
    }

    fn push(&mut self, p: Param) -> String {
        self.list.push(p);
        self.d.unwrap_or(Dialect::Postgres).param(self.list.len())
    }
}

/// The tags of a read: keys of a narrow table, or the column names of a wide one.
pub enum Tags<'a> {
    Keys(&'a [String]),
    /// Quoted columns (with whether each is boolean) and their names.
    Columns(&'a [(Ident, bool)], &'a [String]),
}

impl Source {
    fn col(&self, c: &Ident) -> String {
        format!("s.{}", c.0)
    }

    /// The time column as `timestamptz`.
    fn ts(&self, b: &mut Binds, zone: &mut Option<String>) -> String {
        let t = self.col(&self.time);
        match self.time_kind {
            TimeKind::TimestampTz => t,
            TimeKind::Timestamp => {
                let z = zone
                    .get_or_insert_with(|| b.push(Param::Text(self.zone.clone())))
                    .clone();
                format!("({t} AT TIME ZONE {z})")
            }
            TimeKind::EpochSeconds => format!("to_timestamp({t})"),
            TimeKind::EpochMillis => format!("to_timestamp({t} / 1000.0)"),
        }
    }

    /// The time column as epoch milliseconds.
    fn ms(&self, b: &mut Binds, zone: &mut Option<String>) -> String {
        let t = self.col(&self.time);
        match self.time_kind {
            TimeKind::EpochSeconds => format!("({t} * 1000)::bigint"),
            TimeKind::EpochMillis => format!("{t}::bigint"),
            _ => format!(
                "floor(extract(epoch FROM {}) * 1000)::bigint",
                self.ts(b, zone)
            ),
        }
    }

    /// `t >= start` / `t < end` on the column itself, so indexes and chunk exclusion apply.
    fn bound(&self, b: &mut Binds, zone: &mut Option<String>, op: &str, ms: i64) -> String {
        let t = self.col(&self.time);
        match self.time_kind {
            TimeKind::TimestampTz => format!("{t} {op} {}", b.push(Param::Time(ms))),
            TimeKind::Timestamp => {
                let p = b.push(Param::Time(ms));
                let z = zone
                    .get_or_insert_with(|| b.push(Param::Text(self.zone.clone())))
                    .clone();
                format!("{t} {op} ({p} AT TIME ZONE {z})")
            }
            // Seconds: `t >= ceil(start)` and `t < ceil(end)` select exactly the seconds in [start, end).
            TimeKind::EpochSeconds => format!(
                "{t} {op} {}",
                b.push(Param::Int(
                    ms.div_euclid(1000) + i64::from(ms.rem_euclid(1000) != 0)
                ))
            ),
            TimeKind::EpochMillis => format!("{t} {op} {}", b.push(Param::Int(ms))),
        }
    }

    /// `FROM` and the tag filter, with the tag and the value as columns `tag` and `v` of the result.
    fn from(&self, b: &mut Binds, tags: &Tags<'_>) -> (String, String, String, String) {
        match (&self.layout, tags) {
            (
                Layout::Narrow {
                    tag,
                    tag_kind,
                    value,
                    ..
                },
                Tags::Keys(keys),
            ) => {
                let list = match tag_kind {
                    TagKind::Int => {
                        Param::IntList(keys.iter().filter_map(|k| k.parse().ok()).collect())
                    }
                    TagKind::Text => Param::TextList(keys.to_vec()),
                };
                let p = b.push(list);
                (
                    format!("FROM {} s", self.table),
                    format!("{} = ANY({p})", self.col(tag)),
                    format!("{}::text", self.col(tag)),
                    self.col(value),
                )
            }
            (Layout::Wide, Tags::Columns(cols, names)) => {
                let values: Vec<String> = cols
                    .iter()
                    .zip(names.iter())
                    .map(|((c, boolean), name)| {
                        let cast = if *boolean {
                            "::int::float8"
                        } else {
                            "::float8"
                        };
                        format!(
                            "({}, {}{cast})",
                            b.push(Param::Text(name.clone())),
                            self.col(c)
                        )
                    })
                    .collect();
                (
                    format!(
                        "FROM {} s\nCROSS JOIN LATERAL (VALUES {}) u(tag, v)",
                        self.table,
                        values.join(", ")
                    ),
                    "u.v IS NOT NULL".into(),
                    "u.tag::text".into(),
                    "u.v".into(),
                )
            }
            // A mismatch is a bug in the caller; produce a statement that returns nothing.
            _ => (
                format!("FROM {} s", self.table),
                "FALSE".into(),
                "NULL::text".into(),
                "NULL".into(),
            ),
        }
    }

    fn quality(&self) -> Option<&(Ident, Vec<String>)> {
        match &self.layout {
            Layout::Narrow { quality, .. } => quality.as_ref(),
            Layout::Wide => None,
        }
    }

    /// Raw samples. Columns: `tag`, `at` (ms), `v`, `q` (text or NULL).
    pub fn raw(
        &self,
        d: Dialect,
        tags: &Tags<'_>,
        start_ms: i64,
        end_ms: i64,
        max_rows: Option<u64>,
    ) -> Statement {
        let mut b = Binds::new(d);
        let mut zone = None;
        let (from, filter, tag, v) = self.from(&mut b, tags);
        let at = self.ms(&mut b, &mut zone);
        let lo = self.bound(&mut b, &mut zone, ">=", start_ms);
        let hi = self.bound(&mut b, &mut zone, "<", end_ms);
        let q = self
            .quality()
            .map(|(c, _)| format!("{}::text", self.col(c)))
            .unwrap_or_else(|| "NULL::text".into());
        let mut sql = format!(
            "SELECT {tag} AS tag, {at} AS at, {v} AS v, {q} AS q\n{from}\nWHERE {filter} AND {lo} AND {hi}\nORDER BY 1, {}",
            self.col(&self.time)
        );
        if let Some(n) = max_rows {
            sql.push_str(&format!("\nLIMIT {n}"));
        }
        Statement::new(
            format!("SELECT {} · {} tags", self.label, tags.len()),
            sql,
            b.list,
        )
    }

    /// Each tag's newest sample in `[since_ms, before_ms)`. Columns as [`Source::raw`].
    pub fn latest(
        &self,
        d: Dialect,
        tags: &Tags<'_>,
        since_ms: i64,
        before_ms: Option<i64>,
    ) -> Statement {
        let mut b = Binds::new(d);
        let mut zone = None;
        let (from, filter, tag, v) = self.from(&mut b, tags);
        let at = self.ms(&mut b, &mut zone);
        let mut lo = self.bound(&mut b, &mut zone, ">=", since_ms);
        if let Some(before) = before_ms {
            lo = format!("{lo} AND {}", self.bound(&mut b, &mut zone, "<", before));
        }
        let q = self
            .quality()
            .map(|(c, _)| format!("{}::text", self.col(c)))
            .unwrap_or_else(|| "NULL::text".into());
        let sql = format!(
            "SELECT DISTINCT ON (1) {tag} AS tag, {at} AS at, {v} AS v, {q} AS q\n{from}\nWHERE {filter} AND {lo}\n\
             ORDER BY 1, {} DESC",
            self.col(&self.time)
        );
        Statement::new(
            format!("SELECT {} · latest · {} tags", self.label, tags.len()),
            sql,
            b.list,
        )
    }

    /// The bucket start, as `timestamptz` (timestamp columns) or epoch ms (integer columns).
    fn bucket(&self, b: &mut Binds, zone: &mut Option<String>, width_ms: i64) -> String {
        match self.time_kind {
            TimeKind::EpochSeconds | TimeKind::EpochMillis => {
                let ms = self.ms(b, zone);
                format!("(floor({ms} / {width_ms}.0) * {width_ms})::bigint")
            }
            TimeKind::TimestampTz | TimeKind::Timestamp => {
                let ts = self.ts(b, zone);
                let interval = format!("INTERVAL '{width_ms} milliseconds'");
                let start = match self.bucket_fn {
                    // time_bucket's default origin is 2000-01-03; buckets everywhere else start at the epoch.
                    BucketFn::TimeBucket => format!("time_bucket({interval}, {ts}, {EPOCH})"),
                    BucketFn::DateBin => format!("date_bin({interval}, {ts}, {EPOCH})"),
                    BucketFn::DateTrunc => match width_ms {
                        1_000 => format!("date_trunc('second', {ts})"),
                        60_000 => format!("date_trunc('minute', {ts})"),
                        3_600_000 => format!("date_trunc('hour', {ts})"),
                        86_400_000 => format!("date_trunc('day', {ts})"),
                        _ => {
                            let s = width_ms as f64 / 1000.0;
                            format!("to_timestamp(floor(extract(epoch FROM {ts}) / {s}) * {s})")
                        }
                    },
                };
                format!("floor(extract(epoch FROM {start}) * 1000)::bigint")
            }
        }
    }

    /// Min / max / mean / count per bucket. Columns: `tag`, `bucket`, `lo`, `hi`, `mean`, `n`,
    /// `not_good` (NULL without a quality column), `first_at`, `last_at`.
    pub fn buckets(
        &self,
        d: Dialect,
        tags: &Tags<'_>,
        start_ms: i64,
        end_ms: i64,
        width_ms: i64,
    ) -> Statement {
        let mut b = Binds::new(d);
        let mut zone = None;
        let (from, filter, tag, v) = self.from(&mut b, tags);
        let v = match &self.layout {
            Layout::Narrow {
                value_bool: true, ..
            } => format!("{v}::int::float8"),
            _ => format!("{v}::float8"),
        };
        let bucket = self.bucket(&mut b, &mut zone, width_ms);
        let at = self.ms(&mut b, &mut zone);
        let not_good = match self.quality() {
            Some((c, good)) => {
                let p = b.push(Param::TextList(good.clone()));
                format!(
                    "SUM(CASE WHEN {}::text = ANY({p}) THEN 0 ELSE 1 END)",
                    self.col(c)
                )
            }
            None => "NULL::bigint".into(),
        };
        let lo = self.bound(&mut b, &mut zone, ">=", start_ms);
        let hi = self.bound(&mut b, &mut zone, "<", end_ms);
        let sql = format!(
            "SELECT {tag} AS tag, {bucket} AS bucket,\n       MIN({v}) AS lo, MAX({v}) AS hi, AVG({v}) AS mean, COUNT(*) AS n,\n       \
             {not_good} AS not_good, MIN({at}) AS first_at, MAX({at}) AS last_at\n{from}\nWHERE {filter} AND {lo} AND {hi}\n\
             GROUP BY 1, 2\nORDER BY 1, 2"
        );
        Statement::new(
            format!(
                "SELECT {} · {} tags · {} s buckets",
                self.label,
                tags.len(),
                width_ms / 1000
            ),
            sql,
            b.list,
        )
    }

    /// Oldest and newest time. Columns: `first`, `last` (ms).
    pub fn span(&self, d: Dialect) -> Statement {
        let mut b = Binds::new(d);
        let mut zone = None;
        let t = self.col(&self.time);
        // MIN/MAX on the column itself use its index; the conversion runs on the result.
        let conv = |b: &mut Binds, zone: &mut Option<String>, agg: &str| -> String {
            let inner = format!("(SELECT {agg}({t}) FROM {} s)", self.table);
            match self.time_kind {
                TimeKind::TimestampTz => {
                    format!("floor(extract(epoch FROM {inner}) * 1000)::bigint")
                }
                TimeKind::Timestamp => {
                    let z = zone
                        .get_or_insert_with(|| b.push(Param::Text(self.zone.clone())))
                        .clone();
                    format!("floor(extract(epoch FROM ({inner} AT TIME ZONE {z})) * 1000)::bigint")
                }
                TimeKind::EpochSeconds => format!("({inner} * 1000)::bigint"),
                TimeKind::EpochMillis => format!("{inner}::bigint"),
            }
        };
        let first = conv(&mut b, &mut zone, "MIN");
        let last = conv(&mut b, &mut zone, "MAX");
        Statement::new(
            format!("SELECT {} · span", self.label),
            format!("SELECT {first}, {last}"),
            b.list,
        )
    }

    /// Distinct tags of a narrow table without a tag table: a loose index scan over the rows since
    /// `since_ms`, at most `cap` tags, then the `LIKE`. Columns: `tag`.
    pub fn distinct_tags(
        &self,
        d: Dialect,
        pattern: &str,
        since_ms: i64,
        cap: u32,
        max: u32,
    ) -> Option<Statement> {
        let Layout::Narrow { tag, .. } = &self.layout else {
            return None;
        };
        let mut b = Binds::new(d);
        let mut zone = None;
        let lo = self.bound(&mut b, &mut zone, ">=", since_ms);
        let tag = self.col(tag);
        let like = b.push(Param::Text(pattern.to_string()));
        let sql = format!(
            "WITH RECURSIVE t(tag, n) AS (\n  \
             (SELECT {tag}, 1 FROM {table} s WHERE {lo} ORDER BY {tag} LIMIT 1)\n  UNION ALL\n  \
             SELECT (SELECT {tag} FROM {table} s WHERE {tag} > t.tag AND {lo} ORDER BY {tag} LIMIT 1), t.n + 1\n  \
             FROM t WHERE t.tag IS NOT NULL AND t.n < {cap}\n)\n\
             SELECT tag::text FROM t WHERE tag IS NOT NULL AND lower(tag::text) LIKE lower({like})\nORDER BY 1\nLIMIT {max}",
            table = self.table
        );
        Some(Statement::new(
            format!("SELECT {} · distinct tags", self.label),
            sql,
            b.list,
        ))
    }
}

impl Tags<'_> {
    fn len(&self) -> usize {
        match self {
            Tags::Keys(k) => k.len(),
            Tags::Columns(c, _) => c.len(),
        }
    }
}

/// Tags from a tag table. Columns: `id` (text), `name`, `unit` (text or NULL).
pub fn tag_table_search(
    d: Dialect,
    table: &str,
    id: &Ident,
    name: &Ident,
    unit: Option<&Ident>,
    pattern: &str,
    max: u32,
) -> Statement {
    let unit = unit
        .map(|u| format!("{}::text", u.0))
        .unwrap_or_else(|| "NULL::text".into());
    let sql = format!(
        "SELECT {id}::text, {name}::text, {unit}\nFROM {table}\nWHERE lower({name}::text) LIKE lower({p})\nORDER BY 2\nLIMIT {max}",
        id = id.0,
        name = name.0,
        p = d.param(1)
    );
    Statement::new(
        "SELECT tag table · search",
        sql,
        vec![Param::Text(pattern.to_string())],
    )
}

/// Names of tag-table ids. Columns: `id` (text), `name`, `unit`.
pub fn tag_table_names(
    d: Dialect,
    table: &str,
    id: &Ident,
    name: &Ident,
    unit: Option<&Ident>,
    ids: Vec<i64>,
) -> Statement {
    let unit = unit
        .map(|u| format!("{}::text", u.0))
        .unwrap_or_else(|| "NULL::text".into());
    let sql = format!(
        "SELECT {id}::text, {name}::text, {unit}\nFROM {table}\nWHERE {id} = ANY({p})",
        id = id.0,
        name = name.0,
        p = d.param(1)
    );
    Statement::new("SELECT tag table · names", sql, vec![Param::IntList(ids)])
}

/// Columns of a table. Columns: `column_name`, `data_type`.
pub fn columns(d: Dialect, schema: &str, table: &str) -> Statement {
    Statement::new(
        format!("SELECT information_schema.columns · {table}"),
        format!(
            "SELECT column_name::text, data_type::text FROM information_schema.columns\n\
             WHERE table_schema = {} AND table_name = {}\nORDER BY ordinal_position",
            d.param(1),
            d.param(2)
        ),
        vec![
            Param::Text(schema.to_string()),
            Param::Text(table.to_string()),
        ],
    )
}

/// The TimescaleDB version, if installed. Columns: `extversion`.
pub fn timescale_version() -> Statement {
    Statement::new(
        "SELECT pg_extension",
        "SELECT extversion::text FROM pg_extension WHERE extname = 'timescaledb'",
        Vec::new(),
    )
}

/// The major server version. Columns: one int.
pub fn server_major() -> Statement {
    Statement::new(
        "SELECT server_version_num",
        "SELECT current_setting('server_version_num')::int / 10000",
        Vec::new(),
    )
}

/// Whether a table is a hypertable. Columns: count.
pub fn is_hypertable(d: Dialect, schema: &str, table: &str) -> Statement {
    Statement::new(
        "SELECT timescaledb_information.hypertables",
        format!(
            "SELECT count(*) FROM timescaledb_information.hypertables\nWHERE hypertable_schema = {} AND hypertable_name = {}",
            d.param(1),
            d.param(2)
        ),
        vec![
            Param::Text(schema.to_string()),
            Param::Text(table.to_string()),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::check_read_only;

    const PG: Dialect = Dialect::Postgres;

    fn narrow(kind: TimeKind, f: BucketFn) -> Source {
        Source {
            table: "\"plant\".\"readings\"".into(),
            label: "plant.readings".into(),
            time: Ident("\"time\"".into()),
            time_kind: kind,
            zone: "Asia/Jakarta".into(),
            layout: Layout::Narrow {
                tag: Ident("\"tag\"".into()),
                tag_kind: TagKind::Text,
                value: Ident("\"value\"".into()),
                value_bool: false,
                quality: Some((Ident("\"quality\"".into()), vec!["192".into()])),
            },
            bucket_fn: f,
        }
    }

    fn wide(kind: TimeKind) -> Source {
        Source {
            layout: Layout::Wide,
            ..narrow(kind, BucketFn::TimeBucket)
        }
    }

    fn keys() -> Vec<String> {
        vec!["pump1.pressure".into(), "tank.level".into()]
    }

    #[test]
    fn narrow_raw_on_timestamptz() {
        let k = keys();
        let s = narrow(TimeKind::TimestampTz, BucketFn::TimeBucket).raw(
            PG,
            &Tags::Keys(&k),
            1_000,
            2_000,
            Some(11),
        );
        assert_eq!(
            s.sql,
            "SELECT s.\"tag\"::text AS tag, floor(extract(epoch FROM s.\"time\") * 1000)::bigint AS at, s.\"value\" AS v, \
             s.\"quality\"::text AS q\nFROM \"plant\".\"readings\" s\n\
             WHERE s.\"tag\" = ANY($1) AND s.\"time\" >= $2 AND s.\"time\" < $3\nORDER BY 1, s.\"time\"\nLIMIT 11"
        );
        assert_eq!(
            s.params,
            vec![
                Param::TextList(k.clone()),
                Param::Time(1_000),
                Param::Time(2_000)
            ]
        );
    }

    #[test]
    fn timestamp_columns_use_the_zone_once() {
        let k = keys();
        let s = narrow(TimeKind::Timestamp, BucketFn::DateBin).raw(
            PG,
            &Tags::Keys(&k),
            1_000,
            2_000,
            None,
        );
        assert!(s.sql.contains(
            "floor(extract(epoch FROM (s.\"time\" AT TIME ZONE $2)) * 1000)::bigint AS at"
        ));
        assert!(
            s.sql.contains(
                "s.\"time\" >= ($3 AT TIME ZONE $2) AND s.\"time\" < ($4 AT TIME ZONE $2)"
            )
        );
        assert_eq!(s.params[1], Param::Text("Asia/Jakarta".into()));
        assert_eq!(s.params.len(), 4);
    }

    #[test]
    fn epoch_bounds() {
        let k = keys();
        let s = narrow(TimeKind::EpochSeconds, BucketFn::TimeBucket).raw(
            PG,
            &Tags::Keys(&k),
            1_500,
            3_000,
            None,
        );
        assert!(s.sql.contains("(s.\"time\" * 1000)::bigint AS at"));
        // [1.5 s, 3 s) holds the whole seconds 2 only: t >= 2 AND t < 3.
        assert_eq!(&s.params[1..], &[Param::Int(2), Param::Int(3)]);
        let s = narrow(TimeKind::EpochSeconds, BucketFn::TimeBucket).raw(
            PG,
            &Tags::Keys(&k),
            -1_500,
            0,
            None,
        );
        assert_eq!(&s.params[1..], &[Param::Int(-1), Param::Int(0)]);
        let s = narrow(TimeKind::EpochMillis, BucketFn::TimeBucket).raw(
            PG,
            &Tags::Keys(&k),
            1_500,
            3_000,
            None,
        );
        assert!(s.sql.contains("s.\"time\"::bigint AS at"));
        assert_eq!(&s.params[1..], &[Param::Int(1_500), Param::Int(3_000)]);
    }

    #[test]
    fn int_tags_bind_ids() {
        let mut src = narrow(TimeKind::TimestampTz, BucketFn::TimeBucket);
        if let Layout::Narrow { tag_kind, .. } = &mut src.layout {
            *tag_kind = TagKind::Int;
        }
        let k = vec!["3".to_string(), "x".to_string(), "17".to_string()];
        let s = src.raw(PG, &Tags::Keys(&k), 0, 1, None);
        assert_eq!(s.params[0], Param::IntList(vec![3, 17]));
    }

    #[test]
    fn wide_unpivots_the_columns() {
        let cols = [
            (Ident("\"pump1_pressure\"".into()), false),
            (Ident("\"running\"".into()), true),
        ];
        let names = ["pump1_pressure".to_string(), "running".to_string()];
        let s = wide(TimeKind::EpochMillis).raw(PG, &Tags::Columns(&cols, &names), 0, 10, None);
        assert_eq!(
            s.sql,
            "SELECT u.tag::text AS tag, s.\"time\"::bigint AS at, u.v AS v, NULL::text AS q\n\
             FROM \"plant\".\"readings\" s\nCROSS JOIN LATERAL (VALUES ($1, s.\"pump1_pressure\"::float8), ($2, s.\"running\"::int::float8)) u(tag, v)\n\
             WHERE u.v IS NOT NULL AND s.\"time\" >= $3 AND s.\"time\" < $4\nORDER BY 1, s.\"time\""
        );
    }

    #[test]
    fn bucket_functions() {
        let k = keys();
        let tags = Tags::Keys(&k);
        let tb =
            narrow(TimeKind::TimestampTz, BucketFn::TimeBucket).buckets(PG, &tags, 0, 1, 60_000);
        assert!(tb.sql.contains("floor(extract(epoch FROM time_bucket(INTERVAL '60000 milliseconds', s.\"time\", TIMESTAMPTZ '1970-01-01 00:00:00+00')) * 1000)::bigint AS bucket"));
        assert!(tb.sql.contains(
            "SUM(CASE WHEN s.\"quality\"::text = ANY($2) THEN 0 ELSE 1 END) AS not_good"
        ));
        assert!(tb.sql.ends_with("GROUP BY 1, 2\nORDER BY 1, 2"));
        let bin =
            narrow(TimeKind::TimestampTz, BucketFn::DateBin).buckets(PG, &tags, 0, 1, 300_000);
        assert!(bin.sql.contains("date_bin(INTERVAL '300000 milliseconds', s.\"time\", TIMESTAMPTZ '1970-01-01 00:00:00+00')"));
        let trunc =
            narrow(TimeKind::TimestampTz, BucketFn::DateTrunc).buckets(PG, &tags, 0, 1, 3_600_000);
        assert!(trunc.sql.contains("date_trunc('hour', s.\"time\")"));
        let odd =
            narrow(TimeKind::TimestampTz, BucketFn::DateTrunc).buckets(PG, &tags, 0, 1, 300_000);
        assert!(
            odd.sql
                .contains("to_timestamp(floor(extract(epoch FROM s.\"time\") / 300) * 300)")
        );
        let epoch =
            narrow(TimeKind::EpochSeconds, BucketFn::TimeBucket).buckets(PG, &tags, 0, 1, 60_000);
        assert!(
            epoch.sql.contains(
                "(floor((s.\"time\" * 1000)::bigint / 60000.0) * 60000)::bigint AS bucket"
            )
        );
        let mut no_q = narrow(TimeKind::TimestampTz, BucketFn::TimeBucket);
        if let Layout::Narrow {
            quality,
            value_bool,
            ..
        } = &mut no_q.layout
        {
            *quality = None;
            *value_bool = true;
        }
        let s = no_q.buckets(PG, &tags, 0, 1, 1_000);
        assert!(s.sql.contains("NULL::bigint AS not_good"));
        assert!(s.sql.contains("MIN(s.\"value\"::int::float8)"));
    }

    #[test]
    fn latest_and_distinct_tags() {
        let k = keys();
        let s = narrow(TimeKind::TimestampTz, BucketFn::TimeBucket).latest(
            PG,
            &Tags::Keys(&k),
            5,
            None,
        );
        assert!(
            s.sql
                .starts_with("SELECT DISTINCT ON (1) s.\"tag\"::text AS tag")
        );
        assert!(s.sql.ends_with(
            "WHERE s.\"tag\" = ANY($1) AND s.\"time\" >= $2\nORDER BY 1, s.\"time\" DESC"
        ));
        let d = narrow(TimeKind::TimestampTz, BucketFn::TimeBucket)
            .distinct_tags(PG, "%pump%", 5, 10_000, 200)
            .expect("narrow");
        assert!(d.sql.starts_with("WITH RECURSIVE t(tag, n) AS ("));
        assert!(d.sql.contains("t.n < 10000"));
        assert_eq!(d.params, vec![Param::Time(5), Param::Text("%pump%".into())]);
        assert!(
            wide(TimeKind::TimestampTz)
                .distinct_tags(PG, "%", 0, 1, 1)
                .is_none()
        );
    }

    #[test]
    fn every_template_is_read_only() {
        let k = keys();
        let cols = [(Ident("\"a\"".into()), false)];
        let names = ["a".to_string()];
        let mut all = Vec::new();
        for kind in [
            TimeKind::TimestampTz,
            TimeKind::Timestamp,
            TimeKind::EpochSeconds,
            TimeKind::EpochMillis,
        ] {
            for f in [BucketFn::TimeBucket, BucketFn::DateBin, BucketFn::DateTrunc] {
                let n = narrow(kind, f);
                let w = Source {
                    layout: Layout::Wide,
                    ..n.clone()
                };
                for (src, tags) in [(&n, Tags::Keys(&k)), (&w, Tags::Columns(&cols, &names))] {
                    all.push(src.raw(PG, &tags, 0, 1, Some(5)));
                    all.push(src.latest(PG, &tags, 0, None));
                    all.push(src.latest(PG, &tags, 0, Some(9)));
                    all.push(src.buckets(PG, &tags, 0, 1, 5_000));
                    all.push(src.span(PG));
                }
                all.extend(n.distinct_tags(PG, "%", 0, 10, 10));
            }
        }
        let (id, name, unit) = (
            Ident("\"id\"".into()),
            Ident("\"name\"".into()),
            Ident("\"unit\"".into()),
        );
        all.push(tag_table_search(
            PG,
            "\"plant\".\"tags\"",
            &id,
            &name,
            Some(&unit),
            "%",
            5,
        ));
        all.push(tag_table_names(
            PG,
            "\"plant\".\"tags\"",
            &id,
            &name,
            None,
            vec![1],
        ));
        all.push(columns(PG, "plant", "readings"));
        all.push(timescale_version());
        all.push(server_major());
        all.push(is_hypertable(PG, "plant", "readings"));
        for s in all {
            assert!(check_read_only(&s.sql).is_ok(), "{}", s.sql);
            let placeholders = (1..=s.params.len()).all(|i| s.sql.contains(&format!("${i}")));
            assert!(placeholders, "{} params, sql:\n{}", s.params.len(), s.sql);
            assert!(
                !s.sql.contains(&format!("${}", s.params.len() + 1)),
                "{}",
                s.sql
            );
        }
    }
}
