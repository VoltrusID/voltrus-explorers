//! Historian connections: read tag history from a SQL-backed historian (the Ignition SQL historian,
//! TimescaleDB or PostgreSQL tables). Read-only. Behind the `historian` feature until the whole
//! phase 1 ships; see `docs/historian.md`.

use serde::{Deserialize, Serialize};

/// Default PostgreSQL port.
pub const HISTORIAN_PG_PORT: u16 = 5432;
/// Default MySQL / MariaDB port.
pub const HISTORIAN_MYSQL_PORT: u16 = 3306;
/// Default SQL Server port.
pub const HISTORIAN_MSSQL_PORT: u16 = 1433;

/// Which database the historian lives in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorianDbKind {
    #[default]
    Postgres,
    /// MySQL 8 or MariaDB 10.2+ (the Ignition historian only).
    Mysql,
    /// SQL Server 2012+ with a SQL login (the Ignition historian only).
    Mssql,
    /// The built-in demo: an Ignition historian generated in a SQLite file. `database` is the folder for
    /// it (empty: a folder in the system's temporary directory); host, user and TLS are ignored.
    Demo,
}

impl HistorianDbKind {
    pub fn default_port(self) -> u16 {
        match self {
            HistorianDbKind::Postgres => HISTORIAN_PG_PORT,
            HistorianDbKind::Mysql => HISTORIAN_MYSQL_PORT,
            HistorianDbKind::Mssql => HISTORIAN_MSSQL_PORT,
            HistorianDbKind::Demo => 0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HistorianDbKind::Postgres => "PostgreSQL",
            HistorianDbKind::Mysql => "MySQL / MariaDB",
            HistorianDbKind::Mssql => "SQL Server",
            HistorianDbKind::Demo => "Demo historian",
        }
    }
}

/// Transport security for the database connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorianTls {
    Off,
    /// Encrypted; the certificate is not checked.
    Required,
    /// Encrypted, certificate and host name checked.
    #[default]
    Verify,
}

/// Where the database is and how to sign in. The password is a connection secret like every other
/// protocol's (slot `historian.password` in vt-app-core's `secrets`): the workspace file and synced
/// profiles hold only the connection's vault key, and the app fills it back in from the system's vault.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistorianDb {
    pub kind: HistorianDbKind,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    pub tls: HistorianTls,
    #[serde(default)]
    pub trust_server_certificate: bool,
}

/// A narrow table's quality column: values in `good` (as text) are Good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorianQuality {
    pub column: String,
    pub good: Vec<String>,
}

/// A table naming a narrow table's tag ids.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorianTagTable {
    pub schema: String,
    pub table: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub unit: Option<String>,
}

/// How a mapped table holds its samples.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum HistorianShape {
    Narrow {
        tag: String,
        value: String,
        #[serde(default)]
        quality: Option<HistorianQuality>,
        #[serde(default)]
        tag_table: Option<HistorianTagTable>,
    },
    /// One numeric column per tag (all numeric columns when `columns` is empty).
    Wide {
        #[serde(default)]
        columns: Vec<String>,
    },
}

/// A TimescaleDB / PostgreSQL table the user maps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorianMapping {
    pub schema: String,
    pub table: String,
    pub time: String,
    #[serde(flatten)]
    pub shape: HistorianShape,
    /// Zone of a `timestamp without time zone` column.
    #[serde(default = "utc")]
    pub zone: String,
    /// An integer time column holds seconds (else milliseconds).
    #[serde(default)]
    pub epoch_seconds: bool,
}

fn utc() -> String {
    "UTC".into()
}

/// Which historian.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case")]
pub enum HistorianBackend {
    /// The Ignition SQL historian, optionally one tag provider only.
    Ignition {
        #[serde(default)]
        provider: Option<String>,
    },
    TimeSeries {
        mapping: Box<HistorianMapping>,
    },
}

/// A historian connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistorianSpec {
    pub backend: HistorianBackend,
    pub db: HistorianDb,
    /// The server stops any statement running longer.
    pub query_timeout_ms: u64,
    /// How often the picked tags' latest values are read; `None` for never.
    pub latest_poll_ms: Option<u64>,
    /// The demo historian's end time (screenshots fix it). `None`: now, and the demo keeps
    /// storing new samples while the session runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demo_end_ms: Option<i64>,
    /// Saved tag sets (Pro), for the app; the engine ignores them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tag_sets: Vec<HistorianTagSet>,
}

/// A named set of tags saved with a connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorianTagSet {
    pub name: String,
    pub tags: Vec<HistorianTag>,
}

impl HistorianSpec {
    pub const DEFAULT_QUERY_TIMEOUT_MS: u64 = 30_000;
    pub const DEFAULT_LATEST_POLL_MS: u64 = 5_000;

