//! The MCP tools: names, JSON schemas, and what each call does.
//!
//! Effect classes follow the assistant's (`docs/ai-assistant.md`): every
//! tool here is `read`, `local` (a simulator on 127.0.0.1) or, with
//! `--allow-scan`, `network`. There is no `write` tool; `prepare_write`
//! returns a command and sends nothing.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;
use vt_protocol::{
    Area, Command as EngineCommand, DataType, EventKind, ModbusLink, ModbusMasterSpec,
    RegisterBlock, SessionId, SessionSpec, SessionState,
};

use super::Server;
use super::allow::normalize;
use crate::args::{OpcuaArgs, S7Args, ScanArgs};
use crate::commands::{self, Found};
use crate::{output, specs, target, workspace};

/// A refused or failed call, told to the agent as a tool error.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The safety rules said no; the message says what the person can do.
    Refused(String),
    /// Bad arguments, or the device didn't answer.
    Failed(String),
}

impl Refusal {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Refused(_) => "refused",
            Self::Failed(_) => "failed",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Refused(message) | Self::Failed(message) => message,
        }
    }
}

fn failed(message: impl Into<String>) -> Refusal {
    Refusal::Failed(message.into())
}

/// A simulator the agent started.
#[derive(Clone, Debug)]
pub struct Simulator {
    pub id: u64,
    pub session: SessionId,
    pub protocol: &'static str,
    pub template: Option<String>,
    pub address: String,
}

/// Most simulators the agent may run at once.
const MAX_SIMULATORS: usize = 8;
/// Most rows a read returns.
const MAX_ROWS: usize = 500;

fn tool(
    name: &str,
    title: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {
            "title": title,
            "readOnlyHint": read_only,
            "destructiveHint": false,
            "idempotentHint": read_only,
            "openWorldHint": true,
        },
    })
}

fn device_properties(extra: Value) -> Value {
    let mut properties = json!({
        "connection": {
            "type": "string",
            "description": "A saved connection's name or id (list_connections)."
        },
        "address": {
            "type": "string",
            "description": "host:port the person allowed (voltrus mcp --allow) or a simulator you started. Use connection when there is one."
        },
    });
    if let (Some(base), Some(extra)) = (properties.as_object_mut(), extra.as_object()) {
        base.extend(extra.clone());
    }
    properties
}

