//! PostgreSQL (and TimescaleDB) through `tokio-postgres`, with rustls for TLS.
//!
//! The connect code and the spawned connection task come from the retired PostgresTUI
//! (`dzulfikar08/postgrestui`, GPL-3.0, same author), changed to build a [`tokio_postgres::Config`]
//! instead of a connection string (a password with a space broke it), to add TLS, and to keep one
//! connection for the session instead of one per query.

use std::error::Error as StdError;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::BytesMut;
use futures_util::{TryStreamExt, pin_mut};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio_postgres::config::SslMode;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::{FromSql, IsNull, ToSql, Type, to_sql_checked};
use tokio_postgres::{CancelToken, Client, NoTls, SimpleQueryMessage};
use tokio_postgres_rustls::MakeRustlsConnect;

use super::{
    Cancel, CancelHandle, Cell, Db, Dialect, Param, Statement, StatementObserver, StatementReport,
};
use crate::{Error, Result};

/// Transport security.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TlsMode {
    /// Plain TCP.
    Off,
    /// Encrypted; the server certificate is not checked (libpq's `sslmode=require`).
    Required,
    /// Encrypted, with the certificate chain and host name checked against the system's trust store
    /// (plus [`PgConfig::ca_file`]).
    #[default]
    Verify,
}

/// Where and how to connect.
#[derive(Clone)]
pub struct PgConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: Option<String>,
    pub tls: TlsMode,
    /// Accept any server certificate even with [`TlsMode::Verify`].
    pub trust_server_certificate: bool,
    /// Extra CA certificates (PEM) for [`TlsMode::Verify`], e.g. a plant's own CA.
    pub ca_file: Option<PathBuf>,
    pub connect_timeout: Duration,
    /// The server stops any statement that runs longer (`statement_timeout`).
    pub statement_timeout: Duration,
    pub application_name: String,
}

impl std::fmt::Debug for PgConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "…"))
            .field("tls", &self.tls)
            .field("trust_server_certificate", &self.trust_server_certificate)
            .field("ca_file", &self.ca_file)
            .finish_non_exhaustive()
    }
}

impl PgConfig {
    pub fn new(
        host: impl Into<String>,
        database: impl Into<String>,
        user: impl Into<String>,
    ) -> Self {
        PgConfig {
            host: host.into(),
            port: 5432,
            database: database.into(),
            user: user.into(),
            password: None,
            tls: TlsMode::default(),
            trust_server_certificate: false,
            ca_file: None,
            connect_timeout: Duration::from_secs(10),
            statement_timeout: Duration::from_secs(30),
            application_name: "Voltrus Tools".into(),
        }
    }

    fn tokio_config(&self) -> tokio_postgres::Config {
        let mut c = tokio_postgres::Config::new();
        c.host(&self.host)
            .port(self.port)
            .dbname(&self.database)
            .user(&self.user)
            .application_name(&self.application_name)
            .connect_timeout(self.connect_timeout)
            .keepalives(true)
            .ssl_mode(if self.tls == TlsMode::Off {
                SslMode::Disable
            } else {
                SslMode::Require
            });
        if let Some(p) = &self.password {
            c.password(p);
        }
        c
    }
}

#[derive(Clone)]
enum Tls {
    Off,
    Rustls(MakeRustlsConnect),
}

/// One PostgreSQL connection, read-only.
pub struct PgDb {
    client: Client,
    tls: Tls,
    observer: Option<StatementObserver>,
}

