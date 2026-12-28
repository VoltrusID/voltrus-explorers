//! The boundary between the app and the session engine.
//!
//! The app never touches a protocol crate: it sends [`Command`]s and draws the
//! [`Event`]s that come back. Every type here is plain serde data, so the engine
//! can move out of process later (a background server the app attaches to, as
//! in muxy) without changing either side's model.

mod bacnet;
mod ble;
mod can;
mod cfx;
mod dnp3;
mod enip;
mod focas;
#[cfg(feature = "historian")]
mod historian;
mod message;
mod modbus;
mod mqtt;
mod mtconnect;
mod nats;
mod s7;
mod scan;
mod secsgem;
mod serial;
mod value;

pub use bacnet::{
    BACNET_PORT, BacnetClientSpec, BacnetDeviceInfo, BacnetDeviceSpec, BacnetDiscoverSpec,
};
pub use ble::{
    BleAdapter, BleCharacteristicInfo, BleClientSpec, BleDecoder, BleDecoderRule, BleDeviceInfo,
    BleFormat, BleManufacturerData, BleProperties, BleRequest, BleScan, BleScanSpec,
    BleServiceData,
};
pub use can::{
    CAN_BITRATES, CAN_DATA_BITRATES, CAN_MAX_EXT_ID, CAN_MAX_STD_ID, CAN_VIRTUAL_BUS, CanAdapter,
    CanAdapters, CanClientSpec, CanDbc, CanDbcInfo, CanEvent, CanMessageInfo, CanPortInfo,
    CanRequest, CanSimulatorSpec, CanUsbInfo, can_rate_text, parse_can_id,
};
pub use cfx::{
    CFX_DEFAULT_HANDLE, CFX_PORT, CFX_SIM_PORT, CFX_SIMULATOR_CA_FILE, CfxAuthMode, CfxClientSpec,
    CfxEvent, CfxFault, CfxIdealCycle, CfxIssue, CfxMessage, CfxReply, CfxRequest, CfxRequestKind,
    CfxSeverity, CfxSimulatorSpec, CfxStation, is_pkcs12_name,
};
pub use dnp3::{
    DNP3_MAX_ADDRESS, DNP3_MAX_CONTROL_INDEX, DNP3_PORT, Dnp3Action, Dnp3ControlMode, Dnp3Crob,
    Dnp3CrobCode, Dnp3Iin, Dnp3IinBit, Dnp3MasterSpec, Dnp3Operation, Dnp3OutstationSpec,
    Dnp3PointKind, Dnp3PointName,
};
pub use enip::{
    CipRequest, CipResponse, CipType, ENIP_PORT, EnipAdapterSpec, EnipAddress, EnipClientSpec,
    EnipDeviceInfo, EnipDiscoverSpec, EnipPoint,
};
pub use focas::{FOCAS_MAX_MACROS, FOCAS_PORT, FocasClientSpec, FocasProfile, FocasSimulatorSpec};
#[cfg(feature = "historian")]
pub use historian::*;
pub use message::{
    Command, Event, EventKind, LogEntry, LogLevel, PointText, SessionId, SessionState, Stats,
};
pub use modbus::{
    Area, DataType, ModbusLink, ModbusMasterSpec, ModbusSimPoint, ModbusSlaveSpec, Parity,
    RegisterBlock, SerialLink, WordOrder, decode_registers, encode_registers,
};
pub use mqtt::{
    MqttBrokerSpec, MqttClientSpec, MqttQos, MqttSubscription, PathStep, SPARKPLUG_GROUP,
    SPARKPLUG_NAMESPACE, parse_json_path, valid_filter, valid_topic,
};
pub use mtconnect::{
    MTCONNECT_PORT, MTCONNECT_SHDR_PORT, MTCONNECT_SIM_PORT, MtconnectAgentSpec,
    MtconnectClientSpec, MtconnectTemplate, mtconnect_host_port,
};
pub use nats::{
    NATS_PORT, NatsAuth, NatsClientSpec, NatsConsumer, NatsEvent, NatsHeader, NatsReply,
    NatsRequest, NatsServerSpec, NatsStoredMessage, NatsStream, NatsStreamDetail, NatsSubscription,
    parse_headers, valid_subject, valid_subject_filter,
};
pub use s7::{
    S7_DEFAULT_PDU, S7_MAX_PDU, S7_MIN_PDU, S7_PORT, S7_SIM_PORT, S7_UNPRIVILEGED_PORT, S7Address,
    S7Area, S7Block, S7ClientSpec, S7CpuInfo, S7DiagEntry, S7PlcReport, S7ServerSpec, S7TagSpec,
    S7Type, S7Width,
};
pub use scan::{
    RangeSize, SCAN_DEFAULT_RATE, SCAN_DEFAULT_TIMEOUT_MS, SCAN_MAX_HOSTS, SCAN_MAX_IN_FLIGHT,
    SCAN_MAX_RATE, SCAN_MAX_TIMEOUT_MS, SCAN_RATES, SCAN_WARN_HOSTS, ScanDetail, ScanEvent,
    ScanHit, ScanProbe, ScanProtocol, ScanRange, ScanSpec,
};
pub use secsgem::{
    SECSGEM_MAX_IDS, SECSGEM_MAX_REPORT_VIDS, SECSGEM_PORT, SECSGEM_SIM_PORT, SecsGemClientSpec,
    SecsGemSimulatorSpec,
};
pub use serial::{
    FlowControl, IN_APP_PORT_PREFIX, LineEnding, LineParser, SerialChunk, SerialDeviceSpec,
    SerialFormat, SerialMacro, SerialMonitorSpec, SerialPortInfo, encode_send, in_app_port,
    is_com_port, is_in_app_port, parse_hex, short_port, unescape, virtual_port_path,
};
pub use value::{Direction, PointInfo, Quality, Reading, TrafficFrame, ValueFrame};
mod opcua;
pub use opcua::{
    OPCUA_PORT, OpcuaArgument, OpcuaAttribute, OpcuaAuth, OpcuaBrowseNode, OpcuaClientSpec,
    OpcuaEndpoint, OpcuaEvent, OpcuaInventoryEvent, OpcuaInventorySpec, OpcuaInventoryWritten,
    OpcuaMethodInfo, OpcuaNode, OpcuaNodeAddresses, OpcuaNodeClass, OpcuaRequest, OpcuaScalar,
    OpcuaSecurityMode, OpcuaSecurityPolicy, OpcuaServerSpec, opcua_host_port, opcua_writable_type,
    parse_opcua_value,
};