/// Every tool, as `tools/list` returns it.
pub fn definitions() -> Vec<Value> {
    vec![
        tool(
            "list_connections",
            "List saved connections",
            "The devices, brokers and simulators saved in Voltrus Tools: id, name, protocol and role. Hosts and passwords are never shown.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "get_connection",
            "Describe a saved connection",
            "What a saved connection reads: its register blocks, tags, nodes or topics. No host or password.",
            json!({ "connection": { "type": "string", "description": "Its name or id." } }),
            &["connection"],
            true,
        ),
        tool(
            "read_points",
            "Read a saved connection",
            "Connect to a saved client connection, read every point once (or only the ones named) and disconnect. Values, units, quality and raw words.",
            json!({
                "connection": { "type": "string", "description": "Its name or id." },
                "points": { "type": "array", "items": { "type": "string" }, "description": "Only these points, by name or address." }
            }),
            &["connection"],
            true,
        ),
        tool(
            "read_modbus",
            "Read Modbus registers",
            "Read Modbus TCP registers or bits once from a saved Modbus connection's device or an allowed address. Addresses are 0-based (HR 0 is 40001).",
            device_properties(json!({
                "unit": { "type": "integer", "minimum": 0, "maximum": 255, "description": "Unit id (default 1, or the saved connection's)." },
                "area": { "type": "string", "enum": ["holding", "input", "coil", "discrete"] },
                "start": { "type": "integer", "minimum": 0, "maximum": 65535 },
                "count": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Number of values (not registers)." },
                "type": { "type": "string", "enum": ["u16", "i16", "i32", "f32", "f64"], "description": "Register type (default u16)." },
                "order": { "type": "string", "enum": ["abcd", "cdab", "badc"], "description": "Word order of 32/64-bit values (default abcd)." }
            })),
            &["area", "start", "count"],
            true,
        ),
        tool(
            "read_opcua",
            "Read OPC UA variables",
            "Read OPC UA variables once by node id from a saved OPC UA connection's server or an allowed endpoint.",
            device_properties(json!({
                "nodes": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 200, "description": "Node ids, e.g. ns=2;s=Plant.Temperature." }
            })),
            &["nodes"],
            true,
        ),
        tool(
            "browse_opcua",
            "Browse OPC UA",
            "One level of an OPC UA server's address space: children of a node (Objects by default) with their class, data type and node id.",
            device_properties(json!({
                "node_id": { "type": "string", "description": "The node to list (default Objects)." }
            })),
            &[],
            true,
        ),
        tool(
            "read_s7",
            "Read Siemens S7 tags",
            "Read S7 tags once (DB1.DBD0, MW20:int, I0.3) from a saved S7 connection's PLC or an allowed address.",
            device_properties(json!({
                "tags": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 200 },
                "rack": { "type": "integer", "minimum": 0, "maximum": 7 },
                "slot": { "type": "integer", "minimum": 0, "maximum": 31 }
            })),
            &["tags"],
            true,
        ),
        tool(
            "read_mqtt",
            "Listen to MQTT",
            "Subscribe to a saved MQTT connection's broker (or an allowed one) for a few seconds and return the messages received.",
            device_properties(json!({
                "topics": { "type": "array", "items": { "type": "string" }, "description": "Topic filters (default the saved connection's, or #)." },
                "seconds": { "type": "integer", "minimum": 1, "maximum": 30, "description": "How long to listen (default 5)." },
                "max_messages": { "type": "integer", "minimum": 1, "maximum": 500, "description": "Stop after this many (default 50)." }
            })),
            &[],
            true,
        ),
        tool(
            "list_templates",
            "List simulator templates",
            "The device templates the simulators can play.",
            json!({ "protocol": { "type": "string", "enum": ["modbus", "s7", "opcua"] } }),
            &[],
            true,
        ),
        tool(
            "start_simulator",
            "Start a simulator",
            "Run a simulated device on this computer (127.0.0.1 only) until the server stops. Returns its address, which read_modbus, read_opcua, read_s7 and read_mqtt accept.",
            json!({
                "protocol": { "type": "string", "enum": ["modbus", "opcua", "mqtt", "s7"] },
                "template": { "type": "string", "description": "A template id (list_templates); the protocol's default otherwise." },
                "port": { "type": "integer", "minimum": 1024, "maximum": 65535, "description": "A free port is picked otherwise." }
            }),
            &["protocol"],
            false,
        ),
        tool(
            "list_simulators",
            "List running simulators",
            "The simulators started in this session and their addresses.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "stop_simulator",
            "Stop a simulator",
            "Stop a simulator started in this session.",
            json!({ "simulator_id": { "type": "integer", "minimum": 1 } }),
            &["simulator_id"],
            false,
        ),
        tool(
            "scan_network",
            "Scan the network",
            "Find BACnet/IP (Who-Is) or EtherNet/IP (ListIdentity) devices. Only when the person started the server with --allow-scan; otherwise returns the command for them to run.",
            json!({
                "kind": { "type": "string", "enum": ["bacnet", "enip"] },
                "targets": { "type": "array", "items": { "type": "string" }, "description": "Allowed host:port addresses to ask directly, besides the broadcast." },
                "wait_ms": { "type": "integer", "minimum": 200, "maximum": 10000 }
            }),
            &["kind"],
            true,
        ),
        tool(
            "prepare_write",
            "Prepare a write for the person",
            "Never writes. Returns the exact voltrus command that writes value to a saved connection's point, for the person to check and run themselves (it shows the current value and asks for --yes).",
            json!({
                "connection": { "type": "string", "description": "A saved connection's name or id." },
                "point": { "type": "string", "description": "The point's name or address (read_points shows them)." },
                "value": { "type": "string", "description": "The value to write." }
            }),
            &["connection", "point", "value"],
            true,
        ),
    ]
}

