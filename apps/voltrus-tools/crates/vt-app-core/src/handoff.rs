//! "Open in Voltrus Tools" from a single-protocol Explorer: a
//! `voltrus-voltrus-tools://open?…` link that carries one connection's
//! address, never its secrets.
//!
//! ```text
//! voltrus-voltrus-tools://open?v=1&from=modbus-poll&kind=modbus-tcp&name=Boiler&host=10.0.0.5&port=502&unit=3
//! ```
//!
//! - `from`: the Explorer's slug (shown in the toast), optional.
//! - `kind`: which client to make; without it the link only brings Tools
//!   forward. Each kind reads its own fields and ignores the rest:
//!   `modbus-tcp` host, port, unit · `modbus-rtu` serial, baud, parity
//!   (`N`/`E`/`O`), stop, unit · `mqtt` host, port, tls, topic · `opcua` url
//!   · `bacnet` host, port, device · `s7` host, port, rack, slot · `dnp3`
//!   host, port, master, outstation · `enip` host, port, path · `nats` host,
//!   port, tls, subject · `secsgem` host, port, device · `serial` serial,
//!   baud, parity, stop · `mtconnect` url · `focas` host, port · `can`
//!   bitrate.
//! - Passwords, tokens, keys and user names are never read from a link.
//!
//! The Explorers build these links in `packages/mt-ui/src/toolsCatalog.ts`;
//! keep the two in step. Nothing connects on its own: the app adds the
//! connection and opens it, and the user presses Connect.

use std::collections::HashMap;

use vt_protocol::{
    BacnetClientSpec, CanClientSpec, Dnp3MasterSpec, EnipClientSpec, FocasClientSpec, ModbusLink,
    ModbusMasterSpec, MqttClientSpec, MqttSubscription, MtconnectClientSpec, NatsClientSpec,
    NatsSubscription, OpcuaClientSpec, Parity, S7ClientSpec, SecsGemClientSpec, SerialLink,
    SerialMonitorSpec, SessionSpec,
};

/// The link's host part (`voltrus-voltrus-tools://open`).
pub const ACTION: &str = "open";
/// The only version of the link format.
pub const VERSION: &str = "1";
const MAX_NAME: usize = 64;
const MAX_FIELD: usize = 256;

/// What an "Open in Voltrus Tools" link asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Handoff {
    /// The Explorer it came from, e.g. `modbus-poll`.
    pub from: Option<String>,
    /// Name for the new connection.
    pub name: String,
    /// The connection to add; `None`: just bring the app forward.
    pub spec: Option<SessionSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HandoffError {
    #[error("this link is from a newer Explorer; update Voltrus Tools to open it")]
    Version,
    #[error("the link's {0} is not valid")]
    Field(&'static str),
    #[error("Voltrus Tools can't open {0} connections from a link")]
    Kind(String),
}

/// Whether `url` is an "Open in Voltrus Tools" link (any other link of the
/// app's scheme, such as the sign-in redirect, is not).
pub fn is_handoff(url: &str) -> bool {
    split(url).is_some_and(|(action, _)| action.eq_ignore_ascii_case(ACTION))
}

/// `scheme://action?query` → (action, query).
pub(crate) fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.trim().split_once("://")?.1;
    let (action, query) = rest.split_once('?').unwrap_or((rest, ""));
    Some((action.trim_end_matches('/'), query))
}

/// Read an "Open in Voltrus Tools" link.
pub fn parse(url: &str) -> Result<Handoff, HandoffError> {
    let query = match split(url) {
        Some((action, query)) if action.eq_ignore_ascii_case(ACTION) => query,
        _ => return Err(HandoffError::Field("address")),
    };
    let fields = decode_query(query)?;
    match fields.get("v").map(String::as_str) {
        None | Some(VERSION) => {}
        Some(_) => return Err(HandoffError::Version),
    }
    let from = fields
        .get("from")
        .map(|from| slug(from).ok_or(HandoffError::Field("from")))
        .transpose()?;
    let read = Fields(&fields);
    let spec = match fields.get("kind").map(String::as_str) {
        None | Some("") => None,
        Some(kind) => Some(spec_for(kind, &read)?),
    };
    let name = match fields.get("name").map(|name| clean_name(name)) {
        Some(name) if !name.is_empty() => name,
        _ => spec.as_ref().map(default_name).unwrap_or_default(),
    };
    Ok(Handoff { from, name, spec })
}

