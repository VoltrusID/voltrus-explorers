//! The network scan: which industrial protocols answer on a range of IPv4
//! addresses the user chose. Every probe only asks a device who it is (a
//! handshake, an identity read or a discovery request); none writes, and none
//! changes a device's state.
//!
//! The range is always the user's: nothing here picks one. It is parsed by
//! [`ScanRange::parse`] in the app (to warn and refuse before anything is sent)
//! and again in the engine, which refuses a range over [`SCAN_MAX_HOSTS`]
//! whatever the app said.

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::{BACNET_PORT, ENIP_PORT, OPCUA_PORT, Protocol, S7_PORT};

/// Ranges with more addresses than this (a /24 has 254) ask the user to
/// confirm before the scan starts.
pub const SCAN_WARN_HOSTS: u32 = 256;
/// Ranges with more addresses than this (a /22 has 1022) are refused.
pub const SCAN_MAX_HOSTS: u32 = 1024;
/// Connection attempts per second unless the user picks another rate.
pub const SCAN_DEFAULT_RATE: u32 = 50;
/// The rates the user can pick, in connection attempts per second.
pub const SCAN_RATES: [u32; 3] = [20, 50, 100];
/// The engine never goes faster than this, whatever it is asked.
pub const SCAN_MAX_RATE: u32 = 100;
/// How long one probe waits for a connection and an answer, in ms.
pub const SCAN_DEFAULT_TIMEOUT_MS: u64 = 800;
/// The longest a probe may be told to wait, in ms.
pub const SCAN_MAX_TIMEOUT_MS: u64 = 5_000;
/// Probes in flight at once, whatever the rate.
pub const SCAN_MAX_IN_FLIGHT: usize = 64;

/// What a probe looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanProtocol {
    /// Modbus TCP: FC 43/14 device identification, else one holding register
    /// read; an exception answer counts, it is still Modbus.
    Modbus,
    /// Siemens S7 (ISO-on-TCP): COTP and setup, then the SZL module
    /// identification. Read only: nothing is downloaded, written, started or
    /// stopped.
    S7,
    /// OPC UA: Hello/Acknowledge, then FindServers for the server's name.
    Opcua,
    /// MQTT: CONNECT/CONNACK without credentials, then DISCONNECT.
    Mqtt,
    /// MQTT over TLS (8883): the same, after a TLS handshake.
    MqttTls,
    /// EtherNet/IP: ListIdentity.
    Enip,
    /// BACnet/IP: Who-Is, answered by I-Am.
    Bacnet,
}

impl ScanProtocol {
    pub const ALL: [ScanProtocol; 7] = [
        ScanProtocol::Modbus,
        ScanProtocol::S7,
        ScanProtocol::Opcua,
        ScanProtocol::Mqtt,
        ScanProtocol::MqttTls,
        ScanProtocol::Enip,
        ScanProtocol::Bacnet,
    ];

    /// The port devices of this protocol listen on.
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Modbus => 502,
            Self::S7 => S7_PORT,
            Self::Opcua => OPCUA_PORT,
            Self::Mqtt => 1883,
            Self::MqttTls => 8883,
            Self::Enip => ENIP_PORT,
            Self::Bacnet => BACNET_PORT,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Modbus => "Modbus TCP",
            Self::S7 => "Siemens S7",
            Self::Opcua => "OPC UA",
            Self::Mqtt => "MQTT",
            Self::MqttTls => "MQTT (TLS)",
            Self::Enip => "EtherNet/IP",
            Self::Bacnet => "BACnet/IP",
        }
    }

    /// The protocol of the connection a hit opens.
    pub const fn protocol(self) -> Protocol {
        match self {
            Self::Modbus => Protocol::Modbus,
            Self::S7 => Protocol::S7,
            Self::Opcua => Protocol::Opcua,
            Self::Mqtt | Self::MqttTls => Protocol::Mqtt,
            Self::Enip => Protocol::Enip,
            Self::Bacnet => Protocol::Bacnet,
        }
    }

    /// Over UDP (one datagram each way) rather than a TCP connection.
    pub const fn udp(self) -> bool {
        matches!(self, Self::Enip | Self::Bacnet)
    }
}

/// One protocol on one port, tried on every address of the range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ScanProbe {
    pub protocol: ScanProtocol,
    pub port: u16,
}

impl ScanProbe {
    /// The protocol on its usual port.
    pub const fn standard(protocol: ScanProtocol) -> Self {
        Self {
            protocol,
            port: protocol.default_port(),
        }
    }
}

