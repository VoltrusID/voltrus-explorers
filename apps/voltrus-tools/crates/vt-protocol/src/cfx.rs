//! IPC-CFX (IPC-2591): JSON messages of electronics assembly equipment over AMQP 1.0.
//!
//! A client connects to a broker (or straight to an endpoint), subscribes to addresses and shows every message
//! with its envelope, body and what is wrong with it; it also sends point-to-point requests to an endpoint. Each
//! station heard from becomes a few points (state, counts, cycle time, OEE). The simulator plays an SMT line as
//! a CFX endpoint on this computer.

use serde::{Deserialize, Serialize};

/// AMQP's port; 5671 is AMQPS.
pub const CFX_PORT: u16 = 5672;
/// The simulator's default port (5672 is usually a local broker's).
pub const CFX_SIM_PORT: u16 = 5673;
/// The name shown for a CA certificate taken from a simulator (not a file).
pub const CFX_SIMULATOR_CA_FILE: &str = "Simulator's own CA";
/// The CFX handle Voltrus Tools sends requests as.
pub const CFX_DEFAULT_HANDLE: &str = "VOLTRUS.TOOLS";

/// Connect to a broker or an endpoint and watch its CFX messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfxClientSpec {
    /// `amqp://host:port` or `amqps://host:port`.
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Extra trusted CA certificates (PEM) for `amqps://`, read when the file was chosen.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_pem: String,
    /// The CA file's name, for display.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_file: String,
    /// Accept any server certificate (a lab broker with a self-signed one).
    #[serde(default)]
    pub accept_invalid_certs: bool,
    /// The AMQP virtual host (RabbitMQ: `vhost:<name>`); empty for the default.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub virtual_host: String,
    /// A client certificate for mutual TLS (sign-in by certificate, SASL EXTERNAL): the file's name. Set when
    /// this client signs in with a certificate ([`CfxAuthMode::Certificate`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_cert_file: String,
    /// The certificate (and its chain) as PEM; empty for a PKCS#12 bundle, which holds it with the key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_cert_pem: String,
    /// The private key's file name, for display.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_key_file: String,
    /// The private key as PEM. A secret: kept in the system's vault.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_key_pem: String,
    /// A PKCS#12 bundle (`.p12`, `.pfx`), base64. A secret: kept in the system's vault.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_pkcs12: String,
    /// The key's or bundle's password. A secret: kept in the system's vault.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_key_password: String,
    /// This side's CFX handle: the `Source` of its requests.
    pub handle: String,
    /// Addresses to receive from: broker queues (`/queues/cfx`), topics, or an endpoint's own source.
    pub subscriptions: Vec<String>,
    /// Ideal cycle time per station for OEE performance, ms; a station not listed is measured against its
    /// fastest cycle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ideal_cycles: Vec<CfxIdealCycle>,
}

impl Default for CfxClientSpec {
    fn default() -> Self {
        Self {
            url: format!("amqp://127.0.0.1:{CFX_PORT}"),
            username: String::new(),
            password: String::new(),
            ca_pem: String::new(),
            ca_file: String::new(),
            accept_invalid_certs: false,
            virtual_host: String::new(),
            client_cert_file: String::new(),
            client_cert_pem: String::new(),
            client_key_file: String::new(),
            client_key_pem: String::new(),
            client_pkcs12: String::new(),
            client_key_password: String::new(),
            handle: CFX_DEFAULT_HANDLE.into(),
            subscriptions: vec!["/queues/cfx".into()],
            ideal_cycles: Vec::new(),
        }
    }
}

/// How a CFX client signs in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CfxAuthMode {
    /// SASL ANONYMOUS.
    #[default]
    None,
    /// SASL PLAIN with a user name and password.
    Password,
    /// Mutual TLS with a client certificate; the server takes the identity from it (SASL EXTERNAL).
    Certificate,
}

impl CfxAuthMode {
    pub const ALL: [CfxAuthMode; 3] = [Self::None, Self::Password, Self::Certificate];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Password => "User name and password",
            Self::Certificate => "Client certificate",
        }
    }
}