use serde::{Deserialize, Serialize};

/// How messages name the computer the app runs on: "this Mac" on macOS,
/// "this computer" elsewhere.
pub const THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "this Mac"
} else {
    "this computer"
};
/// [`THIS_COMPUTER`] at the start of a sentence.
pub const THIS_COMPUTER_TITLE: &str = if cfg!(target_os = "macos") {
    "This Mac"
} else {
    "This computer"
};

/// What a session does. One variant per protocol role the engine can run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionSpec {
    /// Poll a Modbus device (TCP or RTU) and write to it.
    ModbusMaster(ModbusMasterSpec),
    /// Serve a Modbus register image, optionally driven by a device template.
    ModbusSlave(ModbusSlaveSpec),
    /// Subscribe to an MQTT broker's topics and publish to it.
    MqttClient(MqttClientSpec),
    /// Run an MQTT broker, optionally publishing a simulated device.
    MqttBroker(MqttBrokerSpec),
    /// Read, subscribe to and command a BACnet/IP device's objects.
    BacnetClient(BacnetClientSpec),
    /// Play a BACnet/IP device with a plant's simulated objects.
    BacnetDevice(BacnetDeviceSpec),
    /// Browse an OPC UA server's address space, monitor variables, write and call methods.
    OpcuaClient(OpcuaClientSpec),
    /// Run an OPC UA server with a simulated plant's address space.
    OpcuaServer(OpcuaServerSpec),
    /// Poll a DNP3 outstation: integrity and class polls, controls, time sync.
    Dnp3Master(Dnp3MasterSpec),
    /// Play a DNP3 outstation with a plant's simulated points.
    Dnp3Outstation(Dnp3OutstationSpec),
    /// Read and write a Logix controller's tags and CIP attributes over
    /// EtherNet/IP, and send it explicit messages.
    EnipClient(EnipClientSpec),
    /// Play an EtherNet/IP adapter whose tags a plant template drives.
    EnipAdapter(EnipAdapterSpec),
    /// Watch an MTConnect agent: its device tree as points, kept current by
    /// the live stream.
    MtconnectClient(MtconnectClientSpec),
    /// Play an MTConnect agent with a simulated machine, optionally with an
    /// SHDR adapter.
    MtconnectAgent(MtconnectAgentSpec),
    /// Poll a FANUC controller over FOCAS/Ethernet and write its macro
    /// variables.
    FocasClient(FocasClientSpec),
    /// Play a FANUC controller on this computer.
    FocasSimulator(FocasSimulatorSpec),
    /// Act as the GEM host of semiconductor equipment over HSMS: status
    /// variables as points, equipment constants writable.
    SecsGemClient(SecsGemClientSpec),
    /// Play a wafer processing chamber behind a GEM interface.
    SecsGemSimulator(SecsGemSimulatorSpec),
    /// Watch and talk to a serial port; parse its lines into points.
    SerialMonitor(SerialMonitorSpec),
    /// Play an instrument on a virtual serial port.
    SerialDevice(SerialDeviceSpec),
    /// Read and write a Siemens S7 CPU's tags, and read its diagnostics.
    S7Client(S7ClientSpec),
    /// Play an S7 CPU with a template's simulated memory.
    S7Server(S7ServerSpec),
    /// Subscribe to a NATS server's subjects, publish, request and browse
    /// JetStream.
    NatsClient(NatsClientSpec),
    /// Run a NATS server with JetStream, optionally publishing a simulated
    /// device.
    NatsServer(NatsServerSpec),
    /// Connect to a Bluetooth Low Energy peripheral and read, write and
    /// subscribe to its characteristics.
    BleClient(BleClientSpec),
    /// Watch a CAN bus through an adapter: frames, decoded signals, sends.
    CanClient(CanClientSpec),
    /// Play a genset's ECUs on a virtual CAN bus in this app.
    CanSimulator(CanSimulatorSpec),
    /// Watch IPC-CFX messages on an AMQP 1.0 broker or endpoint, and send requests to endpoints.
    CfxClient(Box<CfxClientSpec>),
    /// Play an SMT line as IPC-CFX endpoints on this computer.
    CfxSimulator(Box<CfxSimulatorSpec>),
    /// Read tag history from a SQL-backed historian (read-only).
    #[cfg(feature = "historian")]
    HistorianClient(Box<HistorianSpec>),
}

