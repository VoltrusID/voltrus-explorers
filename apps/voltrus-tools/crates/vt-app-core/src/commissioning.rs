//! "Open in Voltrus Tools" from Voltrus Commissioning: a
//! `voltrus-tools://open?…` link for one point of a project's I/O list.
//!
//! ```text
//! voltrus-tools://open?v=1&protocol=s7&endpoint=10.3.1.10:102&address=IW264&tag=LT-1101
//!   &type=AI&eu=%25&lo=0&hi=100&project=<project id>&point=<point id>
//!   &report=https://app.commissioning.voltrus.id/api/v1/live/readings
//! ```
//!
//! Commissioning builds these in `src/shared/deeplinks.ts` and documents them
//! in `docs/deep-links.md`; keep the two in step.
//!
//! - `v`: `1`, or absent.
//! - `project`, `point`: required ids (letters, digits, `-`, `_`, and for
//!   the point `.` and `:`), at most 64 characters.
//! - `protocol`: `modbus`, `s7`, `opcua`, `enip`, `dnp3`, `bacnet`, `mqtt`
//!   make a connection; `plc` does when its endpoint is an `opc.tcp://` URL.
//!   Any other name only shows the point.
//! - `endpoint`: `host:port`, `[v6]:port` or a host (the protocol's default
//!   port), or an `opc.tcp://` URL for OPC UA. `unit`: the Modbus unit id.
//! - `address`: the point as the I/O list writes it. Modbus `holding:100`
//!   (`input`, `coil`, `discrete`; the 0-based protocol address) or a
//!   5/6-digit reference (`40101`, `300001`, 1-based); S7 `IW264`,
//!   `DB1.DBX0.0`; OPC UA `ns=2;s=Tank.Level`; EtherNet/IP a tag
//!   (`Local:1:I.Data.3`); MQTT a topic. The connection then reads just
//!   that point. An address Tools can't read is shown, not refused.
//! - `tag`, `type`, `eu`, `lo`, `hi`: shown with the point.
//! - `report`: the live-verify endpoint; `https://` (or `http://` to this
//!   computer). Its origin also gives the project's page, `<origin>/p/<project>`.
//!
//! A link never connects: the app shows the connection editor filled in, and
//! the user checks the address and presses Save and connect. Credentials
//! are never read from a link.

use std::collections::HashMap;

use vt_protocol::{
    Area, BACNET_PORT, BacnetClientSpec, DNP3_PORT, DataType, Dnp3MasterSpec, ENIP_PORT,
    EnipAddress, EnipClientSpec, EnipPoint, ModbusLink, ModbusMasterSpec, MqttClientSpec,
    MqttSubscription, OPCUA_PORT, OpcuaClientSpec, OpcuaNode, RegisterBlock, S7_PORT, S7Address,
    S7ClientSpec, S7TagSpec, S7Type, S7Width, SessionSpec,
};

use crate::handoff::{clean_name, decode_query, slug, split, valid_host};

/// The link's host part (`voltrus-tools://open`).
pub const ACTION: &str = "open";
/// The only version of the link format.
pub const VERSION: &str = "1";

const MAX_ID: usize = 64;
const MAX_TAG: usize = 64;
const MAX_TYPE: usize = 8;
const MAX_EU: usize = 16;
const MAX_NUMBER: usize = 32;
const MAX_ADDRESS: usize = 256;
const MAX_URL: usize = 512;
const MODBUS_PORT: u16 = 502;
const MQTT_PORT: u16 = 1883;

/// A point from Voltrus Commissioning.
#[derive(Clone, Debug, PartialEq)]
pub struct CommissioningLink {
    pub project: String,
    pub point: String,
    /// The I/O list's tag, e.g. `LT-1101`; may be empty.
    pub tag: String,
    /// DI, DO, AI, AO or COMM; may be empty.
    pub io_type: String,
    /// Engineering unit; may be empty.
    pub eu: String,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    /// Lower case; may be empty.
    pub protocol: String,
    /// As the link wrote it (validated); may be empty.
    pub endpoint: String,
    pub unit: Option<u8>,
    pub address: String,
    /// The live-verify endpoint.
    pub report: Option<String>,
    /// The project's page in Commissioning, from the report's origin.
    pub project_url: Option<String>,
    /// The connection to offer; `None` when Tools can't make one.
    pub prefill: Option<Prefill>,
    /// What the user should check, in sentences.
    pub notes: Vec<String>,
}

