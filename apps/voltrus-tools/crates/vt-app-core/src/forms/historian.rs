//! The historian connection form: which historian, where its database is, how to sign in, and for
//! TimescaleDB / PostgreSQL tables the column mapping.

use vt_protocol::{
    HistorianBackend, HistorianDb, HistorianDbKind, HistorianMapping, HistorianQuality,
    HistorianShape, HistorianSpec, HistorianTagSet, HistorianTagTable, HistorianTls,
};

use super::{Field, FormError, error, name, number};

/// The historian picked at the top of the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistorianKind {
    Ignition,
    /// TimescaleDB or plain PostgreSQL tables the user maps.
    TimeSeries,
    /// The built-in demo historian.
    Demo,
}

impl HistorianKind {
    pub const ALL: [HistorianKind; 3] = [Self::Ignition, Self::TimeSeries, Self::Demo];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ignition => "Ignition",
            Self::TimeSeries => "Timescale / Postgres",
            Self::Demo => "Demo",
        }
    }
}

/// The databases an Ignition historian runs on.
pub const IGNITION_DATABASES: [HistorianDbKind; 3] = [
    HistorianDbKind::Postgres,
    HistorianDbKind::Mssql,
    HistorianDbKind::Mysql,
];

pub const TLS_MODES: [HistorianTls; 3] = [
    HistorianTls::Off,
    HistorianTls::Required,
    HistorianTls::Verify,
];

pub fn tls_name(tls: HistorianTls) -> &'static str {
    match tls {
        HistorianTls::Off => "Off",
        HistorianTls::Required => "Required",
        HistorianTls::Verify => "Verify certificate",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorianForm {
    pub name: String,
    pub kind: HistorianKind,
    pub db: HistorianDbKind,
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    pub password: String,
    pub tls: HistorianTls,
    pub trust_server_certificate: bool,
    /// Ignition: one tag provider only (empty: all).
    pub provider: String,
    // Timescale / PostgreSQL mapping.
    /// `schema.table` (the schema defaults to `public`).
    pub table: String,
    pub time: String,
    pub wide: bool,
    pub tag: String,
    pub value: String,
    pub quality: String,
    /// Comma-separated values that mean Good.
    pub good: String,
    /// `schema.table` of a table naming the tag ids (empty: none).
    pub tag_table: String,
    pub tag_id: String,
    pub tag_name: String,
    /// Wide tables: the tag columns, comma-separated (empty: every numeric column).
    pub columns: String,
    /// Zone of a `timestamp without time zone` column.
    pub zone: String,
    pub epoch_seconds: bool,
    pub timeout_s: String,
    /// Seconds between latest-value reads; empty or 0 for never.
    pub poll_s: String,
    /// Kept as they were: the saved tag sets and a demo's fixed end.
    pub tag_sets: Vec<HistorianTagSet>,
    pub demo_end_ms: Option<i64>,
}

fn split_table(text: &str) -> (String, String) {
    match text.trim().split_once('.') {
        Some((schema, table)) => (schema.trim().to_owned(), table.trim().to_owned()),
        None => ("public".to_owned(), text.trim().to_owned()),
    }
}

fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A SQL identifier the mapping may name: letters, digits, `_` and `$`, not starting with a digit.
fn identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && text.len() <= 63
}