impl PgDb {
    /// Connects and makes the session read-only (`default_transaction_read_only`) with the statement
    /// timeout set. Set with `SET` after connecting rather than the startup `options`, which some
    /// connection poolers refuse.
    pub async fn connect(config: &PgConfig, observer: Option<StatementObserver>) -> Result<PgDb> {
        let tls = match config.tls {
            TlsMode::Off => Tls::Off,
            mode => Tls::Rustls(MakeRustlsConnect::new(rustls_config(
                mode == TlsMode::Required || config.trust_server_certificate,
                config.ca_file.as_ref(),
            )?)),
        };
        let tc = config.tokio_config();
        let client = match &tls {
            Tls::Off => {
                let (client, conn) = tc.connect(NoTls).await.map_err(connect_error)?;
                tokio::spawn(conn);
                client
            }
            Tls::Rustls(make) => {
                let (client, conn) = tc.connect(make.clone()).await.map_err(connect_error)?;
                tokio::spawn(conn);
                client
            }
        };
        let timeout_ms = config.statement_timeout.as_millis().min(i32::MAX as u128);
        client
            .batch_execute(&format!(
                "SET default_transaction_read_only = on; SET statement_timeout = {timeout_ms}; SET TIME ZONE 'UTC'"
            ))
            .await
            .map_err(|e| Error::Connect(describe(&e)))?;
        Ok(PgDb {
            client,
            tls,
            observer,
        })
    }

    fn report(
        &self,
        stmt: &Statement,
        rows: u64,
        bytes: u64,
        started: Instant,
        error: Option<String>,
    ) {
        if let Some(observer) = &self.observer {
            observer(StatementReport {
                summary: stmt.summary.clone(),
                sql: stmt.sql.clone(),
                rows,
                bytes,
                duration: started.elapsed(),
                error,
            });
        }
    }

    /// Runs `sql` over the simple query protocol, every value as PostgreSQL's own text. From PostgresTUI's
    /// `text_query`. Only for the engine's own fixed statements (version, settings).
    pub async fn text_query(&self, sql: &str) -> Result<Vec<Vec<Option<String>>>> {
        super::check_read_only(sql)?;
        let mut data = Vec::new();
        for msg in self.client.simple_query(sql).await.map_err(query_error)? {
            if let SimpleQueryMessage::Row(row) = msg {
                data.push(
                    (0..row.len())
                        .map(|i| row.get(i).map(str::to_string))
                        .collect(),
                );
            }
        }
        Ok(data)
    }
}

#[async_trait]
impl Db for PgDb {
    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }

    async fn query(
        &self,
        stmt: &Statement,
        on_row: &mut (dyn FnMut(Vec<Cell>) -> ControlFlow<()> + Send),
    ) -> Result<u64> {
        super::check_read_only(&stmt.sql)?;
        let started = Instant::now();
        let params: Vec<PgParam<'_>> = stmt.params.iter().map(PgParam).collect();
        let mut rows = 0u64;
        let mut bytes = 0u64;
        let result: std::result::Result<(), tokio_postgres::Error> = async {
            let stream = self
                .client
                .query_raw(stmt.sql.as_str(), params.iter())
                .await?;
            pin_mut!(stream);
            while let Some(row) = stream.try_next().await? {
                let mut cells = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    let PgCell(cell, len) = row.try_get(i)?;
                    bytes += len as u64;
                    cells.push(cell);
                }
                rows += 1;
                if on_row(cells).is_break() {
                    break;
                }
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                self.report(stmt, rows, bytes, started, None);
                Ok(rows)
            }
            Err(e) => {
                let err = query_error(e);
                self.report(stmt, rows, bytes, started, Some(err.to_string()));
                Err(err)
            }
        }
    }

    async fn server_version(&self) -> Result<String> {
        let rows = self
            .text_query("SELECT current_setting('server_version')")
            .await?;
        let version = rows
            .first()
            .and_then(|r| r.first().cloned().flatten())
            .unwrap_or_default();
        // "16.4 (Debian 16.4-1.pgdg120+2)" → "16.4"
        let short = version.split_whitespace().next().unwrap_or("").to_string();
        Ok(format!("PostgreSQL {short}"))
    }

    fn cancel_handle(&self) -> CancelHandle {
        CancelHandle::new(Arc::new(PgCancel {
            token: self.client.cancel_token(),
            tls: self.tls.clone(),
        }))
    }
}

struct PgCancel {
    token: CancelToken,
    tls: Tls,
}

#[async_trait]
impl Cancel for PgCancel {
    async fn cancel(&self) -> Result<()> {
        let r = match &self.tls {
            Tls::Off => self.token.cancel_query(NoTls).await,
            Tls::Rustls(make) => self.token.cancel_query(make.clone()).await,
        };
        r.map_err(|e| Error::Query(format!("cancel: {}", describe(&e))))
    }
}