/// A scan the app asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSpec {
    /// As the user typed it: see [`ScanRange::parse`].
    pub range: String,
    pub probes: Vec<ScanProbe>,
    /// Connection attempts (TCP connects and UDP requests) per second, at most
    /// [`SCAN_MAX_RATE`].
    pub rate_per_s: u32,
    /// How long one probe waits, at most [`SCAN_MAX_TIMEOUT_MS`].
    pub timeout_ms: u64,
}

/// A contiguous range of IPv4 addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanRange {
    first: Ipv4Addr,
    last: Ipv4Addr,
}

/// How big a range is, against the limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeSize {
    /// Up to [`SCAN_WARN_HOSTS`] addresses.
    Fine,
    /// More than [`SCAN_WARN_HOSTS`]: scanned only once the user confirms.
    Large,
}

impl ScanRange {
    /// A CIDR block (`192.168.1.0/24`, without its network and broadcast
    /// addresses), a from–to range (`192.168.1.10-192.168.1.40`, or
    /// `192.168.1.10-40` within the last octet), one address, or `localhost`.
    /// IPv4 only; refuses ranges over [`SCAN_MAX_HOSTS`].
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Enter the addresses to scan, e.g. 192.168.1.0/24".into());
        }
        let range = if text.eq_ignore_ascii_case("localhost") {
            Self::one(Ipv4Addr::LOCALHOST)
        } else if let Some((base, prefix)) = text.split_once('/') {
            let base = ip(base)?;
            let prefix: u32 = prefix
                .trim()
                .parse()
                .ok()
                .filter(|prefix| *prefix <= 32)
                .ok_or_else(|| format!("“/{}” is not a prefix length (0 to 32)", prefix.trim()))?;
            let size = 1u64 << (32 - prefix);
            if size > u64::from(SCAN_MAX_HOSTS) + 2 {
                return Err(too_many(size.saturating_sub(2)));
            }
            let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
            let network = u32::from(base) & mask;
            let broadcast = network | !mask;
            // A /31 or /32 has no network or broadcast address to skip.
            let (first, last) = if prefix >= 31 {
                (network, broadcast)
            } else {
                (network + 1, broadcast - 1)
            };
            Self {
                first: first.into(),
                last: last.into(),
            }
        } else if let Some((from, to)) = text.split_once(['-', '–']) {
            let first = ip(from)?;
            let to = to.trim();
            let last = if to.contains('.') {
                ip(to)?
            } else {
                let octet: u8 = to
                    .parse()
                    .map_err(|_| format!("“{to}” is not an address or a last octet"))?;
                let [a, b, c, _] = first.octets();
                Ipv4Addr::new(a, b, c, octet)
            };
            if u32::from(last) < u32::from(first) {
                return Err(format!(
                    "The range ends ({last}) before it starts ({first})"
                ));
            }
            Self { first, last }
        } else {
            Self::one(ip(text)?)
        };
        let count = range.len();
        if count > SCAN_MAX_HOSTS {
            return Err(too_many(u64::from(count)));
        }
        for end in [range.first, range.last] {
            if end.is_multicast() || end.is_broadcast() || end.is_unspecified() {
                return Err(format!("{end} cannot be scanned"));
            }
        }
        Ok(range)
    }

    fn one(address: Ipv4Addr) -> Self {
        Self {
            first: address,
            last: address,
        }
    }

    pub fn first(&self) -> Ipv4Addr {
        self.first
    }

    pub fn last(&self) -> Ipv4Addr {
        self.last
    }

    /// How many addresses it holds.
    pub fn len(&self) -> u32 {
        u32::from(self.last) - u32::from(self.first) + 1
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn size(&self) -> RangeSize {
        if self.len() > SCAN_WARN_HOSTS {
            RangeSize::Large
        } else {
            RangeSize::Fine
        }
    }

    /// Every address, in order.
    pub fn hosts(&self) -> impl Iterator<Item = Ipv4Addr> + use<> {
        (u32::from(self.first)..=u32::from(self.last)).map(Ipv4Addr::from)
    }

    /// Whether it holds an address of this computer's loopback (127.0.0.0/8),
    /// where the app's own simulators listen.
    pub fn has_loopback(&self) -> bool {
        let (first, last) = (u32::from(self.first), u32::from(self.last));
        let (low, high) = (
            u32::from(Ipv4Addr::new(127, 0, 0, 0)),
            u32::from(Ipv4Addr::new(127, 255, 255, 255)),
        );
        first <= high && last >= low
    }
}