/// What a call was about, for the log.
pub fn target_of(arguments: &Value) -> String {
    ["connection", "address", "kind", "protocol"]
        .iter()
        .find_map(|key| arguments.get(*key).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned()
}

/// The arguments as logged (no tool takes a secret today).
pub fn loggable(arguments: &Value) -> Value {
    arguments.clone()
}

fn string<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn integer(arguments: &Value, key: &str) -> Result<Option<u64>, Refusal> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| failed(format!("{key} must be a whole number"))),
    }
}

fn strings(arguments: &Value, key: &str) -> Result<Vec<String>, Refusal> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(|text| text.trim().to_owned())
                    .ok_or_else(|| failed(format!("{key} must be a list of strings")))
            })
            .collect(),
        Some(_) => Err(failed(format!("{key} must be a list of strings"))),
    }
}

/// Where a device tool goes (short-lived: the size difference is fine).
#[allow(clippy::large_enum_variant)]
enum Device {
    Saved(workspace::Summary, SessionSpec),
    Address(String),
}

impl Server {
    fn saved(&self) -> Result<vt_app_core::Workspace, Refusal> {
        let Some(path) = &self.workspace else {
            return Ok(vt_app_core::Workspace::default());
        };
        workspace::load(path, true).map_err(failed)
    }

    fn saved_connection(&self, key: &str) -> Result<(workspace::Summary, SessionSpec), Refusal> {
        let saved = self.saved()?;
        let connection = workspace::find(&saved, key).map_err(failed)?;
        Ok((
            workspace::summary(connection, false),
            connection.spec.clone(),
        ))
    }

    /// The device of a tool call: a saved connection, or an address the
    /// person allowed. Exactly one of the two.
    fn device(&self, arguments: &Value, default_port: u16) -> Result<Device, Refusal> {
        match (
            string(arguments, "connection"),
            string(arguments, "address"),
        ) {
            (Some(_), Some(_)) => Err(failed("Give a connection or an address, not both")),
            (None, None) => Err(failed(
                "Give a connection (list_connections) or an allowed address",
            )),
            (Some(key), None) => {
                let (summary, spec) = self.saved_connection(key)?;
                if spec.role() != vt_protocol::Role::Client {
                    return Err(failed(format!(
                        "“{}” is a simulator, not a device to read; start_simulator runs one",
                        summary.name
                    )));
                }
                Ok(Device::Saved(summary, spec))
            }
            (None, Some(address)) => {
                if self.address_allowed(address, default_port)? {
                    Ok(Device::Address(address.to_owned()))
                } else {
                    Err(Refusal::Refused(format!(
                        "{address} is not a saved connection or an allowed address. Ask the person to save it in \
                         Voltrus Tools, or to restart the server with: voltrus mcp --allow {address}"
                    )))
                }
            }
        }
    }

    fn address_allowed(&self, address: &str, default_port: u16) -> Result<bool, Refusal> {
        if self.allow.allows(address, default_port) {
            return Ok(true);
        }
        let Some((host, port)) = normalize(address) else {
            return Ok(false);
        };
        let wanted = (host, port.unwrap_or(default_port));
        let saved = self.saved()?;
        Ok(saved.connections.iter().any(|connection| {
            connection.spec.role() == vt_protocol::Role::Client
                && normalize(&connection.spec.address())
                    .is_some_and(|(host, port)| (host, port.unwrap_or(default_port)) == wanted)
        }))
    }
}