impl SessionSpec {
    pub fn protocol(&self) -> Protocol {
        match self {
            Self::ModbusMaster(_) | Self::ModbusSlave(_) => Protocol::Modbus,
            Self::MqttClient(_) | Self::MqttBroker(_) => Protocol::Mqtt,
            Self::BacnetClient(_) | Self::BacnetDevice(_) => Protocol::Bacnet,
            Self::OpcuaClient(_) | Self::OpcuaServer(_) => Protocol::Opcua,
            Self::Dnp3Master(_) | Self::Dnp3Outstation(_) => Protocol::Dnp3,
            Self::EnipClient(_) | Self::EnipAdapter(_) => Protocol::Enip,
            Self::SerialMonitor(_) | Self::SerialDevice(_) => Protocol::Serial,
            Self::S7Client(_) | Self::S7Server(_) => Protocol::S7,
            Self::NatsClient(_) | Self::NatsServer(_) => Protocol::Nats,
            Self::BleClient(_) => Protocol::Ble,
            Self::MtconnectClient(_) | Self::MtconnectAgent(_) => Protocol::Mtconnect,
            Self::FocasClient(_) | Self::FocasSimulator(_) => Protocol::Focas,
            Self::SecsGemClient(_) | Self::SecsGemSimulator(_) => Protocol::SecsGem,
            Self::CanClient(_) | Self::CanSimulator(_) => Protocol::Can,
            Self::CfxClient(_) | Self::CfxSimulator(_) => Protocol::Cfx,
            #[cfg(feature = "historian")]
            Self::HistorianClient(_) => Protocol::Historian,
        }
    }