impl std::fmt::Display for ScanRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.first == self.last {
            write!(f, "{}", self.first)
        } else {
            write!(f, "{} – {}", self.first, self.last)
        }
    }
}

fn ip(text: &str) -> Result<Ipv4Addr, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("localhost") {
        return Ok(Ipv4Addr::LOCALHOST);
    }
    text.parse().map_err(|_| {
        if text.contains(':') {
            "IPv4 addresses only".to_owned()
        } else {
            format!("“{text}” is not an IPv4 address")
        }
    })
}

fn too_many(count: u64) -> String {
    format!(
        "That is {count} addresses; scan at most {SCAN_MAX_HOSTS} at a time (a /22). \
         Pick the subnet the devices are on."
    )
}

/// What answered, and how it describes itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanHit {
    /// The IPv4 address that answered.
    pub address: String,
    pub port: u16,
    /// Who made it, where the protocol says.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vendor: String,
    /// The product or model.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// The name the device was given (S7 station or module name, OPC UA
    /// application name).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub detail: ScanDetail,
}

impl ScanHit {
    pub fn protocol(&self) -> ScanProtocol {
        match self.detail {
            ScanDetail::Modbus { .. } => ScanProtocol::Modbus,
            ScanDetail::S7 { .. } => ScanProtocol::S7,
            ScanDetail::Opcua { .. } => ScanProtocol::Opcua,
            ScanDetail::Mqtt { tls: false, .. } => ScanProtocol::Mqtt,
            ScanDetail::Mqtt { tls: true, .. } => ScanProtocol::MqttTls,
            ScanDetail::Enip { .. } => ScanProtocol::Enip,
            ScanDetail::Bacnet { .. } => ScanProtocol::Bacnet,
        }
    }

    /// `address:port`.
    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }

    /// The identity in one line: vendor, model and name where known, else
    /// what the protocol did say.
    pub fn identity(&self) -> String {
        let parts: Vec<&str> = [self.vendor.as_str(), self.model.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let mut text = parts.join(" ");
        if !self.name.is_empty() && self.name != self.model {
            if text.is_empty() {
                text = self.name.clone();
            } else {
                text = format!("{text} · {}", self.name);
            }
        }
        if text.is_empty() {
            text = match &self.detail {
                ScanDetail::Modbus { .. } => "Modbus device (no identification)".into(),
                ScanDetail::S7 { .. } => "S7 CPU".into(),
                ScanDetail::Opcua { .. } => "OPC UA server".into(),
                ScanDetail::Mqtt { .. } => "MQTT broker".into(),
                ScanDetail::Enip { .. } => "EtherNet/IP device".into(),
                ScanDetail::Bacnet { .. } => "BACnet device".into(),
            };
        }
        text
    }

    /// Protocol details worth a second line: unit, rack and slot, sign-in.
    pub fn note(&self) -> String {
        match &self.detail {
            ScanDetail::Modbus { unit, identified } => {
                if *identified {
                    format!("Unit {unit}")
                } else {
                    format!("Unit {unit} · answered a register read")
                }
            }
            ScanDetail::S7 { rack, slot } => format!("Rack {rack}, slot {slot}"),
            ScanDetail::Opcua { endpoint } => endpoint.clone(),
            ScanDetail::Mqtt { login_needed, .. } => {
                if *login_needed {
                    "Needs a user name and password".into()
                } else {
                    "Accepts anonymous clients".into()
                }
            }
            ScanDetail::Enip {
                device_type,
                revision,
            } => {
                if revision.is_empty() {
                    device_type.clone()
                } else {
                    format!("{device_type} · rev {revision}")
                }
            }
            ScanDetail::Bacnet { instance } => format!("Device {instance}"),
        }
    }
}

/// What only one protocol says, and what its new connection needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "snake_case")]
pub enum ScanDetail {
    Modbus {
        unit: u8,
        /// Answered the device identification (FC 43/14), not only a read.
        identified: bool,
    },
    S7 {
        rack: u8,
        slot: u8,
    },
    Opcua {
        /// `opc.tcp://address:port`.
        endpoint: String,
    },
    Mqtt {
        tls: bool,
        /// The broker refused a client without credentials.
        login_needed: bool,
    },
    Enip {
        device_type: String,
        /// `major.minor`.
        revision: String,
    },
    Bacnet {
        instance: u32,
    },
}