/// A connection for the editor to show, not yet saved.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefill {
    pub name: String,
    pub spec: SessionSpec,
    /// The point to select once the session lists its points.
    pub focus: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("this link is from a newer Voltrus Commissioning; update Voltrus Tools to open it")]
    Version,
    #[error("the link has no {0}")]
    Missing(&'static str),
    #[error("the link's {0} is not valid")]
    Field(&'static str),
}

impl CommissioningLink {
    /// The point's name: its tag, or its id.
    pub fn label(&self) -> &str {
        if self.tag.is_empty() {
            &self.point
        } else {
            &self.tag
        }
    }

    /// "AI · 0 – 100 %": the type, range and unit that are known.
    pub fn details(&self) -> String {
        let number = |value: f64| {
            let text = format!("{value}");
            text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
        };
        let range = match (self.lo, self.hi) {
            (Some(lo), Some(hi)) => format!("{} – {}", number(lo), number(hi)),
            (Some(lo), None) => format!("from {}", number(lo)),
            (None, Some(hi)) => format!("up to {}", number(hi)),
            (None, None) => String::new(),
        };
        let range = match (range.is_empty(), self.eu.is_empty()) {
            (true, true) => String::new(),
            (true, false) => self.eu.clone(),
            (false, true) => range,
            (false, false) => format!("{range} {}", self.eu),
        };
        [self.io_type.as_str(), range.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Read a Commissioning link.
pub fn parse(url: &str) -> Result<CommissioningLink, LinkError> {
    let query = match split(url) {
        Some((action, query)) if action.eq_ignore_ascii_case(ACTION) => query,
        _ => return Err(LinkError::Field("address")),
    };
    if url.len() > 8 * 1024 {
        return Err(LinkError::Field("length"));
    }
    let fields = decode_query(query).map_err(|_| LinkError::Field("encoding"))?;
    let f = Fields(&fields);
    match f.text("v", 4)?.as_deref() {
        None | Some(VERSION) => {}
        Some(_) => return Err(LinkError::Version),
    }
    let project = f.id("project", false)?;
    let point = f.id("point", true)?;
    let tag = f
        .text("tag", MAX_TAG)?
        .map(|tag| clean_name(&tag))
        .unwrap_or_default();
    let io_type = match f.text("type", MAX_TYPE)? {
        Some(kind) if kind.chars().all(|c| c.is_ascii_alphanumeric()) => kind.to_ascii_uppercase(),
        Some(_) => return Err(LinkError::Field("type")),
        None => String::new(),
    };
    let eu = f.text("eu", MAX_EU)?.unwrap_or_default();
    let lo = f.number("lo")?;
    let hi = f.number("hi")?;
    let protocol = match f.text("protocol", 40)? {
        Some(protocol) => {
            slug(&protocol.to_ascii_lowercase()).ok_or(LinkError::Field("protocol"))?
        }
        None => String::new(),
    };
    let endpoint = f.text("endpoint", MAX_ADDRESS)?.unwrap_or_default();
    let unit = match f.text("unit", 3)? {
        Some(unit) => Some(unit.parse::<u8>().map_err(|_| LinkError::Field("unit"))?),
        None => None,
    };
    let address = f.text("address", MAX_ADDRESS)?.unwrap_or_default();
    let report = f
        .text("report", MAX_URL)?
        .map(|report| origin(&report).map(|origin| (report, origin)))
        .transpose()?;
    let project_url = report
        .as_ref()
        .map(|(_, origin)| format!("{origin}/p/{project}"));
    let mut link = CommissioningLink {
        project,
        point,
        tag,
        io_type,
        eu,
        lo,
        hi,
        protocol,
        endpoint,
        unit,
        address,
        report: report.map(|(report, _)| report),
        project_url,
        prefill: None,
        notes: Vec::new(),
    };
    link.prefill = prefill(&mut link)?;
    Ok(link)
}

/// The connection for the link's protocol, endpoint and address.
fn prefill(link: &mut CommissioningLink) -> Result<Option<Prefill>, LinkError> {
    let name = clean_name(link.label());
    let opc_url = link.endpoint.starts_with("opc.tcp://");
    let protocol = match link.protocol.as_str() {
        "plc" if opc_url => "opcua",
        "" => {
            link.notes.push(
                "The I/O list names no protocol for this point: add the connection by hand.".into(),
            );
            return Ok(None);
        }
        other => other,
    };
    let default_port = match protocol {
        "modbus" => MODBUS_PORT,
        "s7" => S7_PORT,
        "opcua" => OPCUA_PORT,
        "enip" => ENIP_PORT,
        "dnp3" => DNP3_PORT,
        "bacnet" => BACNET_PORT,
        "mqtt" => MQTT_PORT,
        other => {
            link.notes.push(format!(
                "Voltrus Tools can't open {other} points from a link yet: add the connection by \
                 hand."
            ));
            return Ok(None);
        }
    };
    if link.endpoint.is_empty() {
        link.notes.push(
            "The I/O list has no endpoint for this point: enter the device's address.".into(),
        );
    }
    let target = if link.endpoint.is_empty() || (protocol == "opcua" && opc_url) {
        None
    } else {
        Some(host_port(&link.endpoint, default_port)?)
    };
    let address = link.address.clone();
    let mut focus = None;
    let unread = |link: &mut CommissioningLink, what: &str| {
        if !address.is_empty() {
            link.notes.push(format!(
                "Voltrus Tools can't read the address “{address}” as {what}: add the point by hand."
            ));
        }
    };
    let spec = match protocol {
        "modbus" => {
            let mut spec = ModbusMasterSpec::default();
            if let Some((host, port)) = target {
                spec.link = ModbusLink::Tcp { host, port };
            }
            if let Some(unit) = link.unit {
                spec.unit_id = unit;
            }
            match modbus_address(&address) {
                Some((area, start)) => {
                    let signed = link.lo.is_some_and(|lo| lo < 0.0);
                    spec.blocks = vec![RegisterBlock {
                        name: name.clone(),
                        area,
                        start,
                        count: 1,
                        data_type: if signed { DataType::I16 } else { DataType::U16 },
                        unit: link.eu.clone(),
                        scale: 1.0,
                        offset: 0.0,
                    }];
                    focus = Some(name.clone());
                }
                None => unread(link, "a Modbus register"),
            }
            SessionSpec::ModbusMaster(spec)
        }
        "s7" => {
            let mut spec = S7ClientSpec::default();
            if let Some((host, port)) = target {
                (spec.host, spec.port) = (host, port);
            }
            match address.parse::<S7Address>() {
                Ok(parsed) => {
                    let analog = matches!(link.io_type.as_str(), "AI" | "AO");
                    let data_type = match parsed.width {
                        S7Width::DWord if analog => S7Type::Real,
                        _ => parsed.types()[0],
                    };
                    spec.tags = vec![S7TagSpec {
                        name: name.clone(),
                        address: parsed,
                        data_type,
                        unit: link.eu.clone(),
                    }];
                    focus = Some(name.clone());
                }
                Err(_) => unread(link, "an S7 address"),
            }
            SessionSpec::S7Client(spec)
        }
        "opcua" => {
            let mut spec = OpcuaClientSpec::default();
            if opc_url {
                spec.endpoint = opc_endpoint(&link.endpoint)?;
            } else if let Some((host, port)) = target {
                let host = if host.contains(':') {
                    format!("[{host}]")
                } else {
                    host
                };
                spec.endpoint = format!("opc.tcp://{host}:{port}");
            }
            if node_id(&address) {
                spec.nodes = vec![OpcuaNode::new(address.clone(), name.clone())];
                focus = Some(name.clone());
            } else {
                unread(link, "an OPC UA node id");
            }
            SessionSpec::OpcuaClient(spec)
        }
        "enip" => {
            let mut spec = EnipClientSpec::default();
            if let Some((host, port)) = target {
                (spec.host, spec.port) = (host, port);
            }
            match EnipAddress::parse(&address) {
                Ok(parsed) if !address.is_empty() => {
                    spec.points = vec![EnipPoint {
                        name: name.clone(),
                        address: parsed,
                        unit: link.eu.clone(),
                    }];
                    focus = Some(name.clone());
                }
                _ => unread(link, "an EtherNet/IP tag"),
            }
            SessionSpec::EnipClient(spec)
        }
        "mqtt" => {
            let mut spec = MqttClientSpec::default();
            if let Some((host, port)) = target {
                (spec.host, spec.port) = (host, port);
            }
            if vt_protocol::valid_filter(&address) {
                spec.subscriptions = vec![MqttSubscription::new(address.clone())];
            } else {
                unread(link, "an MQTT topic");
            }
            SessionSpec::MqttClient(spec)
        }
        "dnp3" => {
            let mut spec = Dnp3MasterSpec::default();
            if let Some((host, port)) = target {
                (spec.host, spec.port) = (host, port);
            }
            if !address.is_empty() {
                link.notes.push(format!(
                    "Find “{address}” in the outstation's points once connected."
                ));
            }
            SessionSpec::Dnp3Master(spec)
        }
        _ => {
            let mut spec = BacnetClientSpec::default();
            if let Some((host, port)) = target {
                (spec.host, spec.port) = (host, port);
            }
            if !address.is_empty() {
                link.notes.push(format!(
                    "Find “{address}” in the device's objects once connected."
                ));
            }
            SessionSpec::BacnetClient(spec)
        }
    };
    Ok(Some(Prefill { name, spec, focus }))
}

/// `holding:100` (0-based) or `40101` / `400101` (1-based) → (area, start).
fn modbus_address(address: &str) -> Option<(Area, u16)> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if let Some((area, number)) = address.split_once(':') {
        let area = match area.trim().to_ascii_lowercase().as_str() {
            "holding" | "hr" | "4x" => Area::Holding,
            "input" | "ir" | "3x" => Area::Input,
            "coil" | "coils" | "co" | "0x" => Area::Coil,
            "discrete" | "di" | "1x" => Area::Discrete,
            _ => return None,
        };
        let number = number.trim();
        return digits(number)
            .then(|| number.parse().ok())
            .flatten()
            .map(|n| (area, n));
    }
    if !digits(address) || !matches!(address.len(), 5 | 6) {
        return None;
    }
    let area = match address.as_bytes()[0] {
        b'0' => Area::Coil,
        b'1' => Area::Discrete,
        b'3' => Area::Input,
        b'4' => Area::Holding,
        _ => return None,
    };
    let reference: u32 = address[1..].parse().ok()?;
    let start = reference.checked_sub(1)?;
    Some((area, u16::try_from(start).ok()?))
}

/// `host:port`, `[v6]:port`, `host`, `[v6]` or a bare IPv6 address.
fn host_port(endpoint: &str, default: u16) -> Result<(String, u16), LinkError> {
    let bad = || LinkError::Field("endpoint");
    let (host, port) = if let Some(rest) = endpoint.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or_else(bad)?;
        match after {
            "" => (host, None),
            _ => (host, Some(after.strip_prefix(':').ok_or_else(bad)?)),
        }
    } else {
        match endpoint.matches(':').count() {
            0 => (endpoint, None),
            1 => endpoint
                .split_once(':')
                .map(|(host, port)| (host, Some(port)))
                .ok_or_else(bad)?,
            _ => (endpoint, None),
        }
    };
    let host = valid_host(host).ok_or_else(bad)?;
    let port = match port {
        None => default,
        Some(port) if port.bytes().all(|b| b.is_ascii_digit()) => port
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or_else(bad)?,
        Some(_) => return Err(bad()),
    };
    Ok((host, port))
}

/// An `opc.tcp://host[:port][/path]` URL with a valid host and port.
fn opc_endpoint(url: &str) -> Result<String, LinkError> {
    let bad = || LinkError::Field("endpoint");
    let rest = url.strip_prefix("opc.tcp://").ok_or_else(bad)?;
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains('@') || url.contains(char::is_whitespace) {
        return Err(bad());
    }
    host_port(authority, OPCUA_PORT)?;
    Ok(url.to_owned())
}

/// What an OPC UA node id starts with: `ns=`, `nsu=`, `i=`, `s=`, `g=`, `b=`.
fn node_id(text: &str) -> bool {
    ["ns=", "nsu=", "i=", "s=", "g=", "b="]
        .iter()
        .any(|prefix| text.starts_with(prefix))
        && text.len() > 2
}

/// The `scheme://host[:port]` of a report URL: `https://`, or `http://` to
/// this computer; no user name, nothing but a host and port.
fn origin(url: &str) -> Result<String, LinkError> {
    let bad = || LinkError::Field("report");
    if url.contains(char::is_whitespace) {
        return Err(bad());
    }
    let (scheme, rest) = url.split_once("://").ok_or_else(bad)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err(bad());
    }
    let (host, _) = host_port(authority, 443).map_err(|_| bad())?;
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1");
    match scheme {
        "https" => {}
        "http" if local => {}
        _ => return Err(bad()),
    }
    Ok(format!("{scheme}://{authority}"))
}

struct Fields<'a>(&'a HashMap<String, String>);