    pub fn role(&self) -> Role {
        match self {
            Self::ModbusMaster(_) | Self::MqttClient(_) | Self::BacnetClient(_) => Role::Client,
            Self::BleClient(_) => Role::Client,
            Self::ModbusSlave(_) | Self::MqttBroker(_) | Self::BacnetDevice(_) => Role::Simulator,
            Self::OpcuaClient(_) => Role::Client,
            Self::OpcuaServer(_) => Role::Simulator,
            Self::Dnp3Master(_) => Role::Client,
            Self::Dnp3Outstation(_) => Role::Simulator,
            Self::EnipClient(_) => Role::Client,
            Self::EnipAdapter(_) => Role::Simulator,
            Self::SerialMonitor(_) => Role::Client,
            Self::SerialDevice(_) => Role::Simulator,
            Self::S7Client(_) => Role::Client,
            Self::S7Server(_) => Role::Simulator,
            Self::NatsClient(_) => Role::Client,
            Self::NatsServer(_) => Role::Simulator,
            Self::MtconnectClient(_) | Self::FocasClient(_) | Self::SecsGemClient(_) => {
                Role::Client
            }
            Self::MtconnectAgent(_) | Self::FocasSimulator(_) | Self::SecsGemSimulator(_) => {
                Role::Simulator
            }
            Self::CanClient(_) => Role::Client,
            Self::CanSimulator(_) => Role::Simulator,
            Self::CfxClient(_) => Role::Client,
            Self::CfxSimulator(_) => Role::Simulator,
            #[cfg(feature = "historian")]
            Self::HistorianClient(_) => Role::Client,
        }
    }