/// Run one tool.
pub async fn call(server: &mut Server, name: &str, arguments: &Value) -> Result<Value, Refusal> {
    if !arguments.is_object() {
        return Err(failed("arguments must be an object"));
    }
    match name {
        "list_connections" => {
            let saved = server.saved()?;
            let list: Vec<workspace::Summary> = saved
                .connections
                .iter()
                .map(|connection| workspace::summary(connection, false))
                .collect();
            Ok(json!({ "connections": list }))
        }
        "get_connection" => {
            let key =
                string(arguments, "connection").ok_or_else(|| failed("connection is required"))?;
            let (summary, spec) = server.saved_connection(key)?;
            Ok(json!({ "connection": summary, "reads": describe(&spec) }))
        }
        "read_points" => read_points(server, arguments).await,
        "read_modbus" => read_modbus(server, arguments).await,
        "read_opcua" => {
            let nodes = strings(arguments, "nodes")?;
            if nodes.is_empty() {
                return Err(failed("nodes is required"));
            }
            let spec = opcua_spec(server, arguments, &nodes)?;
            snapshot(server, SessionSpec::OpcuaClient(spec), &[]).await
        }
        "browse_opcua" => {
            let spec = opcua_spec(server, arguments, &[])?;
            let node = string(arguments, "node_id").unwrap_or("Objects");
            let timeout = server.timeout;
            let children = commands::browse(&mut server.driver, spec, node, timeout)
                .await
                .map_err(failed)?;
            Ok(json!({ "node_id": node, "children": children }))
        }
        "read_s7" => read_s7(server, arguments).await,
        "read_mqtt" => read_mqtt(server, arguments).await,
        "list_templates" => {
            let wanted = string(arguments, "protocol");
            let list: Vec<commands::Template> = commands::templates()
                .into_iter()
                .filter(|template| wanted.is_none_or(|wanted| template.protocol == wanted))
                .collect();
            Ok(json!({ "templates": list }))
        }
        "start_simulator" => start_simulator(server, arguments).await,
        "list_simulators" => Ok(json!({ "simulators": simulators(server) })),
        "stop_simulator" => {
            let id = integer(arguments, "simulator_id")?
                .ok_or_else(|| failed("simulator_id is required"))?;
            let index = server
                .simulators
                .iter()
                .position(|simulator| simulator.id == id)
                .ok_or_else(|| failed(format!("No simulator {id} is running")))?;
            let simulator = server.simulators.remove(index);
            server.driver.close(simulator.session).await;
            Ok(json!({ "stopped": id }))
        }
        "scan_network" => scan_network(server, arguments).await,
        "prepare_write" => prepare_write(server, arguments),
        _ => Err(failed(format!("Unknown tool: {name}"))),
    }
}

fn simulators(server: &Server) -> Vec<Value> {
    server
        .simulators
        .iter()
        .map(|simulator| {
            json!({
                "simulator_id": simulator.id,
                "protocol": simulator.protocol,
                "template": simulator.template,
                "address": simulator.address,
            })
        })
        .collect()
}

/// What a saved spec reads, without its host or secrets.
fn describe(spec: &SessionSpec) -> Value {
    match spec {
        SessionSpec::ModbusMaster(master) => json!({
            "unit": master.unit_id,
            "word_order": master.word_order.name(),
            "blocks": master.blocks.iter().map(|block| json!({
                "name": block.name,
                "area": block.area.name(),
                "start": block.start,
                "count": block.count,
                "type": block.data_type.name(),
                "unit": block.unit,
                "scale": block.scale,
            })).collect::<Vec<_>>(),
        }),
        SessionSpec::S7Client(client) => json!({
            "rack": client.rack,
            "slot": client.slot,
            "tags": client.tags.iter().map(|tag| json!({
                "name": tag.name,
                "address": tag.address.to_string(),
                "type": tag.data_type.name(),
                "unit": tag.unit,
            })).collect::<Vec<_>>(),
        }),
        SessionSpec::OpcuaClient(client) => json!({
            "nodes": client.nodes.iter().map(|node| json!({ "node_id": node.node_id, "name": node.name })).collect::<Vec<_>>(),
        }),
        SessionSpec::MqttClient(client) => json!({
            "topics": client.subscriptions.iter().map(|sub| sub.filter.clone()).collect::<Vec<_>>(),
        }),
        _ => json!({}),
    }
}