impl HistorianForm {
    pub fn from_spec(name: &str, spec: &HistorianSpec) -> Self {
        let kind = match (&spec.backend, spec.db.kind) {
            (_, HistorianDbKind::Demo) => HistorianKind::Demo,
            (HistorianBackend::Ignition { .. }, _) => HistorianKind::Ignition,
            (HistorianBackend::TimeSeries { .. }, _) => HistorianKind::TimeSeries,
        };
        let mut form = Self {
            name: name.to_owned(),
            kind,
            db: if spec.db.kind == HistorianDbKind::Demo {
                HistorianDbKind::Postgres
            } else {
                spec.db.kind
            },
            host: spec.db.host.clone(),
            port: if spec.db.port == 0 {
                String::new()
            } else {
                spec.db.port.to_string()
            },
            database: spec.db.database.clone(),
            user: spec.db.user.clone(),
            password: spec.db.password.clone(),
            tls: spec.db.tls,
            trust_server_certificate: spec.db.trust_server_certificate,
            provider: String::new(),
            table: String::new(),
            time: "time".to_owned(),
            wide: false,
            tag: "tag".to_owned(),
            value: "value".to_owned(),
            quality: String::new(),
            good: String::new(),
            tag_table: String::new(),
            tag_id: "id".to_owned(),
            tag_name: "name".to_owned(),
            columns: String::new(),
            zone: "UTC".to_owned(),
            epoch_seconds: false,
            timeout_s: (spec.query_timeout_ms / 1000).max(1).to_string(),
            poll_s: spec
                .latest_poll_ms
                .map_or_else(String::new, |ms| (ms / 1000).max(1).to_string()),
            tag_sets: spec.tag_sets.clone(),
            demo_end_ms: spec.demo_end_ms,
        };
        match &spec.backend {
            HistorianBackend::Ignition { provider } => {
                form.provider = provider.clone().unwrap_or_default();
            }
            HistorianBackend::TimeSeries { mapping } => {
                form.table = format!("{}.{}", mapping.schema, mapping.table);
                form.time.clone_from(&mapping.time);
                form.zone.clone_from(&mapping.zone);
                form.epoch_seconds = mapping.epoch_seconds;
                match &mapping.shape {
                    HistorianShape::Narrow {
                        tag,
                        value,
                        quality,
                        tag_table,
                    } => {
                        form.tag.clone_from(tag);
                        form.value.clone_from(value);
                        if let Some(q) = quality {
                            form.quality.clone_from(&q.column);
                            form.good = q.good.join(", ");
                        }
                        if let Some(t) = tag_table {
                            form.tag_table = format!("{}.{}", t.schema, t.table);
                            form.tag_id.clone_from(&t.id);
                            form.tag_name.clone_from(&t.name);
                        }
                    }
                    HistorianShape::Wide { columns } => {
                        form.wide = true;
                        form.columns = columns.join(", ");
                    }
                }
            }
        }
        if form.port.is_empty() {
            form.port = form.db.default_port().to_string();
        }
        form
    }

    /// A new Ignition historian on PostgreSQL.
    pub fn blank(name: &str) -> Self {
        let mut spec = HistorianSpec::ignition("", "ignition", "");
        spec.db.port = 0;
        Self::from_spec(name, &spec)
    }

    pub fn build(&self) -> Result<(String, HistorianSpec), FormError> {
        let name = name(&self.name)?;
        let timeout_s: u64 = number(&self.timeout_s, Field::TimeoutMs, "Query timeout", 1, 3600)?;
        let poll_s: u64 = match self.poll_s.trim() {
            "" | "0" => 0,
            text => number(text, Field::PollMs, "Latest values every", 1, 3600)?,
        };
        let mut spec = HistorianSpec::ignition("", "", "");
        spec.query_timeout_ms = timeout_s * 1000;
        spec.latest_poll_ms = (poll_s > 0).then_some(poll_s * 1000);
        spec.tag_sets.clone_from(&self.tag_sets);
        if self.kind == HistorianKind::Demo {
            spec.db.kind = HistorianDbKind::Demo;
            spec.db.port = 0;
            spec.db.tls = HistorianTls::Off;
            spec.demo_end_ms = self.demo_end_ms;
            return Ok((name, spec));
        }
        let host = self.host.trim();
        if host.is_empty() {
            return Err(error(
                Field::Host,
                "Enter the database server's IP address or host name",
            ));
        }
        let db = match self.kind {
            HistorianKind::TimeSeries => HistorianDbKind::Postgres,
            _ => self.db,
        };
        let port = number(&self.port, Field::Port, "Port", 1, u16::MAX)?;
        let database = self.database.trim();
        if database.is_empty() {
            return Err(error(Field::Database, "Enter the database's name"));
        }
        let user = self.user.trim();
        if user.is_empty() {
            return Err(error(
                Field::Username,
                "Enter the login (a read-only one is best)",
            ));
        }
        spec.db = HistorianDb {
            kind: db,
            host: host.to_owned(),
            port,
            database: database.to_owned(),
            user: user.to_owned(),
            password: self.password.clone(),
            tls: self.tls,
            trust_server_certificate: self.trust_server_certificate,
        };
        spec.backend = match self.kind {
            HistorianKind::Ignition | HistorianKind::Demo => HistorianBackend::Ignition {
                provider: Some(self.provider.trim().to_owned()).filter(|p| !p.is_empty()),
            },
            HistorianKind::TimeSeries => HistorianBackend::TimeSeries {
                mapping: Box::new(self.mapping()?),
            },
        };
        Ok((name, spec))
    }