    /// Where the session talks to, as shown next to its name.
    pub fn endpoint(&self) -> String {
        match self {
            Self::ModbusMaster(spec) => format!("{} · unit {}", spec.link, spec.unit_id),
            Self::ModbusSlave(spec) => format!("{} · unit {}", spec.address(), spec.unit_id),
            Self::MqttClient(spec) => format!(
                "{}{} · {}",
                if spec.tls { "mqtts://" } else { "mqtt://" },
                host_port(&spec.host, spec.port),
                match spec.subscriptions.as_slice() {
                    [only] => only.filter.clone(),
                    many => format!("{} subscriptions", many.len()),
                }
            ),
            Self::MqttBroker(spec) => match &spec.template {
                Some(_) => format!("{} · {}/#", host_port(&spec.bind, spec.port), spec.prefix),
                None => host_port(&spec.bind, spec.port),
            },
            Self::BacnetClient(spec) => match spec.device_instance {
                Some(instance) => {
                    format!("{} · device {instance}", host_port(&spec.host, spec.port))
                }
                None => host_port(&spec.host, spec.port),
            },
            Self::BacnetDevice(spec) => format!(
                "{} · device {}",
                host_port(spec.listen_on(), spec.port),
                spec.device_instance
            ),
            Self::OpcuaClient(spec) => match spec.nodes.as_slice() {
                [] => spec.endpoint.clone(),
                [_] => format!("{} · 1 variable", spec.endpoint),
                many => format!("{} · {} variables", spec.endpoint, many.len()),
            },
            Self::OpcuaServer(spec) => {
                format!("opc.tcp://{} · plant", host_port(&spec.bind, spec.port))
            }
            Self::Dnp3Master(spec) => format!(
                "{} · outstation {}",
                host_port(&spec.host, spec.port),
                spec.outstation_address
            ),
            Self::Dnp3Outstation(spec) => format!(
                "{} · outstation {}",
                host_port(&spec.bind, spec.port),
                spec.outstation_address
            ),
            Self::EnipClient(spec) => match spec.route_path.trim() {
                "" => host_port(&spec.host, spec.port),
                route => format!("{} · route {route}", host_port(&spec.host, spec.port)),
            },
            Self::EnipAdapter(spec) => {
                format!("{} · {}", host_port(&spec.bind, spec.port), spec.template)
            }
            Self::SerialMonitor(spec) => format!(
                "{} · {} {}{}{}",
                short_port(&spec.link.port),
                spec.link.baud,
                spec.link.data_bits,
                spec.link.parity.letter(),
                spec.link.stop_bits
            ),
            Self::SerialDevice(spec) => format!("{} · {}", spec.alias, spec.template),
            Self::S7Client(spec) => format!(
                "{} · rack {} slot {}",
                host_port(&spec.host, spec.port),
                spec.rack,
                spec.slot
            ),
            Self::S7Server(spec) => {
                format!("{} · {}", host_port(&spec.bind, spec.port), spec.template)
            }
            Self::NatsClient(spec) => format!(
                "{}{} · {}",
                if spec.tls { "tls://" } else { "nats://" },
                host_port(&spec.host, spec.port),
                match spec.subscriptions.as_slice() {
                    [] => "no subscriptions".to_owned(),
                    [only] => only.subject.clone(),
                    many => format!("{} subscriptions", many.len()),
                }
            ),
            Self::NatsServer(spec) => match &spec.template {
                Some(_) => format!("{} · {}.>", host_port(&spec.bind, spec.port), spec.prefix),
                None => host_port(&spec.bind, spec.port),
            },
            Self::BleClient(spec) => format!("{} · {}", spec.adapter.name(), ble_label(spec)),
            Self::MtconnectClient(spec) => match spec.device.trim() {
                "" => spec.url.trim().to_owned(),
                device => format!("{} · {device}", spec.url.trim()),
            },
            Self::MtconnectAgent(spec) => format!(
                "http://{} · {}",
                host_port(&spec.bind, spec.port),
                spec.template.name()
            ),
            Self::FocasClient(spec) => host_port(&spec.host, spec.port),
            Self::FocasSimulator(spec) => {
                format!(
                    "{} · {}",
                    host_port(&spec.bind, spec.port),
                    spec.profile.name()
                )
            }
            Self::SecsGemClient(spec) => host_port(&spec.host, spec.port),
            Self::SecsGemSimulator(spec) => host_port(&spec.bind, spec.port),
            Self::CanClient(spec) => spec.describe(),
            Self::CanSimulator(spec) => format!("{} · genset", spec.describe()),
            Self::CfxClient(spec) => format!(
                "{}{} · {}",
                if spec.tls() { "amqps://" } else { "amqp://" },
                spec.host_port(),
                match spec.subscriptions.as_slice() {
                    [] => "requests only".to_owned(),
                    [only] => only.clone(),
                    many => format!("{} addresses", many.len()),
                }
            ),
            Self::CfxSimulator(spec) => {
                format!(
                    "{}://{}{} · {}.*",
                    if spec.tls { "amqps" } else { "amqp" },
                    host_port(&spec.bind, spec.port),
                    if spec.require_client_cert {
                        " · mTLS"
                    } else {
                        ""
                    },
                    spec.prefix
                )
            }
            #[cfg(feature = "historian")]
            Self::HistorianClient(spec) => spec.describe(),
        }
    }