async fn snapshot(
    server: &mut Server,
    spec: SessionSpec,
    only: &[String],
) -> Result<Value, Refusal> {
    let timeout = server.timeout;
    let snapshot = server
        .driver
        .snapshot(spec, timeout)
        .await
        .map_err(failed)?;
    let mut rows = commands::keep(output::rows(&snapshot), only);
    let total = rows.len();
    rows.truncate(MAX_ROWS);
    Ok(json!({
        "time": crate::time::rfc3339(snapshot.frame.at_ms),
        "latency_ms": f64::from(snapshot.frame.latency_us) / 1000.0,
        "points": rows,
        "truncated": total > MAX_ROWS,
    }))
}

async fn read_points(server: &mut Server, arguments: &Value) -> Result<Value, Refusal> {
    let key = string(arguments, "connection").ok_or_else(|| failed("connection is required"))?;
    let (summary, spec) = server.saved_connection(key)?;
    if spec.role() != vt_protocol::Role::Client {
        return Err(failed(format!(
            "“{}” is a simulator; read the device it plays with read_modbus or start_simulator",
            summary.name
        )));
    }
    let only = strings(arguments, "points")?;
    let mut result = snapshot(server, spec, &only).await?;
    result["connection"] = json!(summary.name);
    Ok(result)
}

async fn read_modbus(server: &mut Server, arguments: &Value) -> Result<Value, Refusal> {
    let (link, saved_unit) = match server.device(arguments, target::MODBUS_PORT)? {
        Device::Saved(summary, SessionSpec::ModbusMaster(master)) => {
            let _ = summary;
            (master.link, Some(master.unit_id))
        }
        Device::Saved(summary, _) => {
            return Err(failed(format!(
                "“{}” is not a Modbus connection",
                summary.name
            )));
        }
        Device::Address(address) => {
            let link = target::modbus_link(&address).map_err(failed)?;
            if matches!(link, ModbusLink::Rtu(_)) {
                return Err(failed(
                    "Serial ports are read through saved connections only",
                ));
            }
            (link, None)
        }
    };
    let area = match string(arguments, "area") {
        Some("holding") => Area::Holding,
        Some("input") => Area::Input,
        Some("coil") => Area::Coil,
        Some("discrete") => Area::Discrete,
        _ => return Err(failed("area must be holding, input, coil or discrete")),
    };
    let start =
        u16::try_from(integer(arguments, "start")?.ok_or_else(|| failed("start is required"))?)
            .map_err(|_| failed("start goes up to 65535"))?;
    let count = integer(arguments, "count")?.ok_or_else(|| failed("count is required"))?;
    if count == 0 || count > 500 {
        return Err(failed("count must be 1 to 500"));
    }
    let data_type = if area.is_bit() {
        DataType::U16
    } else {
        target::data_type(string(arguments, "type").unwrap_or("u16")).map_err(failed)?
    };
    let word_order =
        target::word_order(string(arguments, "order").unwrap_or("abcd")).map_err(failed)?;
    let unit = match integer(arguments, "unit")? {
        Some(unit) => u8::try_from(unit).map_err(|_| failed("unit goes up to 255"))?,
        None => saved_unit.unwrap_or(1),
    };
    let width = if area.is_bit() {
        1
    } else {
        u32::from(data_type.words())
    };
    let mut blocks = Vec::new();
    for index in 0..u32::try_from(count).unwrap_or(500) {
        let address = u32::from(start) + index * width;
        if address + width - 1 > 65_535 {
            return Err(failed("The read runs past address 65535"));
        }
        let address =
            u16::try_from(address).map_err(|_| failed("The read runs past address 65535"))?;
        blocks.push(RegisterBlock {
            name: format!("{} {address}", target::area_name(area).to_ascii_uppercase()),
            area,
            start: address,
            count: 1,
            data_type,
            unit: String::new(),
            scale: 1.0,
            offset: 0.0,
        });
    }
    let timeout = u64::try_from(server.timeout.as_millis()).unwrap_or(5000);
    let spec = ModbusMasterSpec {
        link,
        unit_id: unit,
        poll_ms: 1000,
        timeout_ms: timeout.clamp(100, 60_000),
        word_order,
        blocks,
    };
    snapshot(server, SessionSpec::ModbusMaster(spec), &[]).await
}