fn describe(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(db) => db.message().to_string(),
        None => {
            // The useful part is usually in the source chain ("connection refused", a TLS alert).
            let mut text = e.to_string();
            let mut source = e.source();
            while let Some(s) = source {
                text.push_str(": ");
                text.push_str(&s.to_string());
                source = s.source();
            }
            text
        }
    }
}

fn connect_error(e: tokio_postgres::Error) -> Error {
    Error::Connect(describe(&e))
}

fn query_error(e: tokio_postgres::Error) -> Error {
    if e.code() == Some(&SqlState::QUERY_CANCELED) {
        let msg = describe(&e);
        if msg.contains("statement timeout") {
            return Error::Query("the statement ran past the query timeout".into());
        }
        return Error::Cancelled;
    }
    Error::Query(describe(&e))
}

// --- TLS ---------------------------------------------------------------------------------------------

fn rustls_config(skip_verify: bool, ca_file: Option<&PathBuf>) -> Result<ClientConfig> {
    // ring, as the other protocol crates use. rustls 0.23.48 deprecates ring's default provider for
    // lacking post-quantum key exchange, which no historian database offers yet.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(e.to_string()))?;
    if skip_verify {
        return Ok(builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth());
    }
    let mut roots = rustls::RootCertStore::empty();
    for cert in rustls_native_certs::load_native_certs().certs {
        // A certificate the store has but rustls can't parse is skipped, as browsers do.
        let _ = roots.add(cert);
    }
    if let Some(path) = ca_file {
        let pem =
            std::fs::read(path).map_err(|e| Error::Tls(format!("{}: {e}", path.display())))?;
        let mut added = 0;
        for cert in rustls_pemfile::certs(&mut pem.as_slice()) {
            let cert = cert.map_err(|e| Error::Tls(format!("{}: {e}", path.display())))?;
            roots
                .add(cert)
                .map_err(|e| Error::Tls(format!("{}: {e}", path.display())))?;
            added += 1;
        }
        if added == 0 {
            return Err(Error::Tls(format!(
                "{}: no PEM certificate in the file",
                path.display()
            )));
        }
    }
    if roots.is_empty() {
        return Err(Error::Tls(
            "no trusted CA certificates on this computer; add a CA file".into(),
        ));
    }
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// Accepts any server certificate but still checks the handshake signatures: "trust server certificate".
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

// --- Type mapping -------------------------------------------------------------------------------------

type BoxError = Box<dyn StdError + Sync + Send>;

/// Microseconds from the Unix epoch to PostgreSQL's (2000-01-01).
const PG_EPOCH_US: i64 = 946_684_800_000_000;

/// Any column, decoded by its type, plus the bytes it took on the wire.
struct PgCell(Cell, usize);

impl<'a> FromSql<'a> for PgCell {
    fn from_sql(ty: &Type, raw: &'a [u8]) -> std::result::Result<Self, BoxError> {
        Ok(PgCell(decode(ty, raw)?, raw.len()))
    }

    fn from_sql_null(_: &Type) -> std::result::Result<Self, BoxError> {
        Ok(PgCell(Cell::Null, 0))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

fn decode(ty: &Type, raw: &[u8]) -> std::result::Result<Cell, BoxError> {
    use postgres_protocol::types as t;
    Ok(match *ty {
        Type::INT2 => Cell::Int(i64::from(t::int2_from_sql(raw)?)),
        Type::INT4 => Cell::Int(i64::from(t::int4_from_sql(raw)?)),
        Type::INT8 => Cell::Int(t::int8_from_sql(raw)?),
        Type::OID => Cell::Int(i64::from(t::oid_from_sql(raw)?)),
        Type::FLOAT4 => Cell::Float(f64::from(t::float4_from_sql(raw)?)),
        Type::FLOAT8 => Cell::Float(t::float8_from_sql(raw)?),
        Type::NUMERIC => Cell::Float(numeric_to_f64(raw)?),
        Type::BOOL => Cell::Bool(t::bool_from_sql(raw)?),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
            Cell::Text(t::text_from_sql(raw)?.to_string())
        }
        Type::TIMESTAMP | Type::TIMESTAMPTZ => {
            Cell::Time(pg_micros_to_ms(t::timestamp_from_sql(raw)?))
        }
        Type::DATE => {
            Cell::Time(i64::from(t::date_from_sql(raw)?) * 86_400_000 + PG_EPOCH_US / 1000)
        }
        _ => Cell::Other(ty.name().to_string()),
    })
}

/// PostgreSQL timestamp microseconds (since 2000-01-01) to Unix milliseconds, rounding down.
fn pg_micros_to_ms(us: i64) -> i64 {
    us.saturating_add(PG_EPOCH_US).div_euclid(1000)
}

/// Binary NUMERIC: ndigits, weight, sign, dscale, then base-10000 digits.
fn numeric_to_f64(raw: &[u8]) -> std::result::Result<f64, BoxError> {
    let word = |i: usize| -> std::result::Result<u16, BoxError> {
        raw.get(i * 2..i * 2 + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .ok_or_else(|| "short NUMERIC".into())
    };
    let ndigits = usize::from(word(0)?);
    let weight = word(1)? as i16;
    let sign = word(2)?;
    match sign {
        0xC000 => return Ok(f64::NAN),
        0xD000 => return Ok(f64::INFINITY),
        0xF000 => return Ok(f64::NEG_INFINITY),
        _ => {}
    }
    let mut value = 0.0f64;
    for i in 0..ndigits {
        let digit = f64::from(word(4 + i)?);
        value += digit * 10_000f64.powi(i32::from(weight) - i as i32);
    }
    Ok(if sign == 0x4000 { -value } else { value })
}

/// A [`Param`] encoded for whatever type the server inferred for its placeholder.
#[derive(Debug)]
struct PgParam<'a>(&'a Param);

impl ToSql for PgParam<'_> {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> std::result::Result<IsNull, BoxError> {
        match self.0 {
            Param::Int(v) => match *ty {
                Type::INT2 => i16::try_from(*v)?.to_sql(ty, out),
                Type::INT4 => i32::try_from(*v)?.to_sql(ty, out),
                Type::FLOAT8 => (*v as f64).to_sql(ty, out),
                Type::FLOAT4 => (*v as f32).to_sql(ty, out),
                Type::TEXT | Type::VARCHAR => v.to_string().to_sql(ty, out),
                Type::TIMESTAMP | Type::TIMESTAMPTZ => time_to_sql(*v, out),
                _ => v.to_sql(ty, out),
            },
            Param::Text(s) => s.as_str().to_sql(ty, out),
            Param::Time(ms) => match *ty {
                Type::INT8 => ms.to_sql(ty, out),
                Type::TIMESTAMP | Type::TIMESTAMPTZ => time_to_sql(*ms, out),
                _ => Err(format!("a time can't be sent as {}", ty.name()).into()),
            },
            Param::IntList(v) => match *ty {
                Type::INT2_ARRAY => v
                    .iter()
                    .map(|x| i16::try_from(*x))
                    .collect::<std::result::Result<Vec<_>, _>>()?
                    .to_sql(ty, out),
                Type::INT4_ARRAY => v
                    .iter()
                    .map(|x| i32::try_from(*x))
                    .collect::<std::result::Result<Vec<_>, _>>()?
                    .to_sql(ty, out),
                Type::TEXT_ARRAY | Type::VARCHAR_ARRAY => v
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .to_sql(ty, out),
                _ => v.to_sql(ty, out),
            },
            Param::TextList(v) => v.to_sql(ty, out),
        }
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

fn time_to_sql(ms: i64, out: &mut BytesMut) -> std::result::Result<IsNull, BoxError> {
    postgres_protocol::types::timestamp_to_sql(
        ms.saturating_mul(1000).saturating_sub(PG_EPOCH_US),
        out,
    );
    Ok(IsNull::No)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(p: &Param, ty: &Type) -> Vec<u8> {
        let mut out = BytesMut::new();
        PgParam(p).to_sql(ty, &mut out).expect("encodes");
        out.to_vec()
    }

    #[test]
    fn decodes_scalars() {
        assert_eq!(
            decode(&Type::INT4, &7i32.to_be_bytes()).ok(),
            Some(Cell::Int(7))
        );
        assert_eq!(
            decode(&Type::INT8, &(-3i64).to_be_bytes()).ok(),
            Some(Cell::Int(-3))
        );
        assert_eq!(
            decode(&Type::FLOAT8, &1.5f64.to_be_bytes()).ok(),
            Some(Cell::Float(1.5))
        );
        assert_eq!(decode(&Type::BOOL, &[1]).ok(), Some(Cell::Bool(true)));
        assert_eq!(
            decode(&Type::VARCHAR, b"Line1/Pump3").ok(),
            Some(Cell::Text("Line1/Pump3".into()))
        );
        assert_eq!(
            decode(&Type::JSONB, b"\x01{}").ok(),
            Some(Cell::Other("jsonb".into()))
        );
    }

    #[test]
    fn decodes_timestamps_to_unix_ms() {
        // 2000-01-01T00:00:00Z
        assert_eq!(
            decode(&Type::TIMESTAMPTZ, &0i64.to_be_bytes()).ok(),
            Some(Cell::Time(946_684_800_000))
        );
        // 2026-12-01T00:00:00.123456Z
        let us = (1_796_083_200_123_456i64) - PG_EPOCH_US;
        assert_eq!(
            decode(&Type::TIMESTAMP, &us.to_be_bytes()).ok(),
            Some(Cell::Time(1_796_083_200_123))
        );
        // Before 1970 rounds down, not toward zero.
        assert_eq!(pg_micros_to_ms(-PG_EPOCH_US - 1), -1);
        // DATE: days since 2000-01-01.
        assert_eq!(
            decode(&Type::DATE, &1i32.to_be_bytes()).ok(),
            Some(Cell::Time(946_771_200_000))
        );
    }

    fn numeric(ndigits: u16, weight: i16, sign: u16, digits: &[u16]) -> Vec<u8> {
        let mut v = Vec::new();
        for w in [ndigits, weight as u16, sign, 0] {
            v.extend_from_slice(&w.to_be_bytes());
        }
        for d in digits {
            v.extend_from_slice(&d.to_be_bytes());
        }
        v
    }

    #[test]
    fn decodes_numeric() {
        // 12345.678 = [1, 2345, 6780] with weight 1
        let n = numeric_to_f64(&numeric(3, 1, 0, &[1, 2345, 6780])).expect("numeric");
        assert!((n - 12345.678).abs() < 1e-9);
        let neg = numeric_to_f64(&numeric(1, -1, 0x4000, &[5000])).expect("numeric");
        assert!((neg + 0.5).abs() < 1e-12);
        assert_eq!(numeric_to_f64(&numeric(0, 0, 0, &[])).ok(), Some(0.0));
        assert!(
            numeric_to_f64(&numeric(0, 0, 0xC000, &[]))
                .expect("nan")
                .is_nan()
        );
        assert!(numeric_to_f64(&[0, 1]).is_err());
    }

    #[test]
    fn encodes_params_for_the_inferred_type() {
        assert_eq!(encode(&Param::Int(5), &Type::INT4), 5i32.to_be_bytes());
        assert_eq!(encode(&Param::Int(5), &Type::INT8), 5i64.to_be_bytes());
        assert_eq!(
            encode(&Param::Time(946_684_800_001), &Type::INT8),
            946_684_800_001i64.to_be_bytes()
        );
        assert_eq!(
            encode(&Param::Time(946_684_800_001), &Type::TIMESTAMPTZ),
            1000i64.to_be_bytes()
        );
        assert_eq!(encode(&Param::Text("a b".into()), &Type::TEXT), b"a b");
        let mut out = BytesMut::new();
        assert!(
            PgParam(&Param::Int(1 << 40))
                .to_sql(&Type::INT4, &mut out)
                .is_err()
        );
    }
}