impl CfxClientSpec {
    /// How this client signs in.
    pub fn auth_mode(&self) -> CfxAuthMode {
        if !self.client_cert_file.is_empty() {
            CfxAuthMode::Certificate
        } else if !self.username.is_empty() {
            CfxAuthMode::Password
        } else {
            CfxAuthMode::None
        }
    }

    /// Whether the client certificate is a PKCS#12 bundle (cert and key in one file).
    pub fn client_cert_is_pkcs12(&self) -> bool {
        is_pkcs12_name(&self.client_cert_file)
    }

    /// Whether the URL asks for TLS.
    pub fn tls(&self) -> bool {
        self.url.trim().to_ascii_lowercase().starts_with("amqps://")
    }

    /// `host:port` of the URL, without user info.
    pub fn host_port(&self) -> String {
        let url = self.url.trim();
        let rest = url
            .strip_prefix("amqps://")
            .or_else(|| url.strip_prefix("amqp://"))
            .unwrap_or(url);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let authority = authority
            .rsplit_once('@')
            .map_or(authority, |(_, host)| host);
        if authority.contains(':') && !authority.ends_with(']') {
            authority.to_owned()
        } else if authority.is_empty() {
            String::new()
        } else {
            format!("{authority}:{}", if self.tls() { 5671 } else { CFX_PORT })
        }
    }
}

/// Whether a file name is a PKCS#12 bundle's (`.p12`, `.pfx`).
pub fn is_pkcs12_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".p12") || name.ends_with(".pfx")
}

/// A station's ideal cycle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfxIdealCycle {
    pub handle: String,
    pub cycle_ms: u64,
}

/// Play an SMT line (placer, reflow oven, AOI) as CFX endpoints on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfxSimulatorSpec {
    pub bind: String,
    pub port: u16,
    /// Handle prefix: the stations are `<prefix>.PLACER01`, `.REFLOW01` and `.AOI01`.
    pub prefix: String,
    /// A board enters the line every takt, ms.
    pub takt_ms: u64,
    /// Clients must sign in with this user when set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Listen with TLS (AMQPS).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tls: bool,
    /// The simulator's own CA, made on this computer when TLS was turned on: it signs the server certificate
    /// (unless the user's own is set) and the client certificates handed out. Clients trust the simulator by
    /// trusting this certificate.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_pem: String,
    /// The CA's private key. A secret: kept in the system's vault.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca_key: String,
    /// The user's own server certificate instead of one from the simulator's CA: its file's name, the PEM
    /// certificate (empty for PKCS#12), the key's file name, the PEM key or the PKCS#12 bundle (base64) and
    /// its password (secrets, kept in the vault).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cert_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cert_pem: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_pem: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pkcs12: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_password: String,
    /// Refuse clients without a certificate signed by the simulator's CA or [`Self::client_ca_pem`]. Without
    /// it, a client may still present one and sign in with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_client_cert: bool,
    /// Another CA whose client certificates are accepted (a plant's own), PEM, and its file's name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_ca_pem: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_ca_file: String,
}

impl Default for CfxSimulatorSpec {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1".into(),
            port: CFX_SIM_PORT,
            prefix: "LINE1.SMT".into(),
            takt_ms: 4000,
            username: String::new(),
            password: String::new(),
            tls: false,
            ca_pem: String::new(),
            ca_key: String::new(),
            cert_file: String::new(),
            cert_pem: String::new(),
            key_file: String::new(),
            key_pem: String::new(),
            pkcs12: String::new(),
            key_password: String::new(),
            require_client_cert: false,
            client_ca_pem: String::new(),
            client_ca_file: String::new(),
        }
    }
}

impl CfxSimulatorSpec {
    pub const MIN_TAKT_MS: u64 = 1000;
    /// The address a client attaches to for the line's messages (any address but a handle works).
    pub const EVENTS_ADDRESS: &'static str = "cfx";

    /// Whether the server certificate is the user's own rather than one from the simulator's CA.
    pub fn own_certificate(&self) -> bool {
        !self.cert_file.is_empty()
    }