/// Answers to [`crate::Command::ScanNetwork`], under the scan's id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scan", rename_all = "snake_case")]
pub enum ScanEvent {
    /// Probes finished so far, of all of them (addresses × probes).
    Progress { done: u32, total: u32 },
    /// Something answered.
    Found(ScanHit),
    /// The scan ended: `Err` when it could not start (a refused range).
    /// Stopped by the app ([`crate::Command::Close`] under the scan's id):
    /// `cancelled`.
    Done {
        result: Result<(), String>,
        cancelled: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(text: &str) -> ScanRange {
        ScanRange::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    #[test]
    fn cidr_blocks_skip_network_and_broadcast() {
        let block = range("192.168.1.77/24");
        assert_eq!(block.first(), Ipv4Addr::new(192, 168, 1, 1));
        assert_eq!(block.last(), Ipv4Addr::new(192, 168, 1, 254));
        assert_eq!(block.len(), 254);
        assert_eq!(block.size(), RangeSize::Fine);
        assert_eq!(range("10.0.0.4/30").len(), 2);
        assert_eq!(range("10.0.0.4/31").len(), 2);
        assert_eq!(range("10.0.0.4/32").len(), 1);
        assert_eq!(range("10.0.0.0/23").size(), RangeSize::Large);
        assert_eq!(range("10.0.0.0/22").len(), 1022);
    }

    #[test]
    fn from_to_ranges_and_single_addresses() {
        let span = range("192.168.1.10-192.168.1.40");
        assert_eq!(span.len(), 31);
        assert_eq!(range("192.168.1.10 - 40"), span);
        assert_eq!(range("192.168.1.10–40"), span);
        assert_eq!(range("10.1.2.3").len(), 1);
        assert_eq!(range("localhost"), range("127.0.0.1"));
        assert!(range("localhost").has_loopback());
        assert!(!span.has_loopback());
        let hosts: Vec<_> = range("10.0.0.254-10.0.1.1").hosts().collect();
        assert_eq!(
            hosts,
            [
                Ipv4Addr::new(10, 0, 0, 254),
                Ipv4Addr::new(10, 0, 0, 255),
                Ipv4Addr::new(10, 0, 1, 0),
                Ipv4Addr::new(10, 0, 1, 1)
            ]
        );
    }

    #[test]
    fn big_or_malformed_ranges_are_refused() {
        for text in [
            "",
            "10.0.0.0/8",
            "0.0.0.0/0",
            "10.0.0.0/21",
            "10.0.0.1-10.0.8.0",
            "10.0.0.9-3",
            "10.0.0.1-300",
            "10.0.0/24",
            "fe80::1",
            "10.0.0.0/33",
            "224.0.0.1",
            "255.255.255.255",
            "0.0.0.0",
            "plc.local",
        ] {
            assert!(ScanRange::parse(text).is_err(), "{text} was accepted");
        }
        let error = ScanRange::parse("10.0.0.0/16").unwrap_err();
        assert!(error.contains("65534 addresses"), "{error}");
    }

    #[test]
    fn hits_describe_themselves() {
        let hit = ScanHit {
            address: "192.168.0.10".into(),
            port: 102,
            vendor: "Siemens".into(),
            model: "CPU 1214C DC/DC/DC".into(),
            name: "Line 3".into(),
            detail: ScanDetail::S7 { rack: 0, slot: 1 },
        };
        assert_eq!(hit.protocol(), ScanProtocol::S7);
        assert_eq!(hit.identity(), "Siemens CPU 1214C DC/DC/DC · Line 3");
        assert_eq!(hit.note(), "Rack 0, slot 1");
        assert_eq!(hit.endpoint(), "192.168.0.10:102");
        let broker = ScanHit {
            address: "127.0.0.1".into(),
            port: 8883,
            vendor: String::new(),
            model: String::new(),
            name: String::new(),
            detail: ScanDetail::Mqtt {
                tls: true,
                login_needed: true,
            },
        };
        assert_eq!(broker.protocol(), ScanProtocol::MqttTls);
        assert_eq!(broker.identity(), "MQTT broker");
        let event = ScanEvent::Found(broker);
        let json = serde_json::to_string(&event).expect("serializes");
        assert_eq!(
            serde_json::from_str::<ScanEvent>(&json).expect("parses"),
            event
        );
    }
}