fn opcua_spec(
    server: &Server,
    arguments: &Value,
    nodes: &[String],
) -> Result<vt_protocol::OpcuaClientSpec, Refusal> {
    match server.device(arguments, vt_protocol::OPCUA_PORT)? {
        Device::Saved(_, SessionSpec::OpcuaClient(mut client)) => {
            client.nodes = nodes
                .iter()
                .map(|node| vt_protocol::OpcuaNode::new(node.clone(), String::new()))
                .collect();
            Ok(client)
        }
        Device::Saved(summary, _) => Err(failed(format!(
            "“{}” is not an OPC UA connection",
            summary.name
        ))),
        Device::Address(address) => {
            let endpoint = if address.starts_with("opc.tcp://") {
                address
            } else {
                format!("opc.tcp://{address}")
            };
            let args = OpcuaArgs {
                endpoint,
                user: None,
                password_env: String::new(),
                policy: "None".into(),
                mode: "None".into(),
            };
            specs::opcua_client(&args, nodes, 1000).map_err(failed)
        }
    }
}

async fn read_s7(server: &mut Server, arguments: &Value) -> Result<Value, Refusal> {
    let tags = strings(arguments, "tags")?;
    if tags.is_empty() {
        return Err(failed("tags is required"));
    }
    let timeout = u64::try_from(server.timeout.as_millis()).unwrap_or(5000);
    let spec = match server.device(arguments, vt_protocol::S7_PORT)? {
        Device::Saved(_, SessionSpec::S7Client(saved)) => {
            let plc = S7Args {
                host: specs::host_with_port(&saved.host, saved.port),
                rack: saved.rack,
                slot: saved.slot,
            };
            specs::s7_client(&plc, &tags, 1000, timeout).map_err(failed)?
        }
        Device::Saved(summary, _) => {
            return Err(failed(format!(
                "“{}” is not an S7 connection",
                summary.name
            )));
        }
        Device::Address(address) => {
            let rack = integer(arguments, "rack")?.unwrap_or(0);
            let slot = integer(arguments, "slot")?.unwrap_or(1);
            let plc = S7Args {
                host: address,
                rack: u8::try_from(rack).map_err(|_| failed("rack goes up to 7"))?,
                slot: u8::try_from(slot).map_err(|_| failed("slot goes up to 31"))?,
            };
            specs::s7_client(&plc, &tags, 1000, timeout).map_err(failed)?
        }
    };
    snapshot(server, SessionSpec::S7Client(spec), &[]).await
}

async fn read_mqtt(server: &mut Server, arguments: &Value) -> Result<Value, Refusal> {
    let topics = strings(arguments, "topics")?;
    let mut spec = match server.device(arguments, specs::MQTT_PORT)? {
        Device::Saved(_, SessionSpec::MqttClient(client)) => client,
        Device::Saved(summary, _) => {
            return Err(failed(format!(
                "“{}” is not an MQTT connection",
                summary.name
            )));
        }
        Device::Address(address) => {
            specs::mqtt_client(&address, &["#".to_owned()], None, "").map_err(failed)?
        }
    };
    if !topics.is_empty() {
        spec.subscriptions = topics
            .iter()
            .map(|topic| vt_protocol::MqttSubscription::new(topic.clone()))
            .collect();
    }
    let seconds = integer(arguments, "seconds")?.unwrap_or(5).clamp(1, 30);
    let most = usize::try_from(
        integer(arguments, "max_messages")?
            .unwrap_or(50)
            .clamp(1, 500),
    )
    .unwrap_or(50);
    let session = server.driver.open(SessionSpec::MqttClient(spec));
    let connect_by = Instant::now() + server.timeout;
    let mut messages = Vec::new();
    let mut listen_until: Option<Instant> = None;
    let result = loop {
        let deadline = listen_until.unwrap_or(connect_by);
        let Some(kind) = server.driver.next_event(session, deadline).await else {
            break match listen_until {
                Some(_) => Ok(()),
                None => Err(failed("No answer from the broker in time")),
            };
        };
        match kind {
            EventKind::State(SessionState::Connected) => {
                listen_until.get_or_insert_with(|| Instant::now() + Duration::from_secs(seconds));
            }
            EventKind::State(SessionState::Reconnecting { reason, .. })
                if listen_until.is_none() =>
            {
                break Err(failed(reason));
            }
            EventKind::State(SessionState::Closed { error }) => {
                break error.map_or(Ok(()), |error| Err(failed(error)));
            }
            EventKind::Traffic(frames) => {
                messages.extend(frames.iter().filter_map(commands::message));
                if messages.len() >= most {
                    messages.truncate(most);
                    break Ok(());
                }
            }
            _ => {}
        }
    };
    server.driver.close(session).await;
    result?;
    Ok(json!({ "messages": messages }))
}