    /// Just the address (host and port, or serial port), for tight spaces.
    pub fn address(&self) -> String {
        match self {
            Self::ModbusMaster(spec) => spec.link.to_string(),
            Self::ModbusSlave(spec) => spec.address(),
            Self::MqttClient(spec) => host_port(&spec.host, spec.port),
            Self::MqttBroker(spec) => host_port(&spec.bind, spec.port),
            Self::BacnetClient(spec) => host_port(&spec.host, spec.port),
            Self::BacnetDevice(spec) => host_port(spec.listen_on(), spec.port),
            Self::OpcuaClient(spec) => opcua_host_port(&spec.endpoint)
                .unwrap_or(&spec.endpoint)
                .to_owned(),
            Self::OpcuaServer(spec) => host_port(&spec.bind, spec.port),
            Self::Dnp3Master(spec) => host_port(&spec.host, spec.port),
            Self::Dnp3Outstation(spec) => host_port(&spec.bind, spec.port),
            Self::EnipClient(spec) => host_port(&spec.host, spec.port),
            Self::EnipAdapter(spec) => host_port(&spec.bind, spec.port),
            Self::SerialMonitor(spec) => short_port(&spec.link.port).to_owned(),
            Self::SerialDevice(spec) => spec.alias.clone(),
            Self::S7Client(spec) => host_port(&spec.host, spec.port),
            Self::S7Server(spec) => host_port(&spec.bind, spec.port),
            Self::NatsClient(spec) => host_port(&spec.host, spec.port),
            Self::NatsServer(spec) => host_port(&spec.bind, spec.port),
            Self::BleClient(spec) => ble_label(spec),
            Self::MtconnectClient(spec) => mtconnect_host_port(&spec.url).to_owned(),
            Self::MtconnectAgent(spec) => host_port(&spec.bind, spec.port),
            Self::FocasClient(spec) => host_port(&spec.host, spec.port),
            Self::FocasSimulator(spec) => host_port(&spec.bind, spec.port),
            Self::SecsGemClient(spec) => host_port(&spec.host, spec.port),
            Self::SecsGemSimulator(spec) => host_port(&spec.bind, spec.port),
            Self::CanClient(spec) => spec.adapter.label(),
            Self::CanSimulator(spec) => match spec.hardware() {
                Some(adapter) => adapter.label(),
                None => format!("virtual {}", spec.bus),
            },
            Self::CfxClient(spec) => spec.host_port(),
            Self::CfxSimulator(spec) => host_port(&spec.bind, spec.port),
            #[cfg(feature = "historian")]
            Self::HistorianClient(spec) if spec.db.kind == HistorianDbKind::Demo => {
                "built-in demo".into()
            }
            #[cfg(feature = "historian")]
            Self::HistorianClient(spec) => host_port(&spec.db.host, spec.db.port),
        }
    }
}

/// `host:port`, with an IPv6 address in brackets.
pub(crate) fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// A peripheral by its name, else its identifier.
fn ble_label(spec: &BleClientSpec) -> String {
    if spec.name.trim().is_empty() {
        spec.peripheral.clone()
    } else {
        spec.name.clone()
    }
}

/// The protocols the suite speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Modbus,
    Mqtt,
    Bacnet,
    Opcua,
    Dnp3,
    Enip,
    Serial,
    Can,
    S7,
    Nats,
    Ble,
    Mtconnect,
    Focas,
    SecsGem,
    Cfx,
    /// Read-only: a client, never a simulator. Behind the `historian` feature (the app enables it).
    #[cfg(feature = "historian")]
    Historian,
}