    /// An Ignition historian on PostgreSQL with the defaults.
    pub fn ignition(
        host: impl Into<String>,
        database: impl Into<String>,
        user: impl Into<String>,
    ) -> Self {
        HistorianSpec {
            backend: HistorianBackend::Ignition { provider: None },
            db: HistorianDb {
                kind: HistorianDbKind::Postgres,
                host: host.into(),
                port: HISTORIAN_PG_PORT,
                database: database.into(),
                user: user.into(),
                password: String::new(),
                tls: HistorianTls::default(),
                trust_server_certificate: false,
            },
            query_timeout_ms: Self::DEFAULT_QUERY_TIMEOUT_MS,
            latest_poll_ms: Some(Self::DEFAULT_LATEST_POLL_MS),
            demo_end_ms: None,
            tag_sets: Vec::new(),
        }
    }

    /// The built-in demo historian (an Ignition historian in a SQLite file).
    pub fn demo() -> Self {
        let mut spec = Self::ignition("", "", "");
        spec.db.kind = HistorianDbKind::Demo;
        spec.db.port = 0;
        spec.db.tls = HistorianTls::Off;
        spec
    }

    /// `database @ host:port`.
    pub fn describe(&self) -> String {
        if self.db.kind == HistorianDbKind::Demo {
            return "Demo historian".into();
        }
        format!(
            "{} @ {}",
            self.db.database,
            super::host_port(&self.db.host, self.db.port)
        )
    }
}

/// What a tag stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorianType {
    Int,
    Float,
    Bool,
    Text,
    Time,
}

/// A historian tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorianTag {
    /// The driver's key for reads; opaque to the app.
    pub key: String,
    pub path: String,
    pub data_type: HistorianType,
    #[serde(default)]
    pub unit: Option<String>,
    /// Gateway/provider, where the historian has several.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub retired: bool,
}

/// A stored value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum HistorianValue {
    Null,
    Number(f64),
    Text(String),
    /// Epoch milliseconds.
    Time(i64),
}

/// One stored sample.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistorianSample {
    pub at_ms: i64,
    pub value: HistorianValue,
    pub good: bool,
    /// The quality as stored (`192`, `good`), for the table and inspector.
    pub quality: Option<String>,
}

/// One time bucket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistorianBucket {
    pub start_ms: i64,
    pub lo: f64,
    pub hi: f64,
    /// Plain mean of the stored samples, not time-weighted.
    pub mean: f64,
    pub count: u64,
    pub not_good: Option<u64>,
    pub first_at: i64,
    pub last_at: i64,
}

/// How a read returns its rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum HistorianReadMode {
    /// Every stored sample, plus each tag's value at the start when `seed`, stopping at `row_cap`.
    Raw { seed: bool, row_cap: Option<u64> },
    /// At most `max` buckets per tag over the range (two per pixel of the chart).
    Buckets { max: u32 },
}

/// A request to a historian session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum HistorianRequest {
    /// Server, schema, tag count, stored span. Answered by [`HistorianEvent::Info`].
    Info,
    /// "Test connection" in the editor: connects with `spec`, answers [`HistorianEvent::Info`] under
    /// the request's id (no session) and disconnects.
    Probe { spec: Box<HistorianSpec> },
    /// Tags whose path contains `text`. Answered by [`HistorianEvent::Tags`].
    Search { text: String, include_retired: bool },
    /// Every tag, or the count when there are too many. Answered by [`HistorianEvent::Tags`].
    Browse { include_retired: bool },
    /// The session's points: their latest values arrive as `Values`.
    Pick { tags: Vec<HistorianTag> },
    /// A history read under the app's `id`: `Chunk`s, then `Done` or `Failed`. A new read cancels the
    /// one still running.
    Read {
        id: u64,
        tags: Vec<HistorianTag>,
        start_ms: i64,
        end_ms: i64,
        mode: HistorianReadMode,
    },
    /// The picked tags' latest values now.
    Latest,
    /// Stops read or export `id` on the server.
    Cancel { id: u64 },
    /// A read streamed to a CSV file (RFC 4180, UTF-8, ISO-8601 UTC times) under the app's `id`:
    /// `Progress`, then `Exported` or `Failed`. The file is written next to `path` and renamed into place
    /// when complete. `zone` adds a time column in that zone: `local` or an IANA name. Runs in the read
    /// slot: a new read or export cancels it.
    Export {
        id: u64,
        tags: Vec<HistorianTag>,
        start_ms: i64,
        end_ms: i64,
        mode: HistorianReadMode,
        path: String,
        #[serde(default)]
        zone: Option<String>,
    },
}

/// Part of a read's result for one tag.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "rows", rename_all = "snake_case")]
pub enum HistorianRows {
    Samples(Vec<HistorianSample>),
    Buckets(Vec<HistorianBucket>),
}

/// What "Test connection" and the device view show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HistorianInfo {
    pub server: String,
    pub schema: String,
    pub tag_count: u64,
    pub span_ms: Option<(i64, i64)>,
    pub details: Vec<(String, String)>,
}

/// Found tags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "found", rename_all = "snake_case")]
pub enum HistorianTags {
    Tags {
        tags: Vec<HistorianTag>,
    },
    /// Too many to list: search instead.
    TooMany {
        count: u64,
    },
}

