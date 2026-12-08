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
            handle: CFX_DEFAULT_HANDLE.into(),
            subscriptions: vec!["/queues/cfx".into()],
            ideal_cycles: Vec::new(),
        }
    }
}

impl CfxClientSpec {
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
        }
    }
}

impl CfxSimulatorSpec {
    pub const MIN_TAKT_MS: u64 = 1000;
    /// The address a client attaches to for the line's messages (any address but a handle works).
    pub const EVENTS_ADDRESS: &'static str = "cfx";

    /// A client that watches the line and can send its stations requests.
    pub fn client(&self) -> CfxClientSpec {
        let host = match self.bind.as_str() {
            "0.0.0.0" => "127.0.0.1".to_owned(),
            "::" => "[::1]".to_owned(),
            bind if bind.contains(':') => format!("[{bind}]"),
            bind => bind.to_owned(),
        };
        CfxClientSpec {
            url: format!("amqp://{host}:{}", self.port),
            username: self.username.clone(),
            password: self.password.clone(),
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