impl Protocol {
    pub const ALL: &'static [Protocol] = &[
        Protocol::Modbus,
        Protocol::Mqtt,
        Protocol::Bacnet,
        Protocol::Opcua,
        Protocol::Dnp3,
        Protocol::Enip,
        Protocol::Serial,
        Protocol::Can,
        Protocol::S7,
        Protocol::Nats,
        Protocol::Ble,
        Protocol::Mtconnect,
        Protocol::Focas,
        Protocol::SecsGem,
        Protocol::Cfx,
        #[cfg(feature = "historian")]
        Protocol::Historian,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Modbus => "Modbus",
            Self::Mqtt => "MQTT",
            Self::Bacnet => "BACnet",
            Self::Opcua => "OPC UA",
            Self::Dnp3 => "DNP3",
            Self::Enip => "EtherNet/IP",
            Self::Serial => "Serial",
            Self::Can => "CAN",
            Self::S7 => "Siemens S7",
            Self::Nats => "NATS",
            Self::Ble => "Bluetooth LE",
            Self::Mtconnect => "MTConnect",
            Self::Focas => "FANUC CNC",
            Self::SecsGem => "SECS/GEM",
            Self::Cfx => "IPC-CFX",
            #[cfg(feature = "historian")]
            Self::Historian => "Historian",
        }
    }

    /// Two-letter code, used in element ids.
    pub fn monogram(self) -> &'static str {
        match self {
            Self::Modbus => "MB",
            Self::Mqtt => "MQ",
            Self::Bacnet => "BA",
            Self::Opcua => "UA",
            Self::Dnp3 => "DN",
            Self::Enip => "EI",
            Self::Serial => "SE",
            Self::Can => "CN",
            Self::S7 => "S7",
            Self::Nats => "NA",
            Self::Ble => "BL",
            Self::Mtconnect => "MT",
            Self::Focas => "FC",
            Self::SecsGem => "SG",
            Self::Cfx => "CX",
            #[cfg(feature = "historian")]
            Self::Historian => "HI",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Self::Modbus => "TCP and RTU master, register blocks, writes, and a slave simulator",
            Self::Mqtt => {
                "Wildcard subscriptions, JSON and Sparkplug B values, publish, and a broker simulator"
            }
            Self::Bacnet => {
                "Who-Is discovery, object list, COV and priority writes, and a device simulator"
            }
            Self::Opcua => {
                "Endpoint discovery, secure sign-in, address-space browser, subscriptions, writes and method calls, and a plant server"
            }
            Self::Dnp3 => {
                "Integrity and class polls, flags and events, SBO controls, and an outstation simulator"
            }
            Self::Enip => {
                "List Identity, Logix tags by name, assemblies, explicit CIP messages, and an adapter"
            }
            Self::Serial => {
                "Port picker, text and hex terminal, macros, logging, lines parsed into trends, and a virtual device"
            }
            Self::Can => {
                "SLCAN and gs_usb adapters, DBC decoding, frame trace, sending frames, and a bus simulator"
            }
            Self::S7 => {
                "DB, I, Q, M, timer and counter tags, writes, CPU diagnostics, blocks, and a PLC simulator"
            }
            Self::Nats => {
                "Wildcard subjects, JSON values, publish and request/reply, JetStream browsing, and a server simulator"
            }
            Self::Ble => {
                "Scan with signal and advertisements, browse GATT, read, write and notify with SIG decoders"
            }
            Self::Mtconnect => {
                "Probe tree as points, live stream, conditions, assets, and an agent simulator with SHDR"
            }
            Self::Focas => {
                "FOCAS/Ethernet reads of status, axes, feed, spindle, program and alarms, macro writes, and a CNC simulator"
            }
            Self::SecsGem => {
                "Semiconductor equipment over HSMS: status variables, equipment constants, events and alarms with SML traffic, and a chamber simulator"
            }
            Self::Cfx => {
                "Electronics assembly messages over AMQP 1.0: live stream with field-level validation, station state and OEE, endpoint requests, and an SMT line simulator"
            }
            #[cfg(feature = "historian")]
            Self::Historian => {
                "Ignition SQL historian and TimescaleDB / PostgreSQL tables: tag search, trends and tables of stored history, read-only"
            }
        }
    }
}