    /// A client that watches the line and can send its stations requests. With TLS it trusts the simulator's CA
    /// (when the simulator's certificate comes from it); a client certificate, when one is required, is issued
    /// by the app (`vt-engine`'s `cfx_tls::issue_client`).
    pub fn client(&self) -> CfxClientSpec {
        let host = match self.bind.as_str() {
            "0.0.0.0" | "127.0.0.1" if self.tls => "localhost".to_owned(),
            "0.0.0.0" => "127.0.0.1".to_owned(),
            "::" | "::1" if self.tls => "localhost".to_owned(),
            "::" => "[::1]".to_owned(),
            bind if bind.contains(':') => format!("[{bind}]"),
            bind => bind.to_owned(),
        };
        let trusted = self.tls && !self.own_certificate() && !self.ca_pem.is_empty();
        CfxClientSpec {
            url: format!(
                "{}://{host}:{}",
                if self.tls { "amqps" } else { "amqp" },
                self.port
            ),
            username: self.username.clone(),
            password: self.password.clone(),
            ca_pem: if trusted {
                self.ca_pem.clone()
            } else {
                String::new()
            },
            ca_file: if trusted {
                CFX_SIMULATOR_CA_FILE.into()
            } else {
                String::new()
            },
            subscriptions: vec![Self::EVENTS_ADDRESS.into()],
            ..CfxClientSpec::default()
        }
    }

    /// The stations' handles, in line order.
    pub fn handles(&self) -> Vec<String> {
        ["PLACER01", "REFLOW01", "AOI01"]
            .iter()
            .map(|station| format!("{}.{station}", self.prefix))
            .collect()
    }
}

/// How bad a problem with a message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CfxSeverity {
    Note,
    Warning,
    Error,
}

/// One problem with a message, at a JSON path (`MessageBody.Fault.Severity`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfxIssue {
    pub severity: CfxSeverity,
    pub path: String,
    pub message: String,
}

/// A CFX message as received (or sent), decoded and checked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CfxMessage {
    /// When it arrived (or was sent), ms since the epoch.
    pub at_ms: u64,
    /// Received (`Rx`) or sent (`Tx`).
    pub direction: crate::Direction,
    /// The address it came from or went to.
    pub address: String,
    /// `CFX.ResourcePerformance.StationStateChanged`; empty when it had none.
    pub name: String,
    pub source: String,
    pub target: String,
    pub request_id: String,
    pub unique_id: String,
    /// The envelope's `TimeStamp` as sent.
    pub time_stamp: String,
    /// The AMQP subject and content encoding.
    pub subject: String,
    pub encoding: String,
    pub bytes: u32,
    /// The envelope, pretty-printed (or the text that was not JSON).
    pub json: String,
    pub issues: Vec<CfxIssue>,
    /// No errors (warnings and notes are allowed).
    pub valid: bool,
}

impl CfxMessage {
    /// `StationStateChanged`.
    pub fn short_name(&self) -> &str {
        if self.name.is_empty() {
            "(no MessageName)"
        } else {
            self.name
                .rsplit_once('.')
                .map_or(self.name.as_str(), |(_, short)| short)
        }
    }

    pub fn worst(&self) -> Option<CfxSeverity> {
        self.issues.iter().map(|issue| issue.severity).max()
    }

    pub fn count(&self, severity: CfxSeverity) -> usize {
        self.issues
            .iter()
            .filter(|issue| issue.severity == severity)
            .count()
    }
}

/// A fault open on a station.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfxFault {
    pub code: String,
    pub severity: String,
    pub description: String,
    pub occurred: String,
}

/// What the client knows about one station (a CFX endpoint).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CfxStation {
    pub handle: String,
    /// The resource state code (1100) and its SDK name (`PRD_RegularWork`).
    pub state: Option<u16>,
    pub state_name: String,
    /// The SEMI E10 group: `PRD`, `SBY`, `ENG`, `SDT`, `USD`, `NST`.
    pub group: String,
    pub online: bool,
    pub faults: Vec<CfxFault>,
    pub work_started: u64,
    pub work_completed: u64,
    pub work_failed: u64,
    pub units_passed: u64,
    pub units_failed: u64,
    pub last_cycle_ms: Option<u64>,
    pub ideal_cycle_ms: Option<u64>,
    /// 0..=1 each.
    pub availability: Option<f64>,
    pub performance: Option<f64>,
    pub quality: Option<f64>,
    pub oee: Option<f64>,
    /// Time per state group, ms: PRD, SBY, ENG, SDT, USD, NST.
    pub group_ms: [u64; 6],
    /// Where it takes requests (`EndpointConnected`, `GetEndpointInformationResponse`).
    pub request_uri: String,
    pub request_address: String,
    /// From its endpoint information.
    pub friendly_name: String,
    pub vendor: String,
    pub model: String,
    pub serial: String,
    pub software_version: String,
    pub last_identifier: String,
    pub messages: u64,
}