fn spec_for(kind: &str, f: &Fields) -> Result<SessionSpec, HandoffError> {
    Ok(match kind {
        "modbus-tcp" => {
            let mut spec = ModbusMasterSpec {
                link: ModbusLink::Tcp {
                    host: f.host("host")?,
                    port: f.num("port", 502)?,
                },
                ..ModbusMasterSpec::default()
            };
            spec.unit_id = f.num("unit", spec.unit_id)?;
            SessionSpec::ModbusMaster(spec)
        }
        "modbus-rtu" => {
            let mut spec = ModbusMasterSpec {
                link: ModbusLink::Rtu(f.serial()?),
                ..ModbusMasterSpec::default()
            };
            spec.unit_id = f.num("unit", spec.unit_id)?;
            SessionSpec::ModbusMaster(spec)
        }
        "mqtt" => {
            let mut spec = MqttClientSpec {
                host: f.host("host")?,
                ..MqttClientSpec::default()
            };
            spec.tls = f.flag("tls")?;
            spec.port = f.num("port", if spec.tls { 8883 } else { spec.port })?;
            if let Some(topic) = f.text("topic")? {
                if !vt_protocol::valid_filter(&topic) {
                    return Err(HandoffError::Field("topic"));
                }
                spec.subscriptions = vec![MqttSubscription::new(topic)];
            }
            SessionSpec::MqttClient(spec)
        }
        "opcua" => {
            let endpoint = f.text("url")?.ok_or(HandoffError::Field("url"))?;
            if !endpoint.starts_with("opc.tcp://") || endpoint.contains(char::is_whitespace) {
                return Err(HandoffError::Field("url"));
            }
            SessionSpec::OpcuaClient(OpcuaClientSpec {
                endpoint,
                ..OpcuaClientSpec::default()
            })
        }
        "bacnet" => {
            let mut spec = BacnetClientSpec {
                host: f.host("host")?,
                ..BacnetClientSpec::default()
            };
            spec.port = f.num("port", spec.port)?;
            if f.has("device") {
                let device: u32 = f.num("device", 0)?;
                if device > 4_194_302 {
                    return Err(HandoffError::Field("device"));
                }
                spec.device_instance = Some(device);
            }
            SessionSpec::BacnetClient(spec)
        }
        "s7" => {
            let mut spec = S7ClientSpec {
                host: f.host("host")?,
                ..S7ClientSpec::default()
            };
            spec.port = f.num("port", spec.port)?;
            spec.rack = f.num("rack", spec.rack)?;
            spec.slot = f.num("slot", spec.slot)?;
            if spec.rack > 7 || spec.slot > 31 {
                return Err(HandoffError::Field("rack or slot"));
            }
            SessionSpec::S7Client(spec)
        }
        "dnp3" => {
            let mut spec = Dnp3MasterSpec {
                host: f.host("host")?,
                ..Dnp3MasterSpec::default()
            };
            spec.port = f.num("port", spec.port)?;
            spec.master_address = f.num("master", spec.master_address)?;
            spec.outstation_address = f.num("outstation", spec.outstation_address)?;
            if spec.master_address > vt_protocol::DNP3_MAX_ADDRESS
                || spec.outstation_address > vt_protocol::DNP3_MAX_ADDRESS
            {
                return Err(HandoffError::Field("address"));
            }
            SessionSpec::Dnp3Master(spec)
        }
        "enip" => {
            let mut spec = EnipClientSpec {
                host: f.host("host")?,
                ..EnipClientSpec::default()
            };
            spec.port = f.num("port", spec.port)?;
            if let Some(path) = f.text("path")? {
                if !path
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ',' || c == ' ')
                {
                    return Err(HandoffError::Field("path"));
                }
                spec.route_path = path;
            }
            SessionSpec::EnipClient(spec)
        }
        "nats" => {
            let mut spec = NatsClientSpec {
                host: f.host("host")?,
                ..NatsClientSpec::default()
            };
            spec.tls = f.flag("tls")?;
            spec.port = f.num("port", spec.port)?;
            if let Some(subject) = f.text("subject")? {
                if !vt_protocol::valid_subject_filter(&subject) {
                    return Err(HandoffError::Field("subject"));
                }
                spec.subscriptions = vec![NatsSubscription::new(subject)];
            }
            SessionSpec::NatsClient(spec)
        }
        "secsgem" => {
            let mut spec = SecsGemClientSpec {
                host: f.host("host")?,
                ..SecsGemClientSpec::default()
            };
            spec.port = f.num("port", spec.port)?;
            spec.device_id = f.num("device", spec.device_id)?;
            if spec.device_id > 0x7FFF {
                return Err(HandoffError::Field("device"));
            }
            SessionSpec::SecsGemClient(spec)
        }
        "serial" => SessionSpec::SerialMonitor(SerialMonitorSpec {
            link: f.serial()?,
            ..SerialMonitorSpec::default()
        }),
        "mtconnect" => {
            let url = f.text("url")?.ok_or(HandoffError::Field("url"))?;
            if !(url.starts_with("http://") || url.starts_with("https://"))
                || url.contains(char::is_whitespace)
            {
                return Err(HandoffError::Field("url"));
            }
            SessionSpec::MtconnectClient(MtconnectClientSpec {
                url,
                ..MtconnectClientSpec::default()
            })
        }
        "focas" => {
            let mut spec = FocasClientSpec {
                host: f.host("host")?,
                ..FocasClientSpec::default()
            };
            spec.port = f.num("port", spec.port)?;
            SessionSpec::FocasClient(spec)
        }
        "can" => {
            let mut spec = CanClientSpec::default();
            spec.bitrate = f.num("bitrate", spec.bitrate)?;
            if !vt_protocol::CAN_BITRATES.contains(&spec.bitrate) {
                return Err(HandoffError::Field("bitrate"));
            }
            SessionSpec::CanClient(spec)
        }
        other => return Err(HandoffError::Kind(slug(other).unwrap_or_default())),
    })
}