/// A historian session's answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum HistorianEvent {
    Info(Result<HistorianInfo, String>),
    Tags(Result<HistorianTags, String>),
    /// Rows of read `id` for `tag` (an index into the read's tags); `done` of `total` steps.
    Chunk {
        id: u64,
        tag: u32,
        rows: HistorianRows,
        done: u32,
        total: u32,
    },
    /// Read `id` finished: `rows` delivered, `truncated` when the row cap or a cancel stopped it.
    Done {
        id: u64,
        rows: u64,
        truncated: bool,
    },
    Failed {
        id: u64,
        error: String,
    },
    /// Export `id` has written `rows` so far; `done` of `total` steps.
    Progress {
        id: u64,
        rows: u64,
        done: u32,
        total: u32,
    },
    /// Export `id` is complete at `path`.
    Exported {
        id: u64,
        path: String,
        rows: u64,
        truncated: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_round_trip() {
        let mut spec = HistorianSpec::ignition("10.0.4.20", "ignition", "historian_ro");
        // Without a password (as saved, the secret in the vault) the field is left out.
        let text = serde_json::to_string(&spec).expect("json");
        assert!(!text.contains("password"), "{text}");
        assert_eq!(
            serde_json::from_str::<HistorianSpec>(&text).expect("parse"),
            spec
        );
        spec.db.password = "secret".into();
        let text = serde_json::to_string(&spec).expect("json");
        let back: HistorianSpec = serde_json::from_str(&text).expect("parse");
        assert_eq!(back, spec);
        assert_eq!(spec.describe(), "ignition @ 10.0.4.20:5432");
        let mut my = spec.clone();
        my.db.kind = HistorianDbKind::Mysql;
        let text = serde_json::to_string(&my).expect("json");
        assert!(text.contains("\"kind\":\"mysql\""), "{text}");
        assert_eq!(HistorianDbKind::Mysql.default_port(), 3306);
        assert_eq!(HistorianDbKind::Mssql.default_port(), 1433);

        let ts = HistorianSpec {
            backend: HistorianBackend::TimeSeries {
                mapping: Box::new(HistorianMapping {
                    schema: "plant".into(),
                    table: "readings".into(),
                    time: "time".into(),
                    shape: HistorianShape::Narrow {
                        tag: "tag".into(),
                        value: "value".into(),
                        quality: Some(HistorianQuality {
                            column: "q".into(),
                            good: vec!["192".into()],
                        }),
                        tag_table: None,
                    },
                    zone: "UTC".into(),
                    epoch_seconds: false,
                }),
            },
            ..spec
        };
        let text = serde_json::to_string(&ts).expect("json");
        assert_eq!(
            serde_json::from_str::<HistorianSpec>(&text)
                .expect("parse")
                .backend,
            ts.backend
        );
    }

    #[test]
    fn requests_and_events_round_trip() {
        let tag = HistorianTag {
            key: "1:line1/pump3/pressure".into(),
            path: "line1/pump3/pressure".into(),
            data_type: HistorianType::Float,
            unit: None,
            source: Some("gw/default".into()),
            retired: false,
        };
        let requests = vec![
            HistorianRequest::Info,
            HistorianRequest::Search {
                text: "pump".into(),
                include_retired: false,
            },
            HistorianRequest::Pick {
                tags: vec![tag.clone()],
            },
            HistorianRequest::Read {
                id: 7,
                tags: vec![tag],
                start_ms: 0,
                end_ms: 1,
                mode: HistorianReadMode::Buckets { max: 4000 },
            },
            HistorianRequest::Cancel { id: 7 },
            HistorianRequest::Export {
                id: 8,
                tags: Vec::new(),
                start_ms: 0,
                end_ms: 1,
                mode: HistorianReadMode::Raw {
                    seed: false,
                    row_cap: None,
                },
                path: "/tmp/x.csv".into(),
                zone: Some("Asia/Jakarta".into()),
            },
        ];
        for r in requests {
            let text = serde_json::to_string(&r).expect("json");
            assert_eq!(
                serde_json::from_str::<HistorianRequest>(&text).expect("parse"),
                r
            );
        }
        let events = vec![
            HistorianEvent::Tags(Ok(HistorianTags::TooMany { count: 300_000 })),
            HistorianEvent::Chunk {
                id: 7,
                tag: 0,
                rows: HistorianRows::Samples(vec![HistorianSample {
                    at_ms: 5,
                    value: HistorianValue::Number(1.5),
                    good: true,
                    quality: Some("192".into()),
                }]),
                done: 1,
                total: 3,
            },
            HistorianEvent::Done {
                id: 7,
                rows: 1,
                truncated: false,
            },
            HistorianEvent::Failed {
                id: 7,
                error: "timeout".into(),
            },
            HistorianEvent::Progress {
                id: 8,
                rows: 5000,
                done: 1,
                total: 4,
            },
            HistorianEvent::Exported {
                id: 8,
                path: "/tmp/x.csv".into(),
                rows: 5000,
                truncated: false,
            },
        ];
        for e in events {
            let text = serde_json::to_string(&e).expect("json");
            assert_eq!(
                serde_json::from_str::<HistorianEvent>(&text).expect("parse"),
                e
            );
        }
    }
}