/// The requests the inspector sends to an endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CfxRequestKind {
    GetEndpointInformation,
    AreYouThere,
    IdentifyUnits,
}

impl CfxRequestKind {
    pub const ALL: [CfxRequestKind; 3] = [
        Self::GetEndpointInformation,
        Self::AreYouThere,
        Self::IdentifyUnits,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::GetEndpointInformation => "GetEndpointInformation",
            Self::AreYouThere => "AreYouThere",
            Self::IdentifyUnits => "IdentifyUnits",
        }
    }
}

/// What a CFX client is asked to do besides its subscriptions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum CfxRequest {
    /// A point-to-point request to the endpoint `target` at `uri` (its request URI; empty: the connection's URL).
    /// Answered by [`CfxEvent::Reply`].
    Request {
        uri: String,
        target: String,
        kind: CfxRequestKind,
        timeout_ms: u64,
    },
    /// Publish an envelope (JSON) to an address; it is checked first and refused with its errors. Answered by
    /// [`crate::EventKind::Published`].
    Publish { address: String, json: String },
}

/// A request's answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CfxReply {
    pub response: CfxMessage,
    pub round_trip_us: u64,
}

/// A CFX session's events beside its points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cfx", content = "data", rename_all = "snake_case")]
pub enum CfxEvent {
    /// Messages that arrived (or went out) since the last batch, oldest first.
    Messages(Vec<CfxMessage>),
    /// Every station heard from, after a batch that changed one.
    Stations(Vec<CfxStation>),
    /// The answer to a [`CfxRequest::Request`].
    Reply {
        target: String,
        kind: CfxRequestKind,
        result: Result<Box<CfxReply>, String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_simulator_client_watches_its_events_and_shows_where_it_talks() {
        let sim = CfxSimulatorSpec {
            bind: "0.0.0.0".into(),
            username: "cfx".into(),
            password: "pw".into(),
            ..CfxSimulatorSpec::default()
        };
        let client = sim.client();
        assert_eq!(client.url, "amqp://127.0.0.1:5673");
        assert_eq!(client.subscriptions, vec!["cfx".to_owned()]);
        assert_eq!(
            (client.username.as_str(), client.password.as_str()),
            ("cfx", "pw")
        );
        assert_eq!(sim.handles()[2], "LINE1.SMT.AOI01");
        assert_eq!(client.host_port(), "127.0.0.1:5673");
        let tls = CfxClientSpec {
            url: "amqps://user:pw@broker.local".into(),
            ..CfxClientSpec::default()
        };
        assert!(tls.tls());
        assert_eq!(tls.host_port(), "broker.local:5671");
        let ipv6 = CfxSimulatorSpec {
            bind: "::1".into(),
            ..CfxSimulatorSpec::default()
        };
        assert_eq!(ipv6.client().url, "amqp://[::1]:5673");
    }

    #[test]
    fn specs_round_trip_and_old_files_read() {
        let spec = CfxClientSpec {
            ideal_cycles: vec![CfxIdealCycle {
                handle: "LINE1.SMT.PLACER01".into(),
                cycle_ms: 3000,
            }],
            ..CfxClientSpec::default()
        };
        let text = serde_json::to_string(&spec).expect("JSON");
        assert!(!text.contains("password"));
        assert_eq!(
            serde_json::from_str::<CfxClientSpec>(&text).ok(),
            Some(spec)
        );
        let minimal: CfxClientSpec =
            serde_json::from_str(r#"{"url":"amqp://h","handle":"X","subscriptions":[]}"#)
                .expect("reads");
        assert!(!minimal.accept_invalid_certs);
    }
}