/// A name for a connection the link did not name: "Modbus 10.0.0.5".
fn default_name(spec: &SessionSpec) -> String {
    let protocol = spec.protocol().name();
    let address = match spec {
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: ModbusLink::Tcp { host, .. },
            ..
        }) => host.clone(),
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: ModbusLink::Rtu(link),
            ..
        }) => link.port.clone(),
        SessionSpec::SerialMonitor(spec) => spec.link.port.clone(),
        SessionSpec::MqttClient(spec) => spec.host.clone(),
        SessionSpec::OpcuaClient(spec) => spec.endpoint.clone(),
        SessionSpec::BacnetClient(spec) => spec.host.clone(),
        SessionSpec::S7Client(spec) => spec.host.clone(),
        SessionSpec::Dnp3Master(spec) => spec.host.clone(),
        SessionSpec::EnipClient(spec) => spec.host.clone(),
        SessionSpec::NatsClient(spec) => spec.host.clone(),
        SessionSpec::SecsGemClient(spec) => spec.host.clone(),
        SessionSpec::MtconnectClient(spec) => spec.url.clone(),
        SessionSpec::FocasClient(spec) => spec.host.clone(),
        _ => String::new(),
    };
    clean_name(&format!("{protocol} {address}"))
}

struct Fields<'a>(&'a HashMap<String, String>);