    fn mapping(&self) -> Result<HistorianMapping, FormError> {
        let column = |text: &str, what: &str| -> Result<String, FormError> {
            let text = text.trim();
            if identifier(text) {
                Ok(text.to_owned())
            } else if text.is_empty() {
                Err(error(Field::Mapping, format!("Enter the {what} column")))
            } else {
                Err(error(
                    Field::Mapping,
                    format!("“{text}” is not a column name"),
                ))
            }
        };
        let (schema, table) = split_table(&self.table);
        if !identifier(&schema) || !identifier(&table) {
            return Err(error(
                Field::Mapping,
                "Enter the table as schema.table, e.g. plant.readings",
            ));
        }
        let time = column(&self.time, "time")?;
        let shape = if self.wide {
            let columns = list(&self.columns);
            if let Some(bad) = columns.iter().find(|c| !identifier(c)) {
                return Err(error(
                    Field::Mapping,
                    format!("“{bad}” is not a column name"),
                ));
            }
            HistorianShape::Wide { columns }
        } else {
            let quality = match self.quality.trim() {
                "" => None,
                q => Some(HistorianQuality {
                    column: column(q, "quality")?,
                    good: {
                        let good = list(&self.good);
                        if good.is_empty() {
                            return Err(error(
                                Field::Mapping,
                                "Enter the quality values that mean Good, e.g. 192",
                            ));
                        }
                        good
                    },
                }),
            };
            let tag_table = match self.tag_table.trim() {
                "" => None,
                text => {
                    let (schema, table) = split_table(text);
                    if !identifier(&schema) || !identifier(&table) {
                        return Err(error(Field::Mapping, "Enter the tag table as schema.table"));
                    }
                    Some(HistorianTagTable {
                        schema,
                        table,
                        id: column(&self.tag_id, "tag table's id")?,
                        name: column(&self.tag_name, "tag table's name")?,
                        unit: None,
                    })
                }
            };
            HistorianShape::Narrow {
                tag: column(&self.tag, "tag")?,
                value: column(&self.value, "value")?,
                quality,
                tag_table,
            }
        };
        let zone = self.zone.trim();
        Ok(HistorianMapping {
            schema,
            table,
            time,
            shape,
            zone: if zone.is_empty() { "UTC" } else { zone }.to_owned(),
            epoch_seconds: self.epoch_seconds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ignition_historian_round_trips() {
        let mut form = HistorianForm::blank("Plant historian");
        assert_eq!(form.port, "5432");
        assert_eq!(form.build().unwrap_err().field, Field::Host);
        form.host = "10.0.4.20".into();
        form.user = "historian_ro".into();
        form.password = "pw".into();
        form.provider = "default".into();
        form.db = HistorianDbKind::Mssql;
        form.port = "1433".into();
        let (name, spec) = form.build().expect("valid");
        assert_eq!(name, "Plant historian");
        assert_eq!(spec.db.kind, HistorianDbKind::Mssql);
        assert_eq!(spec.db.password, "pw");
        assert_eq!(
            spec.backend,
            HistorianBackend::Ignition {
                provider: Some("default".into())
            }
        );
        assert_eq!(HistorianForm::from_spec("Plant historian", &spec), form);
    }

    #[test]
    fn a_mapped_table_needs_its_columns() {
        let mut form = HistorianForm::blank("Readings");
        form.kind = HistorianKind::TimeSeries;
        form.host = "db".into();
        form.user = "ro".into();
        form.database = "plant".into();
        assert_eq!(form.build().unwrap_err().field, Field::Mapping);
        form.table = "plant.readings".into();
        form.quality = "q".into();
        assert!(form.build().unwrap_err().message.contains("Good"));
        form.good = "192, good".into();
        form.tag_table = "plant.tags".into();
        let (_, spec) = form.build().expect("valid");
        let HistorianBackend::TimeSeries { mapping } = &spec.backend else {
            panic!("mapping");
        };
        assert_eq!(mapping.schema, "plant");
        let HistorianShape::Narrow {
            quality, tag_table, ..
        } = &mapping.shape
        else {
            panic!("narrow");
        };
        assert_eq!(quality.as_ref().unwrap().good, ["192", "good"]);
        assert_eq!(tag_table.as_ref().unwrap().table, "tags");
        assert_eq!(HistorianForm::from_spec("Readings", &spec), form);
        form.time = "time; drop".into();
        assert!(form.build().is_err());
        form.time = "time".into();
        form.wide = true;
        form.columns = "p1, p2".into();
        let (_, spec) = form.build().expect("wide");
        let HistorianBackend::TimeSeries { mapping } = spec.backend else {
            panic!("mapping");
        };
        assert_eq!(
            mapping.shape,
            HistorianShape::Wide {
                columns: vec!["p1".into(), "p2".into()]
            }
        );
    }

    #[test]
    fn the_demo_needs_nothing() {
        let mut form = HistorianForm::blank("Demo historian");
        form.kind = HistorianKind::Demo;
        let (_, spec) = form.build().expect("demo");
        assert_eq!(spec.db.kind, HistorianDbKind::Demo);
        assert_eq!(
            HistorianForm::from_spec("Demo historian", &spec).kind,
            HistorianKind::Demo
        );
    }
}
