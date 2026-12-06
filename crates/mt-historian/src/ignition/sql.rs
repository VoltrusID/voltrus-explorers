//! The Ignition SQL historian's statements, per dialect.
//!
//! Source: Inductive Automation, *Ignition Database Table Reference* (8.1). Tables: `sqlth_te` (tag
//! ids), `sqlth_scinfo` (tag groups), `sqlth_drv` (gateway and provider), `sqlth_partitions` and the
//! data tables `sqlt_data_<drvid>_<yyyy>_<mm>`. Tag ids and partition names are inlined (the engine
//! read them from the database and checked them); everything a person typed is a bind parameter.

use crate::db::{Dialect, Param, Statement, valid_ident};

/// `dataintegrity` of a Good sample.
pub const GOOD: i64 = 192;

/// `CASE tagid WHEN 12 THEN 0 WHEN 13 THEN 0 WHEN 57 THEN 1 END`: one tag path can have several ids
/// (renames and type changes retire the old one), and the read groups by the path's index.
fn tag_case(ids: &[(i64, usize)]) -> String {
    let mut s = String::from("CASE tagid");
    for (id, tag) in ids {
        s.push_str(&format!(" WHEN {id} THEN {tag}"));
    }
    s.push_str(" END");
    s
}

fn id_list(ids: &[(i64, usize)]) -> String {
    ids.iter()
        .map(|(id, _)| id.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Checks a partition table name before it goes into a statement.
pub fn checked_table(name: &str) -> Option<&str> {
    valid_ident(name).then_some(name)
}

fn limit(d: Dialect, n: Option<u64>) -> String {
    match (d, n) {
        (Dialect::Postgres | Dialect::Mysql | Dialect::Sqlite, Some(n)) => format!("\nLIMIT {n}"),
        // After the ORDER BY every limited template has; it limits a whole UNION, unlike TOP.
        (Dialect::Mssql, Some(n)) => format!("\nOFFSET 0 ROWS FETCH NEXT {n} ROWS ONLY"),
        (_, None) => String::new(),
    }
}

fn tags_from(d: Dialect, provider: bool, n: usize) -> String {
    let mut s = String::from(
        "FROM sqlth_te te\nJOIN sqlth_scinfo sc ON sc.id = te.scid\nJOIN sqlth_drv d ON d.id = sc.drvid",
    );
    if provider {
        s.push_str(&format!("\nWHERE d.provider = {}", d.param(n)));
    } else {
        s.push_str("\nWHERE 1 = 1");
    }
    s
}

/// Tags whose path matches a `LIKE` pattern (case-insensitive).
pub fn search(
    d: Dialect,
    pattern: &str,
    provider: Option<&str>,
    include_retired: bool,
    max: u32,
) -> Statement {
    let mut params = vec![Param::Text(pattern.to_string())];
    let mut sql = String::from(
        "SELECT te.id, te.tagpath, te.datatype, d.name, d.provider, sc.drvid, te.retired\n",
    );
    sql.push_str(&tags_from(d, provider.is_some(), 2));
    if let Some(p) = provider {
        params.push(Param::Text(p.to_string()));
    }
    sql.push_str("\n  AND ");
    sql.push_str(&d.like("lower(te.tagpath)", &format!("lower({})", d.param(1))));
    if !include_retired {
        sql.push_str("\n  AND te.retired IS NULL");
    }
    sql.push_str("\nORDER BY d.provider, te.tagpath, te.id DESC");
    sql.push_str(&limit(d, Some(u64::from(max))));
    Statement::new(format!("SELECT sqlth_te · search {pattern}"), sql, params)
}

/// The number of tags (active only unless `include_retired`).
pub fn count_tags(d: Dialect, provider: Option<&str>, include_retired: bool) -> Statement {
    let mut sql = String::from("SELECT count(*)\n");
    sql.push_str(&tags_from(d, provider.is_some(), 1));
    if !include_retired {
        sql.push_str("\n  AND te.retired IS NULL");
    }
    let params = provider
        .map(|p| vec![Param::Text(p.to_string())])
        .unwrap_or_default();
    Statement::new("SELECT sqlth_te · count", sql, params)
}

/// Every tag, for the folder tree.
pub fn browse(d: Dialect, provider: Option<&str>, include_retired: bool) -> Statement {
    let mut sql = String::from(
        "SELECT te.id, te.tagpath, te.datatype, d.name, d.provider, sc.drvid, te.retired\n",
    );
    sql.push_str(&tags_from(d, provider.is_some(), 1));
    if !include_retired {
        sql.push_str("\n  AND te.retired IS NULL");
    }
    sql.push_str("\nORDER BY d.provider, te.tagpath, te.id DESC");
    let params = provider
        .map(|p| vec![Param::Text(p.to_string())])
        .unwrap_or_default();
    Statement::new("SELECT sqlth_te · browse", sql, params)
}

/// Every id of these paths on one driver whose life overlaps `[start, end)`. Columns: `id`, `tagpath`,
/// `datatype`. The paths are bind parameters, one each (a read has a handful of tags).
pub fn ids(d: Dialect, drvid: i64, paths: &[String], start_ms: i64, end_ms: i64) -> Statement {
    let list: Vec<String> = (0..paths.len()).map(|i| d.param(4 + i)).collect();
    let sql = format!(
        "SELECT te.id, te.tagpath, te.datatype\nFROM sqlth_te te\nJOIN sqlth_scinfo sc ON sc.id = te.scid\n\
         WHERE sc.drvid = {p1} AND te.tagpath IN ({list})\n  AND (te.created IS NULL OR te.created < {p3}) AND (te.retired IS NULL OR te.retired >= {p2})\n\
         ORDER BY te.id",
        p1 = d.param(1),
        p2 = d.param(2),
        p3 = d.param(3),
        list = list.join(", "),
    );
    let mut params = vec![Param::Int(drvid), Param::Int(start_ms), Param::Int(end_ms)];
    params.extend(paths.iter().cloned().map(Param::Text));
    Statement::new(
        format!("SELECT sqlth_te · ids of {} tags", paths.len()),
        sql,
        params,
    )
}

/// The drivers whose partitions hold a driver's rows: the driver itself, and the gateway's own
/// `sqlth_drv` row with no provider (`NULL` or `''`). A real 8.3 gateway keys `sqlth_partitions` by
/// that row, while the tags' tag group points at the `<gateway>/<provider>` row.
fn partition_owners(d: Dialect, n: usize) -> String {
    format!(
        "drvid IN (SELECT o.id FROM sqlth_drv o JOIN sqlth_drv t ON o.name = t.name\n  \
         WHERE t.id = {} AND (o.id = t.id OR o.provider IS NULL OR o.provider = ''))",
        d.param(n)
    )
}

/// Raw partitions of a driver overlapping `[start, end)`, oldest first. Columns: `pname`, `start_time`,
/// `end_time`, `flags`.
pub fn partitions(d: Dialect, drvid: i64, start_ms: i64, end_ms: i64) -> Statement {
    let sql = format!(
        "SELECT pname, start_time, end_time, flags FROM sqlth_partitions\n\
         WHERE {owners} AND COALESCE(blocksize, 0) = 0\n  AND start_time < {p3} AND end_time > {p2}\n\
         ORDER BY start_time",
        owners = partition_owners(d, 1),
        p2 = d.param(2),
        p3 = d.param(3),
    );
    Statement::new(
        "SELECT sqlth_partitions · range",
        sql,
        vec![Param::Int(drvid), Param::Int(start_ms), Param::Int(end_ms)],
    )
}

/// Raw partitions of a driver that start before `before_ms`, newest first (seeds and latest values).
pub fn partitions_before(d: Dialect, drvid: i64, before_ms: i64, max: u32) -> Statement {
    let mut sql = format!(
        "SELECT pname, start_time, end_time, flags FROM sqlth_partitions\n\
         WHERE {owners} AND COALESCE(blocksize, 0) = 0 AND start_time < {p2}\n\
         ORDER BY start_time DESC",
        owners = partition_owners(d, 1),
        p2 = d.param(2),
    );
    sql.push_str(&limit(d, Some(u64::from(max))));
    Statement::new(
        "SELECT sqlth_partitions · newest",
        sql,
        vec![Param::Int(drvid), Param::Int(before_ms)],
    )
}

/// Whether a driver has any partition row (none: the unpartitioned table).
pub fn partition_count(d: Dialect, drvid: i64) -> Statement {
    let sql = format!(
        "SELECT count(*) FROM sqlth_partitions WHERE {}",
        partition_owners(d, 1)
    );
    Statement::new(
        "SELECT sqlth_partitions · count",
        sql,
        vec![Param::Int(drvid)],
    )
}

const VALUE_COLUMNS: &str = "t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity";

/// Raw rows of one to three partitions. Columns: `tag` (the index into the read), `tagid`, then
/// [`VALUE_COLUMNS`].
pub fn raw(
    d: Dialect,
    tables: &[&str],
    ids: &[(i64, usize)],
    start_ms: i64,
    end_ms: i64,
    max_rows: Option<u64>,
) -> Statement {
    let case = tag_case(ids);
    let list = id_list(ids);
    let branches: Vec<String> = tables
        .iter()
        .map(|t| {
            format!(
                "SELECT {case} AS tag, tagid, {VALUE_COLUMNS}\nFROM {t}\nWHERE tagid IN ({list}) AND t_stamp >= {p1} AND t_stamp < {p2}",
                p1 = d.param(1),
                p2 = d.param(2)
            )
        })
        .collect();
    let mut sql = branches.join("\nUNION ALL\n");
    sql.push_str("\nORDER BY tag, t_stamp");
    sql.push_str(&limit(d, max_rows));
    Statement::new(
        format!("SELECT {} · {} tags", tables.join(", "), distinct_tags(ids)),
        sql,
        vec![Param::Int(start_ms), Param::Int(end_ms)],
    )
}

/// Each tag's last sample before `before_ms` in one partition. Columns as [`raw`].
pub fn last_before(
    d: Dialect,
    table: &str,
    ids: &[(i64, usize)],
    before_ms: Option<i64>,
) -> Statement {
    let case = tag_case(ids);
    let list = id_list(ids);
    let (cond, params) = match before_ms {
        Some(t) => (
            format!(" AND t_stamp < {}", d.param(1)),
            vec![Param::Int(t)],
        ),
        None => (String::new(), Vec::new()),
    };
    let sql = match d {
        Dialect::Postgres => format!(
            "SELECT DISTINCT ON (tag) {case} AS tag, tagid, {VALUE_COLUMNS}\nFROM {table}\n\
             WHERE tagid IN ({list}){cond}\nORDER BY tag, t_stamp DESC"
        ),
        Dialect::Mysql | Dialect::Mssql | Dialect::Sqlite => format!(
            "SELECT tag, tagid, {VALUE_COLUMNS}\nFROM (\n  SELECT {case} AS tag, tagid, {VALUE_COLUMNS},\n    \
             ROW_NUMBER() OVER (PARTITION BY {case} ORDER BY t_stamp DESC) AS rn\n  FROM {table}\n  \
             WHERE tagid IN ({list}){cond}\n) newest\nWHERE rn = 1\nORDER BY tag"
        ),
    };
    let what = if before_ms.is_some() {
        "seed"
    } else {
        "latest"
    };
    Statement::new(
        format!("SELECT {table} · {what} · {} tags", distinct_tags(ids)),
        sql,
        params,
    )
}

/// Min / max / mean / count per bucket over one to three partitions. Columns: `tag`, `bucket`, `lo`,
/// `hi`, `mean`, `n`, `not_good`, `first_at`, `last_at`.
pub fn buckets(
    d: Dialect,
    tables: &[&str],
    ids: &[(i64, usize)],
    start_ms: i64,
    end_ms: i64,
    bucket_ms: i64,
) -> Statement {
    let case = tag_case(ids);
    let list = id_list(ids);
    let branches: Vec<String> = tables
        .iter()
        .map(|t| {
            format!(
                "  SELECT {case} AS tag, t_stamp, COALESCE(floatvalue, intvalue) AS v, dataintegrity\n  FROM {t}\n  \
                 WHERE tagid IN ({list}) AND t_stamp >= {p1} AND t_stamp < {p2}",
                p1 = d.param(1),
                p2 = d.param(2)
            )
        })
        .collect();
    let div = format!(
        "({}) * {bucket_ms}",
        d.int_div("t_stamp", &bucket_ms.to_string())
    );
    let sql = format!(
        "SELECT tag, {div} AS bucket,\n       MIN(v) AS lo, MAX(v) AS hi, AVG(v) AS mean, COUNT(*) AS n,\n       \
         SUM(CASE WHEN dataintegrity = {GOOD} THEN 0 ELSE 1 END) AS not_good,\n       MIN(t_stamp) AS first_at, MAX(t_stamp) AS last_at\n\
         FROM (\n{}\n) samples\nGROUP BY tag, {div}\nORDER BY tag, bucket",
        branches.join("\n  UNION ALL\n")
    );
    Statement::new(
        format!(
            "SELECT {} · {} tags · {} s buckets",
            tables.join(", "),
            distinct_tags(ids),
            bucket_ms / 1000
        ),
        sql,
        vec![Param::Int(start_ms), Param::Int(end_ms)],
    )
}

/// Which tables exist. Columns: one boolean (or 0/1) per name.
pub fn tables_exist(d: Dialect, names: &[&str]) -> Statement {
    // The names are the driver's own constants and checked partition names: no quote can occur.
    let cols: Vec<String> = match d {
        Dialect::Postgres => names
            .iter()
            .map(|n| format!("to_regclass('{n}') IS NOT NULL"))
            .collect(),
        Dialect::Mysql => names
            .iter()
            .map(|n| {
                format!(
                    "EXISTS (SELECT 1 FROM information_schema.tables WHERE table_schema = DATABASE() AND lower(table_name) = '{n}')"
                )
            })
            .collect(),
        Dialect::Mssql => names
            .iter()
            .map(|n| format!("CASE WHEN OBJECT_ID(N'{n}', N'U') IS NULL THEN 0 ELSE 1 END"))
            .collect(),
        Dialect::Sqlite => names
            .iter()
            .map(|n| format!("EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '{n}')"))
            .collect(),
    };
    let sql = format!("SELECT {}", cols.join(", "));
    Statement::new("SELECT · Ignition tables", sql, Vec::new())
}

/// Gateways and providers. Columns: `id`, `name`, `provider`.
pub fn drivers(_d: Dialect) -> Statement {
    Statement::new(
        "SELECT sqlth_drv",
        "SELECT id, name, provider FROM sqlth_drv ORDER BY id",
        Vec::new(),
    )
}

/// Raw partition count and span. Columns: `n`, `first`, `last`.
pub fn partition_span(_d: Dialect) -> Statement {
    Statement::new(
        "SELECT sqlth_partitions · span",
        "SELECT count(*), MIN(start_time), MAX(end_time) FROM sqlth_partitions WHERE COALESCE(blocksize, 0) = 0",
        Vec::new(),
    )
}

/// The raw partition that ends last. Columns: `pname`.
pub fn newest_partition(d: Dialect) -> Statement {
    let mut sql = String::from(
        "SELECT pname FROM sqlth_partitions WHERE COALESCE(blocksize, 0) = 0\nORDER BY end_time DESC, pname DESC",
    );
    sql.push_str(&limit(d, Some(1)));
    Statement::new("SELECT sqlth_partitions · newest", sql, Vec::new())
}

/// The newest row's time in one partition (its `t_stamp` index answers it). Columns: one.
pub fn max_stamp(_d: Dialect, table: &str) -> Statement {
    Statement::new(
        format!("SELECT {table} · newest row"),
        format!("SELECT MAX(t_stamp) FROM {table}"),
        Vec::new(),
    )
}

fn distinct_tags(ids: &[(i64, usize)]) -> usize {
    let mut tags: Vec<usize> = ids.iter().map(|(_, t)| *t).collect();
    tags.sort_unstable();
    tags.dedup();
    tags.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::check_read_only;

    const PG: Dialect = Dialect::Postgres;
    const MY: Dialect = Dialect::Mysql;
    const MS: Dialect = Dialect::Mssql;

    fn all_templates() -> Vec<Statement> {
        [PG, MY, MS, Dialect::Sqlite]
            .into_iter()
            .flat_map(templates)
            .collect()
    }

    fn templates(d: Dialect) -> Vec<Statement> {
        let ids = [(12, 0), (13, 0), (57, 1)];
        vec![
            search(d, "%pump%", Some("default"), false, 200),
            search(d, "%", None, true, 10),
            count_tags(d, None, false),
            browse(d, Some("default"), true),
            self::ids(d, 1, &["line1/pump3/pressure".into()], 0, 10),
            partitions(d, 1, 0, 10),
            partitions_before(d, 1, 10, 2),
            partition_count(d, 1),
            raw(
                d,
                &["sqlt_data_1_2026_11", "sqlt_data_1_2026_12"],
                &ids,
                0,
                10,
                Some(100),
            ),
            last_before(d, "sqlt_data_1_2026_11", &ids, Some(5)),
            last_before(d, "sqlt_data_1_2026_11", &ids, None),
            buckets(d, &["sqlt_data_1_2026_12"], &ids, 0, 10, 60_000),
            tables_exist(d, &["sqlth_te", "sqlth_partitions"]),
            drivers(d),
            partition_span(d),
            newest_partition(d),
            max_stamp(d, "sqlt_data_1_2026_12"),
        ]
    }

    #[test]
    fn every_template_is_read_only() {
        for s in all_templates() {
            assert!(check_read_only(&s.sql).is_ok(), "{}", s.sql);
        }
    }

    #[test]
    fn search_binds_what_people_typed() {
        let s = search(PG, "%pump'; drop%", Some("default"), false, 200);
        assert_eq!(
            s.sql,
            "SELECT te.id, te.tagpath, te.datatype, d.name, d.provider, sc.drvid, te.retired\n\
             FROM sqlth_te te\nJOIN sqlth_scinfo sc ON sc.id = te.scid\nJOIN sqlth_drv d ON d.id = sc.drvid\n\
             WHERE d.provider = $2\n  AND lower(te.tagpath) LIKE lower($1)\n  AND te.retired IS NULL\n\
             ORDER BY d.provider, te.tagpath, te.id DESC\nLIMIT 200"
        );
        assert_eq!(
            s.params,
            vec![
                Param::Text("%pump'; drop%".into()),
                Param::Text("default".into())
            ]
        );
        let retired = search(PG, "%", None, true, 5);
        assert!(!retired.sql.contains("retired IS NULL"));
        assert!(retired.sql.contains("WHERE 1 = 1"));
    }

    #[test]
    fn ids_overlap_the_range() {
        let s = ids(PG, 1, &["a".into(), "b'c".into()], 100, 200);
        assert_eq!(
            s.sql,
            "SELECT te.id, te.tagpath, te.datatype\nFROM sqlth_te te\nJOIN sqlth_scinfo sc ON sc.id = te.scid\n\
             WHERE sc.drvid = $1 AND te.tagpath IN ($4, $5)\n  \
             AND (te.created IS NULL OR te.created < $3) AND (te.retired IS NULL OR te.retired >= $2)\n\
             ORDER BY te.id"
        );
        assert_eq!(
            s.params,
            vec![
                Param::Int(1),
                Param::Int(100),
                Param::Int(200),
                Param::Text("a".into()),
                Param::Text("b'c".into())
            ]
        );
    }

    #[test]
    fn raw_unions_partitions_and_groups_ids_by_tag() {
        let s = raw(
            PG,
            &["sqlt_data_1_2026_11", "sqlt_data_1_2026_12"],
            &[(12, 0), (13, 0), (57, 1)],
            1,
            2,
            Some(1001),
        );
        assert_eq!(
            s.sql,
            "SELECT CASE tagid WHEN 12 THEN 0 WHEN 13 THEN 0 WHEN 57 THEN 1 END AS tag, \
             tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity\n\
             FROM sqlt_data_1_2026_11\nWHERE tagid IN (12, 13, 57) AND t_stamp >= $1 AND t_stamp < $2\n\
             UNION ALL\n\
             SELECT CASE tagid WHEN 12 THEN 0 WHEN 13 THEN 0 WHEN 57 THEN 1 END AS tag, \
             tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity\n\
             FROM sqlt_data_1_2026_12\nWHERE tagid IN (12, 13, 57) AND t_stamp >= $1 AND t_stamp < $2\n\
             ORDER BY tag, t_stamp\nLIMIT 1001"
        );
        assert_eq!(
            s.summary,
            "SELECT sqlt_data_1_2026_11, sqlt_data_1_2026_12 · 2 tags"
        );
        assert!(!raw(PG, &["t"], &[(1, 0)], 1, 2, None).sql.contains("LIMIT"));
    }

    #[test]
    fn seed_and_latest_use_distinct_on() {
        let s = last_before(PG, "sqlt_data_1_2026_11", &[(12, 0)], Some(99));
        assert_eq!(
            s.sql,
            "SELECT DISTINCT ON (tag) CASE tagid WHEN 12 THEN 0 END AS tag, \
             tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity\n\
             FROM sqlt_data_1_2026_11\nWHERE tagid IN (12) AND t_stamp < $1\nORDER BY tag, t_stamp DESC"
        );
        assert_eq!(s.params, vec![Param::Int(99)]);
        assert!(last_before(PG, "t", &[(1, 0)], None).params.is_empty());
    }

    #[test]
    fn buckets_divide_the_timestamp() {
        let s = buckets(PG, &["sqlt_data_1_2026_12"], &[(12, 0)], 0, 10, 60_000);
        assert!(
            s.sql
                .starts_with("SELECT tag, (t_stamp / 60000) * 60000 AS bucket,")
        );
        assert!(
            s.sql
                .contains("SUM(CASE WHEN dataintegrity = 192 THEN 0 ELSE 1 END) AS not_good")
        );
        assert!(
            s.sql
                .contains("GROUP BY tag, (t_stamp / 60000) * 60000\nORDER BY tag, bucket")
        );
        assert!(s.sql.contains("COALESCE(floatvalue, intvalue) AS v"));
    }

    #[test]
    fn mysql_dialect() {
        let s = last_before(MY, "sqlt_data_1_2026_11", &[(12, 0), (57, 1)], Some(99));
        assert_eq!(
            s.sql,
            "SELECT tag, tagid, t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity\nFROM (\n  \
             SELECT CASE tagid WHEN 12 THEN 0 WHEN 57 THEN 1 END AS tag, tagid, \
             t_stamp, intvalue, floatvalue, stringvalue, datevalue, dataintegrity,\n    \
             ROW_NUMBER() OVER (PARTITION BY CASE tagid WHEN 12 THEN 0 WHEN 57 THEN 1 END ORDER BY t_stamp DESC) AS rn\n  \
             FROM sqlt_data_1_2026_11\n  WHERE tagid IN (12, 57) AND t_stamp < $1\n) newest\nWHERE rn = 1\nORDER BY tag"
        );
        let b = buckets(MY, &["sqlt_data_1_2026_12"], &[(12, 0)], 0, 10, 60_000);
        assert!(
            b.sql
                .starts_with("SELECT tag, (t_stamp DIV 60000) * 60000 AS bucket,")
        );
        assert!(
            b.sql
                .contains("GROUP BY tag, (t_stamp DIV 60000) * 60000\n")
        );
        let r = raw(MY, &["a", "b"], &[(1, 0)], 0, 10, Some(5));
        assert!(r.sql.ends_with("ORDER BY tag, t_stamp\nLIMIT 5"));
        let t = tables_exist(MY, &["sqlth_te"]);
        assert_eq!(
            t.sql,
            "SELECT EXISTS (SELECT 1 FROM information_schema.tables WHERE table_schema = DATABASE() \
             AND lower(table_name) = 'sqlth_te')"
        );
        assert!(
            search(MY, "%a%", None, false, 3)
                .sql
                .contains("lower(te.tagpath) LIKE lower($1)")
        );
    }

    #[test]
    fn sql_server_dialect() {
        let r = raw(MS, &["a", "b"], &[(1, 0)], 0, 10, Some(5));
        assert!(r.sql.contains("t_stamp >= @P1 AND t_stamp < @P2"));
        assert!(
            r.sql
                .ends_with("ORDER BY tag, t_stamp\nOFFSET 0 ROWS FETCH NEXT 5 ROWS ONLY")
        );
        let s = search(MS, "%a%", Some("default"), false, 3);
        assert!(s.sql.contains(
            "WHERE d.provider = @P2\n  AND lower(te.tagpath) LIKE lower(@P1) ESCAPE '\\'"
        ));
        assert!(s.sql.ends_with("OFFSET 0 ROWS FETCH NEXT 3 ROWS ONLY"));
        assert!(
            last_before(MS, "t", &[(1, 0)], None)
                .sql
                .contains("ROW_NUMBER() OVER (PARTITION BY")
        );
        let b = buckets(MS, &["t"], &[(1, 0)], 0, 10, 60_000);
        assert!(
            b.sql
                .starts_with("SELECT tag, (t_stamp / 60000) * 60000 AS bucket,")
        );
        assert_eq!(
            tables_exist(MS, &["sqlth_te"]).sql,
            "SELECT CASE WHEN OBJECT_ID(N'sqlth_te', N'U') IS NULL THEN 0 ELSE 1 END"
        );
        let i = ids(MS, 1, &["a".into()], 0, 1);
        assert!(i.sql.contains("sc.drvid = @P1 AND te.tagpath IN (@P4)"));
    }

    #[test]
    fn partitions_belong_to_every_row_of_the_gateway() {
        // 8.3 keys sqlth_partitions by the gateway's provider-less sqlth_drv row, not the tag's.
        let owners = "drvid IN (SELECT o.id FROM sqlth_drv o JOIN sqlth_drv t ON o.name = t.name\n  \
                      WHERE t.id = $1 AND (o.id = t.id OR o.provider IS NULL OR o.provider = ''))";
        assert!(partitions(PG, 2, 0, 10).sql.contains(owners));
        assert!(partitions_before(PG, 2, 10, 2).sql.contains(owners));
        assert!(partition_count(PG, 2).sql.contains(owners));
        assert!(
            partitions(MS, 2, 0, 10)
                .sql
                .contains("WHERE t.id = @P1 AND")
        );
        assert!(
            newest_partition(MS)
                .sql
                .ends_with("OFFSET 0 ROWS FETCH NEXT 1 ROWS ONLY")
        );
        assert_eq!(
            max_stamp(PG, "sqlt_data_1_1796553913").sql,
            "SELECT MAX(t_stamp) FROM sqlt_data_1_1796553913"
        );
    }

    #[test]
    fn partition_names_are_checked() {
        assert_eq!(
            checked_table("sqlt_data_1_2026_12"),
            Some("sqlt_data_1_2026_12")
        );
        assert_eq!(checked_table("sqlt_data_1_2026_12; drop table x"), None);
        assert_eq!(checked_table("public.sqlt"), None);
    }
}