impl Fields<'_> {
    fn has(&self, key: &str) -> bool {
        self.0.get(key).is_some_and(|value| !value.is_empty())
    }

    fn text(&self, key: &'static str) -> Result<Option<String>, HandoffError> {
        match self.0.get(key).map(|value| value.trim()) {
            None | Some("") => Ok(None),
            Some(value) if value.len() > MAX_FIELD || value.chars().any(char::is_control) => {
                Err(HandoffError::Field(key))
            }
            Some(value) => Ok(Some(value.to_owned())),
        }
    }

    fn num<T: std::str::FromStr>(&self, key: &'static str, default: T) -> Result<T, HandoffError> {
        match self.text(key)? {
            None => Ok(default),
            Some(value) => value.parse().map_err(|_| HandoffError::Field(key)),
        }
    }

    fn flag(&self, key: &'static str) -> Result<bool, HandoffError> {
        match self.text(key)?.as_deref() {
            None | Some("0" | "false") => Ok(false),
            Some("1" | "true") => Ok(true),
            Some(_) => Err(HandoffError::Field(key)),
        }
    }

    /// A host name or IP address (IPv6 with or without brackets).
    fn host(&self, key: &'static str) -> Result<String, HandoffError> {
        let host = self.text(key)?.ok_or(HandoffError::Field(key))?;
        valid_host(&host).ok_or(HandoffError::Field(key))
    }

    fn serial(&self) -> Result<SerialLink, HandoffError> {
        let port = self.text("serial")?.ok_or(HandoffError::Field("serial"))?;
        let mut link = SerialLink {
            port,
            ..SerialLink::default()
        };
        link.baud = self.num("baud", link.baud)?;
        link.stop_bits = self.num("stop", link.stop_bits)?;
        if link.baud == 0 || !matches!(link.stop_bits, 1 | 2) {
            return Err(HandoffError::Field("baud or stop bits"));
        }
        link.parity = match self.text("parity")?.as_deref() {
            None | Some("N" | "n") => Parity::None,
            Some("E" | "e") => Parity::Even,
            Some("O" | "o") => Parity::Odd,
            Some(_) => return Err(HandoffError::Field("parity")),
        };
        Ok(link)
    }
}

/// A host name or IP address (IPv6 with or without brackets), without the
/// brackets; `None` for anything else.
pub(crate) fn valid_host(host: &str) -> Option<String> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let ok = !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'));
    ok.then(|| host.to_owned())
}

/// Lowercase letters, digits and dashes, at most 40 characters.
pub(crate) fn slug(text: &str) -> Option<String> {
    let ok = !text.is_empty()
        && text.len() <= 40
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    ok.then(|| text.to_owned())
}

/// Control characters dropped, spaces collapsed, at most 64 characters.
pub(crate) fn clean_name(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ").chars().take(MAX_NAME).collect()
}