/// A free TCP port on loopback.
fn free_port() -> Result<u16, Refusal> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|error| failed(format!("No free port: {error}")))
}

async fn start_simulator(server: &mut Server, arguments: &Value) -> Result<Value, Refusal> {
    if server.simulators.len() >= MAX_SIMULATORS {
        return Err(Refusal::Refused(format!(
            "{MAX_SIMULATORS} simulators are already running; stop one first"
        )));
    }
    let port = match integer(arguments, "port")? {
        Some(port) => u16::try_from(port)
            .ok()
            .filter(|port| *port >= 1024)
            .ok_or_else(|| failed("port must be 1024 to 65535"))?,
        None => free_port()?,
    };
    let template = string(arguments, "template");
    // Simulators the agent starts listen on this computer only.
    const LOOPBACK: &str = "127.0.0.1";
    let (protocol, spec, template) = match string(arguments, "protocol") {
        Some("modbus") => {
            let template = template.unwrap_or("pm5560");
            let spec =
                specs::modbus_slave(Some(template), LOOPBACK, port, 1, 200).map_err(failed)?;
            (
                "modbus",
                SessionSpec::ModbusSlave(spec),
                Some(template.to_owned()),
            )
        }
        Some("opcua") => (
            "opcua",
            SessionSpec::OpcuaServer(specs::opcua_server(LOOPBACK, port)),
            None,
        ),
        Some("mqtt") => {
            let template = template.unwrap_or("sma-inverter");
            let spec =
                specs::mqtt_broker(LOOPBACK, port, template, "plant/device").map_err(failed)?;
            (
                "mqtt",
                SessionSpec::MqttBroker(spec),
                Some(template.to_owned()),
            )
        }
        Some("s7") => {
            let spec = specs::s7_server(template, LOOPBACK, port).map_err(failed)?;
            let template = Some(spec.template.clone());
            ("s7", SessionSpec::S7Server(spec), template)
        }
        _ => return Err(failed("protocol must be modbus, opcua, mqtt or s7")),
    };
    let wait = server.timeout.max(Duration::from_secs(10));
    let (session, _) = commands::start_simulator(&mut server.driver, spec, wait)
        .await
        .map_err(failed)?;
    let address = format!("{LOOPBACK}:{port}");
    let _ = server.allow.add(&address);
    let id = server.simulators.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    server.simulators.push(Simulator {
        id,
        session,
        protocol,
        template: template.clone(),
        address: address.clone(),
    });
    let hint = match protocol {
        "modbus" => format!("read_modbus address={address} area=holding start=0 count=10 type=f32"),
        "opcua" => format!("browse_opcua address=opc.tcp://{address}"),
        "mqtt" => format!("read_mqtt address={address}"),
        _ => format!("read_s7 address={address} tags=[\"DB1.DBD0\"]"),
    };
    Ok(json!({
        "simulator_id": id,
        "protocol": protocol,
        "template": template,
        "address": address,
        "next": hint,
    }))
}