/// Whether a session reaches out to a device or plays one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Client,
    Simulator,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulators_show_the_address_they_listen_on() {
        let s7 = SessionSpec::S7Server(S7ServerSpec {
            port: 1102,
            ..S7ServerSpec::default()
        });
        assert_eq!(s7.address(), "127.0.0.1:1102");
        let enip = SessionSpec::EnipAdapter(EnipAdapterSpec {
            bind: "0.0.0.0".into(),
            port: 44818,
            ..EnipAdapterSpec::default()
        });
        assert_eq!(enip.address(), "0.0.0.0:44818");
        let opcua = SessionSpec::OpcuaServer(OpcuaServerSpec {
            bind: "::1".into(),
            port: 4840,
            ..OpcuaServerSpec::default()
        });
        assert_eq!(opcua.address(), "[::1]:4840");
        assert!(opcua.endpoint().starts_with("opc.tcp://[::1]:4840"));
    }

    #[test]
    fn the_cnc_protocols_have_two_roles_each_and_show_where_they_talk() {
        let client = SessionSpec::MtconnectClient(MtconnectClientSpec::default());
        assert_eq!(
            (client.protocol(), client.role()),
            (Protocol::Mtconnect, Role::Client)
        );
        assert_eq!(client.address(), "localhost:5000");
        let agent = SessionSpec::MtconnectAgent(MtconnectAgentSpec::default());
        assert_eq!(
            (agent.protocol(), agent.role()),
            (Protocol::Mtconnect, Role::Simulator)
        );
        assert_eq!(agent.address(), "127.0.0.1:5100");
        assert!(agent.endpoint().starts_with("http://127.0.0.1:5100"));
        let cnc = SessionSpec::FocasClient(FocasClientSpec::default());
        assert_eq!(
            (cnc.protocol(), cnc.role()),
            (Protocol::Focas, Role::Client)
        );
        assert_eq!(cnc.address(), "192.168.1.50:8193");
        let sim = SessionSpec::FocasSimulator(FocasSimulatorSpec {
            bind: "::1".into(),
            ..FocasSimulatorSpec::default()
        });
        assert_eq!(
            (sim.protocol(), sim.role()),
            (Protocol::Focas, Role::Simulator)
        );
        assert_eq!(sim.address(), "[::1]:8193");
        let gem = SessionSpec::SecsGemClient(SecsGemClientSpec::default());
        assert_eq!(
            (gem.protocol(), gem.role()),
            (Protocol::SecsGem, Role::Client)
        );
        assert_eq!(gem.address(), "192.168.1.60:5000");
        let equipment = SessionSpec::SecsGemSimulator(SecsGemSimulatorSpec::default());
        assert_eq!(
            (equipment.protocol(), equipment.role()),
            (Protocol::SecsGem, Role::Simulator)
        );
        assert_eq!(equipment.address(), "127.0.0.1:5600");
        let can = SessionSpec::CanClient(CanClientSpec::default());
        assert_eq!((can.protocol(), can.role()), (Protocol::Can, Role::Client));
        let bus = SessionSpec::CanSimulator(CanSimulatorSpec::default());
        assert_eq!(
            (bus.protocol(), bus.role()),
            (Protocol::Can, Role::Simulator)
        );
        assert_eq!(bus.address(), "virtual vbus0");
        assert_eq!(
            Protocol::ALL.len(),
            if cfg!(feature = "historian") { 16 } else { 15 }
        );
        assert_eq!(
            mtconnect_host_port("https://demo.mtconnect.org/path?x=1"),
            "demo.mtconnect.org"
        );
    }
}