/// `a=1&b=x%20y` → {a: 1, b: x y}; `+` is a space. A repeated key keeps its
/// first value.
pub(crate) fn decode_query(query: &str) -> Result<HashMap<String, String>, HandoffError> {
    let mut fields = HashMap::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(key).ok_or(HandoffError::Field("address"))?;
        let value = percent_decode(value).ok_or(HandoffError::Field("address"))?;
        fields.entry(key).or_insert(value);
    }
    Ok(fields)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = text.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "voltrus-voltrus-tools://open?v=1&from=modbus-poll";

    fn parse_ok(query: &str) -> Handoff {
        parse(&format!("{BASE}&{query}")).unwrap()
    }

    #[test]
    fn recognises_only_open_links() {
        assert!(is_handoff("voltrus-voltrus-tools://open?kind=mqtt&host=a"));
        assert!(is_handoff("VOLTRUS-voltrus-tools://OPEN"));
        assert!(is_handoff("voltrus-voltrus-tools://open/"));
        assert!(!is_handoff(
            "voltrus-voltrus-tools://connect?code=c1&state=s"
        ));
        assert!(!is_handoff("not a link"));
    }

    #[test]
    fn modbus_tcp_carries_host_port_and_unit() {
        let handoff = parse_ok("kind=modbus-tcp&name=Boiler%201&host=10.0.0.5&port=1502&unit=3");
        assert_eq!(handoff.from.as_deref(), Some("modbus-poll"));
        assert_eq!(handoff.name, "Boiler 1");
        let Some(SessionSpec::ModbusMaster(spec)) = handoff.spec else {
            panic!("{handoff:?}")
        };
        assert_eq!(
            spec.link,
            ModbusLink::Tcp {
                host: "10.0.0.5".into(),
                port: 1502
            }
        );
        assert_eq!(spec.unit_id, 3);
        assert_eq!(spec.blocks, ModbusMasterSpec::default().blocks);
    }

    #[test]
    fn modbus_rtu_reads_the_serial_line() {
        let handoff =
            parse_ok("kind=modbus-rtu&serial=%2Fdev%2FttyUSB0&baud=19200&parity=E&stop=1&unit=7");
        let Some(SessionSpec::ModbusMaster(spec)) = handoff.spec else {
            panic!()
        };
        let ModbusLink::Rtu(link) = spec.link else {
            panic!()
        };
        assert_eq!(link.port, "/dev/ttyUSB0");
        assert_eq!(
            (link.baud, link.parity, link.stop_bits),
            (19200, Parity::Even, 1)
        );
        assert_eq!(spec.unit_id, 7);
        assert_eq!(handoff.name, "Modbus /dev/ttyUSB0");
    }

    #[test]
    fn mqtt_takes_topic_and_tls_but_never_credentials() {
        let handoff = parse_ok(
            "kind=mqtt&host=broker.local&tls=1&topic=plant%2F%2B%2Ftemp&username=u&password=p",
        );
        let Some(SessionSpec::MqttClient(spec)) = handoff.spec else {
            panic!()
        };
        assert_eq!(spec.host, "broker.local");
        assert!(spec.tls);
        assert_eq!(spec.port, 8883);
        assert_eq!(spec.subscriptions[0].filter, "plant/+/temp");
        assert!(spec.username.is_empty() && spec.password.is_empty());
    }

    #[test]
    fn every_kind_parses() {
        for query in [
            "kind=opcua&url=opc.tcp%3A%2F%2F10.0.0.9%3A4840",
            "kind=bacnet&host=10.0.0.20&device=1234",
            "kind=s7&host=192.168.0.1&rack=0&slot=1",
            "kind=dnp3&host=10.1.1.1&master=1&outstation=10",
            "kind=enip&host=10.0.0.30&path=1,0",
            "kind=nats&host=nats.local&subject=plant.%3E",
            "kind=secsgem&host=10.0.0.40&port=5000&device=0",
            "kind=serial&serial=COM3&baud=115200",
            "kind=mtconnect&url=http%3A%2F%2F10.0.0.50%3A5000",
            "kind=focas&host=10.0.0.60",
            "kind=can&bitrate=250000",
        ] {
            let handoff = parse_ok(query);
            assert!(handoff.spec.is_some(), "{query}");
            assert!(!handoff.name.is_empty(), "{query}");
        }
    }

    #[test]
    fn without_a_kind_it_only_opens_the_app() {
        let handoff = parse("voltrus-voltrus-tools://open?from=ethercat-explorer").unwrap();
        assert_eq!(handoff.spec, None);
        assert_eq!(handoff.from.as_deref(), Some("ethercat-explorer"));
    }

    #[test]
    fn bad_fields_are_refused() {
        for (query, error) in [
            ("kind=modbus-tcp&host=a%20b", HandoffError::Field("host")),
            ("kind=modbus-tcp&host=a;rm", HandoffError::Field("host")),
            (
                "kind=modbus-tcp&host=a&port=70000",
                HandoffError::Field("port"),
            ),
            ("kind=modbus-tcp", HandoffError::Field("host")),
            ("kind=opcua&url=http%3A%2F%2Fx", HandoffError::Field("url")),
            ("kind=s7&host=a&rack=9", HandoffError::Field("rack or slot")),
            (
                "kind=mqtt&host=a&topic=a%2F%23%2Fb",
                HandoffError::Field("topic"),
            ),
            ("kind=can&bitrate=12345", HandoffError::Field("bitrate")),
            ("kind=ethercat", HandoffError::Kind("ethercat".into())),
        ] {
            assert_eq!(parse(&format!("{BASE}&{query}")), Err(error), "{query}");
        }
        assert_eq!(
            parse("voltrus-voltrus-tools://open?v=2&kind=mqtt&host=a"),
            Err(HandoffError::Version)
        );
        assert_eq!(
            parse("voltrus-voltrus-tools://open?from=Bad%20App"),
            Err(HandoffError::Field("from"))
        );
        assert!(parse("voltrus-voltrus-tools://open?name=%ZZ").is_err());
    }

    #[test]
    fn names_are_cleaned_and_bounded() {
        let long = "x".repeat(200);
        let handoff = parse_ok(&format!("kind=mqtt&host=a&name={long}"));
        assert_eq!(handoff.name.len(), MAX_NAME);
        let handoff = parse_ok("kind=mqtt&host=a&name=%0A%20Line%09%201%20");
        assert_eq!(handoff.name, "Line 1");
    }
}