impl Fields<'_> {
    /// A trimmed value without control characters, at most `max` bytes.
    fn text(&self, key: &'static str, max: usize) -> Result<Option<String>, LinkError> {
        match self.0.get(key).map(|value| value.trim()) {
            None | Some("") => Ok(None),
            Some(value) if value.len() > max || value.chars().any(char::is_control) => {
                Err(LinkError::Field(key))
            }
            Some(value) => Ok(Some(value.to_owned())),
        }
    }

    /// A required id: letters, digits, `-`, `_` (and `.`, `:` if `dotted`).
    fn id(&self, key: &'static str, dotted: bool) -> Result<String, LinkError> {
        let id = self.text(key, MAX_ID)?.ok_or(LinkError::Missing(key))?;
        let ok = id.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_')
                || (dotted && matches!(c, '.' | ':'))
        });
        if ok {
            Ok(id)
        } else {
            Err(LinkError::Field(key))
        }
    }

    fn number(&self, key: &'static str) -> Result<Option<f64>, LinkError> {
        match self.text(key, MAX_NUMBER)? {
            None => Ok(None),
            Some(text) => match text.parse::<f64>() {
                Ok(value) if value.is_finite() && value.abs() <= 1e15 => Ok(Some(value)),
                _ => Err(LinkError::Field(key)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "voltrus-tools://open?v=1&protocol=s7&endpoint=10.3.1.10:102&address=IW264\
        &tag=LT-1101&type=AI&eu=%25&lo=0&hi=100&project=3f9c2b1e-0000-4000-8000-000000000001\
        &point=pt_42&report=https%3A%2F%2Fapp.commissioning.voltrus.id%2Fapi%2Fv1%2Flive%2Freadings";

    fn link(query: &str) -> Result<CommissioningLink, LinkError> {
        parse(&format!(
            "voltrus-tools://open?v=1&project=p1&point=pt1&tag=TT-1&{query}"
        ))
    }

    fn prefilled(query: &str) -> SessionSpec {
        link(query).unwrap().prefill.expect(query).spec
    }

    #[test]
    fn the_documented_link_parses() {
        let link = parse(DOC).unwrap();
        assert_eq!(link.project, "3f9c2b1e-0000-4000-8000-000000000001");
        assert_eq!(link.point, "pt_42");
        assert_eq!(link.label(), "LT-1101");
        assert_eq!(link.details(), "AI · 0 – 100 %");
        assert_eq!(
            link.report.as_deref(),
            Some("https://app.commissioning.voltrus.id/api/v1/live/readings")
        );
        assert_eq!(
            link.project_url.as_deref(),
            Some("https://app.commissioning.voltrus.id/p/3f9c2b1e-0000-4000-8000-000000000001")
        );
        let prefill = link.prefill.unwrap();
        assert_eq!(prefill.name, "LT-1101");
        assert_eq!(prefill.focus.as_deref(), Some("LT-1101"));
        let SessionSpec::S7Client(spec) = prefill.spec else {
            panic!()
        };
        assert_eq!((spec.host.as_str(), spec.port), ("10.3.1.10", 102));
        assert_eq!(spec.tags.len(), 1);
        assert_eq!(spec.tags[0].address.to_string(), "IW264");
        assert_eq!(spec.tags[0].unit, "%");
        assert!(link.notes.is_empty(), "{:?}", link.notes);
    }

    #[test]
    fn modbus_takes_endpoint_unit_and_register() {
        let SessionSpec::ModbusMaster(spec) =
            prefilled("protocol=modbus&endpoint=10.0.0.5:1502&unit=3&address=holding:100&lo=-50")
        else {
            panic!()
        };
        assert_eq!(
            spec.link,
            ModbusLink::Tcp {
                host: "10.0.0.5".into(),
                port: 1502
            }
        );
        assert_eq!(spec.unit_id, 3);
        assert_eq!(spec.blocks.len(), 1);
        let block = &spec.blocks[0];
        assert_eq!(
            (block.area, block.start, block.count),
            (Area::Holding, 100, 1)
        );
        assert_eq!(block.data_type, DataType::I16);
        assert_eq!(block.name, "TT-1");
    }

    #[test]
    fn modbus_addresses() {
        for (text, expected) in [
            ("holding:0", Some((Area::Holding, 0))),
            ("HR:7", Some((Area::Holding, 7))),
            ("input:65535", Some((Area::Input, 65535))),
            ("coil:3", Some((Area::Coil, 3))),
            ("di:4", Some((Area::Discrete, 4))),
            ("40001", Some((Area::Holding, 0))),
            ("40101", Some((Area::Holding, 100))),
            ("300001", Some((Area::Input, 0))),
            ("465536", Some((Area::Holding, 65535))),
            ("00001", Some((Area::Coil, 0))),
            ("10010", Some((Area::Discrete, 9))),
            ("input:65536", None),
            ("holding:-1", None),
            ("holding:", None),
            ("40000", None),
            ("465537", None),
            ("20001", None),
            ("100", None),
            ("xx:1", None),
        ] {
            assert_eq!(modbus_address(text), expected, "{text}");
        }
    }

    #[test]
    fn every_protocol_prefills() {
        let SessionSpec::OpcuaClient(spec) = prefilled(
            "protocol=opcua&endpoint=opc.tcp%3A%2F%2F10.0.0.9%3A4840%2Fserver\
             &address=ns%3D2%3Bs%3DTank.Level",
        ) else {
            panic!()
        };
        assert_eq!(spec.endpoint, "opc.tcp://10.0.0.9:4840/server");
        assert_eq!(spec.nodes[0].node_id, "ns=2;s=Tank.Level");
        let SessionSpec::OpcuaClient(spec) = prefilled("protocol=opcua&endpoint=%5B%3A%3A1%5D")
        else {
            panic!()
        };
        assert_eq!(spec.endpoint, "opc.tcp://[::1]:4840");
        let SessionSpec::OpcuaClient(_) =
            prefilled("protocol=plc&endpoint=opc.tcp%3A%2F%2Fplc.local%3A4840")
        else {
            panic!()
        };
        let SessionSpec::EnipClient(spec) =
            prefilled("protocol=enip&endpoint=10.0.0.30&address=Local%3A1%3AI.Data.3")
        else {
            panic!()
        };
        assert_eq!((spec.host.as_str(), spec.port), ("10.0.0.30", ENIP_PORT));
        assert_eq!(spec.points.len(), 1);
        let SessionSpec::Dnp3Master(spec) = prefilled("protocol=dnp3&endpoint=10.1.1.1:20001")
        else {
            panic!()
        };
        assert_eq!(spec.port, 20001);
        let SessionSpec::BacnetClient(spec) = prefilled("protocol=bacnet&endpoint=10.0.0.20")
        else {
            panic!()
        };
        assert_eq!(spec.port, BACNET_PORT);
        let SessionSpec::MqttClient(spec) =
            prefilled("protocol=mqtt&endpoint=broker.local&address=plant%2Ftank%2Flevel")
        else {
            panic!()
        };
        assert_eq!(spec.subscriptions[0].filter, "plant/tank/level");
        let SessionSpec::S7Client(spec) =
            prefilled("protocol=S7&endpoint=10.0.0.1&type=AI&address=DB1.DBD4")
        else {
            panic!()
        };
        assert_eq!(spec.tags[0].data_type, S7Type::Real);
    }

    #[test]
    fn what_tools_cant_open_is_shown_not_refused() {
        for query in [
            "protocol=plc&endpoint=10.0.0.1:502",
            "protocol=profinet",
            "",
        ] {
            let link = link(query).unwrap();
            assert_eq!(link.prefill, None, "{query}");
            assert_eq!(link.notes.len(), 1, "{query}");
        }
        // An address Tools can't read keeps the connection, without the point.
        let link = link("protocol=s7&endpoint=10.0.0.1&address=Q99X").unwrap();
        let prefill = link.prefill.unwrap();
        assert_eq!(prefill.focus, None);
        let SessionSpec::S7Client(spec) = prefill.spec else {
            panic!()
        };
        assert!(spec.tags.iter().all(|tag| tag.name != "TT-1"));
        assert!(link.notes[0].contains("Q99X"));
        // No endpoint: the protocol's editor, to fill in.
        let link = self::link("protocol=modbus&address=40001").unwrap();
        assert!(link.prefill.is_some());
        assert!(link.notes[0].contains("no endpoint"));
    }

    #[test]
    fn hostile_and_malformed_links_are_refused() {
        for (query, error) in [
            (
                "protocol=modbus&endpoint=a%20b",
                LinkError::Field("endpoint"),
            ),
            (
                "protocol=modbus&endpoint=a;rm%20-rf",
                LinkError::Field("endpoint"),
            ),
            (
                "protocol=modbus&endpoint=host:0",
                LinkError::Field("endpoint"),
            ),
            (
                "protocol=modbus&endpoint=host:70000",
                LinkError::Field("endpoint"),
            ),
            (
                "protocol=modbus&endpoint=host:+1",
                LinkError::Field("endpoint"),
            ),
            (
                "protocol=modbus&endpoint=[::1]x",
                LinkError::Field("endpoint"),
            ),
            (
                "protocol=opcua&endpoint=opc.tcp%3A%2F%2Fu%40evil",
                LinkError::Field("endpoint"),
            ),
            ("unit=256", LinkError::Field("unit")),
            ("unit=-1", LinkError::Field("unit")),
            ("lo=NaN", LinkError::Field("lo")),
            ("hi=inf", LinkError::Field("hi")),
            ("hi=1e400", LinkError::Field("hi")),
            ("type=A%20I", LinkError::Field("type")),
            ("protocol=Bad%20Proto", LinkError::Field("protocol")),
            ("eu=%1B%5B31m", LinkError::Field("eu")),
            ("report=javascript%3Aalert(1)", LinkError::Field("report")),
            (
                "report=file%3A%2F%2F%2Fetc%2Fpasswd",
                LinkError::Field("report"),
            ),
            (
                "report=http%3A%2F%2Fevil.example%2Fx",
                LinkError::Field("report"),
            ),
            (
                "report=https%3A%2F%2Fuser%40evil.example%2Fx",
                LinkError::Field("report"),
            ),
            ("report=https%3A%2F%2Fa%20b", LinkError::Field("report")),
            ("address=%ZZ", LinkError::Field("encoding")),
        ] {
            assert_eq!(link(query), Err(error), "{query}");
        }
        let long = "x".repeat(300);
        assert_eq!(
            link(&format!("address={long}")),
            Err(LinkError::Field("address"))
        );
        let bare = "voltrus-tools://open?project=p&point=x";
        assert_eq!(
            parse(&format!("{bare}&tag={long}")),
            Err(LinkError::Field("tag"))
        );
        assert_eq!(
            parse(&format!("{bare}&tag=a%0Ab")),
            Err(LinkError::Field("tag"))
        );
        assert_eq!(
            parse("voltrus-tools://open?v=2&project=p&point=x"),
            Err(LinkError::Version)
        );
        assert_eq!(
            parse("voltrus-tools://open?point=x"),
            Err(LinkError::Missing("project"))
        );
        assert_eq!(
            parse("voltrus-tools://open?project=p"),
            Err(LinkError::Missing("point"))
        );
        assert_eq!(
            parse("voltrus-tools://open?project=..%2F..&point=x"),
            Err(LinkError::Field("project"))
        );
        assert_eq!(
            parse("voltrus-tools://open?project=p&point=a%2Fb"),
            Err(LinkError::Field("point"))
        );
        assert!(parse("voltrus-tools://connect?project=p&point=x").is_err());
        let huge = format!(
            "voltrus-tools://open?project=p&point=x&{}",
            "a=b&".repeat(4000)
        );
        assert_eq!(parse(&huge), Err(LinkError::Field("length")));
    }

    #[test]
    fn credentials_in_a_link_are_ignored() {
        let SessionSpec::MqttClient(spec) =
            prefilled("protocol=mqtt&endpoint=broker&username=u&password=p&token=t")
        else {
            panic!()
        };
        assert!(spec.username.is_empty() && spec.password.is_empty());
    }

    #[test]
    fn a_local_report_url_is_allowed_over_http() {
        let link =
            link("report=http%3A%2F%2Flocalhost%3A8787%2Fapi%2Fv1%2Flive%2Freadings").unwrap();
        assert_eq!(
            link.project_url.as_deref(),
            Some("http://localhost:8787/p/p1")
        );
    }

    #[test]
    fn details_show_what_is_known() {
        let link = link("type=DI").unwrap();
        assert_eq!(link.details(), "DI");
        let link = self::link("eu=bar&hi=2.5").unwrap();
        assert_eq!(link.details(), "up to 2.5 bar");
        let bare = parse("voltrus-tools://open?project=p&point=pt.1").unwrap();
        assert_eq!(bare.label(), "pt.1");
        assert_eq!(bare.details(), "");
    }
}