async fn scan_network(server: &mut Server, arguments: &Value) -> Result<Value, Refusal> {
    let kind = match string(arguments, "kind") {
        Some(kind @ ("bacnet" | "enip")) => kind,
        _ => return Err(failed("kind must be bacnet or enip")),
    };
    let targets = strings(arguments, "targets")?;
    if !server.allow_scan {
        let mut command = format!("voltrus scan {kind}");
        for target in &targets {
            command.push_str(" --target ");
            command.push_str(&shell_quote(target));
        }
        return Err(Refusal::Refused(format!(
            "Scanning the network is off for AI agents. Ask the person to run `{command}` themselves, \
             or to restart the server with `voltrus mcp --allow-scan`."
        )));
    }
    let port = if kind == "bacnet" {
        specs::BACNET_PORT
    } else {
        specs::ENIP_PORT
    };
    for target in &targets {
        if !server.address_allowed(target, port)? {
            return Err(Refusal::Refused(format!(
                "{target} is not an allowed address (voltrus mcp --allow {target})"
            )));
        }
    }
    let scan = ScanArgs {
        target: targets,
        port: None,
        no_broadcast: false,
        wait: integer(arguments, "wait_ms")?
            .unwrap_or(3000)
            .clamp(200, 10_000),
    };
    let session = server.driver.next_id();
    let command = if kind == "bacnet" {
        EngineCommand::DiscoverBacnet {
            session,
            spec: specs::bacnet_discover(&scan).map_err(failed)?,
        }
    } else {
        EngineCommand::DiscoverEnip {
            session,
            spec: specs::enip_discover(&scan).map_err(failed)?,
        }
    };
    let timeout = server.timeout;
    let found = commands::scan(&mut server.driver, command, scan.wait, timeout)
        .await
        .map_err(failed)?;
    Ok(match found {
        Found::Bacnet(devices) => json!({ "kind": kind, "devices": devices }),
        Found::Enip(devices) => json!({ "kind": kind, "devices": devices }),
    })
}

fn prepare_write(server: &Server, arguments: &Value) -> Result<Value, Refusal> {
    let key = string(arguments, "connection").ok_or_else(|| failed("connection is required"))?;
    let point = string(arguments, "point").ok_or_else(|| failed("point is required"))?;
    let value = string(arguments, "value").ok_or_else(|| failed("value is required"))?;
    let (summary, spec) = server.saved_connection(key)?;
    if spec.role() != vt_protocol::Role::Client {
        return Err(failed(format!("“{}” is a simulator", summary.name)));
    }
    if !matches!(spec, SessionSpec::OpcuaClient(_))
        && value.parse::<f64>().map_or(true, |v| !v.is_finite())
    {
        return Err(failed(format!("“{value}” is not a number")));
    }
    let command = format!(
        "voltrus write connection {} --point {} --value {}",
        shell_quote(&summary.name),
        shell_quote(point),
        shell_quote(value)
    );
    Ok(json!({
        "sent": false,
        "command": command,
        "for_the_person": format!(
            "Nothing was written. To write {value} to {point} on {}, run this yourself: it connects, shows the \
             point and its current value, and writes only after you add --yes:\n{command}",
            summary.name
        ),
    }))
}

/// A POSIX shell word: bare when safe, single-quoted otherwise.
pub fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '=' | '+' | ',')
        })
    {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_closed_object_schema_and_none_writes() {
        let tools = definitions();
        assert!(tools.len() >= 10);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
            assert_eq!(tool["annotations"]["destructiveHint"], false, "{name}");
            for word in [
                "write_",
                "publish",
                "call_method",
                "send",
                "confirm",
                "apply",
            ] {
                assert!(!name.starts_with(word), "{name} looks like a write");
            }
        }
    }

    #[test]
    fn shell_words_are_quoted_when_needed() {
        assert_eq!(shell_quote("HR"), "HR");
        assert_eq!(shell_quote("Boiler PLC"), "'Boiler PLC'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("-5.5"), "-5.5");
        assert_eq!(shell_quote(""), "''");
    }
}
