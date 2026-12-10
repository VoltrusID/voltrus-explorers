use std::fmt;

use serde::{Deserialize, Serialize};

use crate::S7PlcReport;
use crate::{
    BacnetDeviceInfo, BacnetDiscoverSpec, BleCharacteristicInfo, BleRequest, BleScan, BleScanSpec,
    CanAdapters, CanEvent, CanRequest, CfxEvent, CfxRequest, CipRequest, CipResponse, Dnp3Action,
    Dnp3Iin, EnipDeviceInfo, EnipDiscoverSpec, MqttQos, NatsEvent, NatsRequest, PointInfo,
    SerialChunk, SerialPortInfo, SessionSpec, TrafficFrame, ValueFrame,
};

/// Identifies a running session. Chosen by the app, unique per engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SessionId(pub u64);

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}", self.0)
    }
}

/// App → engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    /// Start a session. Opening an id that is already running replaces it.
    Open {
        session: SessionId,
        spec: SessionSpec,
    },
    /// Stop a session; the engine answers with a final `Closed` state.
    Close { session: SessionId },
    /// Write `value` to point `point`. Masters write to the device; simulators
    /// set the value they serve.
    Write {
        session: SessionId,
        point: u32,
        value: f64,
    },
    /// Simulators only: hold a simulated value instead of letting it drift.
    Lock {
        session: SessionId,
        point: u32,
        locked: bool,
    },
    /// Simulators that publish (the MQTT broker's device): stop sending
    /// point `point`, as a device whose gateway went quiet does, or send it
    /// again. The demo's scripted fault.
    Mute {
        session: SessionId,
        point: u32,
        muted: bool,
    },
    /// Message protocols (MQTT): publish `payload` to `topic`. Clients send it
    /// to their broker; a broker simulator delivers it as if a client had.
    Publish {
        session: SessionId,
        topic: String,
        payload: String,
        qos: MqttQos,
        retain: bool,
    },
    /// Stop every session and the engine itself.
    Shutdown,
    /// BACnet clients: give up the command at the session's write priority
    /// (WriteProperty of NULL), so a lower priority or the relinquish default
    /// drives the point again. Answered by [`EventKind::Written`].
    Relinquish { session: SessionId, point: u32 },
    /// Send a BACnet Who-Is; the devices that answer come back as
    /// [`EventKind::BacnetDevices`] under `session`, which names the request
    /// (no session runs under it).
    DiscoverBacnet {
        session: SessionId,
        spec: BacnetDiscoverSpec,
    },
    /// DNP3 sessions: a station command (poll, time sync, restart, control);
    /// answered by [`EventKind::Dnp3Done`].
    Dnp3 {
        session: SessionId,
        action: Dnp3Action,
    },
    /// Send an EtherNet/IP ListIdentity; the devices that answer come back as
    /// [`EventKind::EnipDevices`] under `session`, which names the request.
    DiscoverEnip {
        session: SessionId,
        spec: EnipDiscoverSpec,
    },
    /// EtherNet/IP clients: send one explicit CIP message to the device,
    /// answered by [`EventKind::CipReply`].
    CipRequest {
        session: SessionId,
        request: CipRequest,
    },
    /// Serial monitors and devices: write raw bytes to the port. Answered by
    /// [`EventKind::SerialSent`]; what went out shows in [`EventKind::SerialData`].
    SerialSend { session: SessionId, bytes: Vec<u8> },
    /// Serial monitors and devices: log every chunk that crosses the port to
    /// a CSV file at `path` (a path the user picked), or stop with `None`.
    /// Answered by [`EventKind::SerialLogging`].
    SerialLog {
        session: SessionId,
        path: Option<String>,
    },
    /// List the system's serial ports; the answer comes back as
    /// [`EventKind::SerialPorts`] under `session`, which names the request.
    ListSerialPorts { session: SessionId },
    /// S7 clients: read the CPU's identity, mode, diagnostic buffer and
    /// blocks over the session's connection. Answered by [`EventKind::S7Plc`].
    ReadS7Plc { session: SessionId },
    /// NATS clients: publish with headers, request/reply and JetStream
    /// browsing; answered by [`EventKind::Nats`] or [`EventKind::Published`].
    Nats {
        session: SessionId,
        request: NatsRequest,
    },
    /// Historian sessions: search, browse, pick, read, cancel; answered by [`EventKind::Historian`].
    #[cfg(feature = "historian")]
    Historian {
        session: SessionId,
        request: crate::HistorianRequest,
    },
    /// Scan for BLE peripherals; what it sees comes back as
    /// [`EventKind::BleDevices`] under `session`, which names the scan (no
    /// session runs under it), until an answer that is `done`.
    ScanBle {
        session: SessionId,
        spec: BleScanSpec,
    },
    /// BLE sessions: read, write, subscribe to or re-decode a characteristic.
    Ble {
        session: SessionId,
        request: BleRequest,
    },
    /// OPC UA clients: browse, describe, monitor, write and call (answered by
    /// [`EventKind::Opcua`] and the usual point events). An
    /// [`OpcuaRequest::Endpoints`] needs no session: its answer comes back
    /// under `session`, which names the request.
    Opcua {
        session: SessionId,
        request: crate::OpcuaRequest,
    },
    /// CAN clients: send a frame or a DBC message; answered by
    /// [`EventKind::Can`] with [`CanEvent::Sent`].
    Can {
        session: SessionId,
        request: CanRequest,
    },
    /// IPC-CFX clients: a point-to-point request to an endpoint, or a publish; answered by
    /// [`EventKind::Cfx`] or [`EventKind::Published`].
    Cfx {
        session: SessionId,
        request: CfxRequest,
    },
    /// List the serial ports, gs_usb adapters, SocketCAN interfaces and
    /// virtual buses a CAN client can open; the answer comes back as
    /// [`EventKind::CanAdapters`] under `session`, which names the request.
    ListCanAdapters { session: SessionId },
    /// Probe a range of addresses the user chose for the protocols in
    /// `spec`; progress, hits and the end come back as [`EventKind::Scan`]
    /// under `session`, which names the scan (no session runs under it).
    /// [`Command::Close`] under the same id stops it.
    ScanNetwork {
        session: SessionId,
        spec: crate::ScanSpec,
    },
    /// Export an OPC UA server's address-space inventory to a file (Browse and Read only, in a
    /// session of its own); progress and the end come back as [`EventKind::OpcuaInventory`] under
    /// `session`, which names the export. [`Command::Close`] under the same id stops it.
    OpcuaInventory {
        session: SessionId,
        spec: crate::OpcuaInventorySpec,
    },
}

/// Engine → app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub session: SessionId,
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum EventKind {
    State(SessionState),
    /// The points of the session; sent before the first values.
    Points(Vec<PointInfo>),
    Values(ValueFrame),
    Traffic(Vec<TrafficFrame>),
    Log(LogEntry),
    Stats(Stats),
    /// Outcome of a [`Command::Write`].
    Written {
        point: u32,
        result: Result<(), String>,
    },
    /// Simulators: a point is now held at its value (or released to drift
    /// again), after an app write or lock, or a write from an external master.
    Locked {
        point: u32,
        locked: bool,
    },
    /// More points joined the session (topics seen for the first time). Their
    /// ids continue from the points already reported; values so far are kept.
    PointsAdded(Vec<PointInfo>),
    /// The latest message behind points whose values arrive as messages
    /// (MQTT payloads), as text for the inspector.
    Payloads(Vec<PointText>),
    /// Outcome of a [`Command::Publish`].
    Published {
        topic: String,
        result: Result<(), String>,
    },
    /// Answer to [`Command::DiscoverBacnet`]: the devices that sent an I-Am.
    BacnetDevices(Result<Vec<BacnetDeviceInfo>, String>),
    /// DNP3 masters: the outstation's internal indications changed.
    Dnp3Iin(Dnp3Iin),
    /// Outcome of a [`Command::Dnp3`], with what the outstation answered.
    Dnp3Done {
        action: Dnp3Action,
        result: Result<String, String>,
    },
    /// Answer to [`Command::DiscoverEnip`]: the devices that answered ListIdentity.
    EnipDevices(Result<Vec<EnipDeviceInfo>, String>),
    /// Outcome of a [`Command::CipRequest`]: the reply data, or the CIP
    /// status (or transport failure) as text.
    CipReply(Result<CipResponse, String>),
    /// EtherNet/IP: each point's whole address (`Program:Main.Motor1.Speed`,
    /// `@0x04/100/3+24:REAL`), aligned with the points, after `Points`: the
    /// table shows a short one.
    EnipAddresses(Vec<String>),
    /// MQTT: the QoS each point's messages arrive at, aligned with the
    /// points, after `Points` or `PointsAdded`: the table shows the topic.
    MqttQos(Vec<MqttQos>),
    /// Bytes that crossed a serial port, in order.
    SerialData(Vec<SerialChunk>),
    /// Outcome of a [`Command::SerialSend`]: the bytes written.
    SerialSent(Result<u32, String>),
    /// Where the session now logs (`None`: it stopped), or why it could not.
    SerialLogging(Result<Option<String>, String>),
    /// Answer to [`Command::ListSerialPorts`].
    SerialPorts(Result<Vec<SerialPortInfo>, String>),
    /// What an S7 CPU says about itself, after connecting and after each
    /// [`Command::ReadS7Plc`]; `Err` when it could not be asked.
    S7Plc(Result<S7PlcReport, String>),
    /// A NATS client's answer to a [`Command::Nats`].
    Nats(NatsEvent),
    /// A historian session's answer to a [`Command::Historian`].
    #[cfg(feature = "historian")]
    Historian(crate::HistorianEvent),
    /// Answers to [`Command::ScanBle`]: the peripherals seen so far.
    BleDevices(Result<BleScan, String>),
    /// BLE sessions: each point's characteristic, its service and properties,
    /// whether it notifies and how it is decoded. Sent after `Points` and
    /// whenever one of them changes.
    BleGatt(Vec<BleCharacteristicInfo>),
    /// Answers to [`Command::Opcua`].
    Opcua(crate::OpcuaEvent),
    /// CAN clients: the DBC, sends and the controller's state.
    Can(CanEvent),
    /// Answer to [`Command::ListCanAdapters`].
    CanAdapters(Result<CanAdapters, String>),
    /// IPC-CFX sessions: messages, stations and request answers.
    Cfx(CfxEvent),
    /// Answers to [`Command::ScanNetwork`].
    Scan(crate::ScanEvent),
    /// Answers to [`Command::OpcuaInventory`].
    OpcuaInventory(crate::OpcuaInventoryEvent),
}

/// The text behind one point's latest value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointText {
    pub point: u32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionState {
    Connecting,
    Connected,
    /// Serving on the given address.
    Listening {
        address: String,
    },
    /// Lost the device; trying again after `retry_in_ms`.
    Reconnecting {
        attempt: u32,
        retry_in_ms: u64,
        reason: String,
    },
    /// Stopped by the app or by a fatal error.
    Closed {
        error: Option<String>,
    },
}

impl SessionState {
    pub fn is_live(&self) -> bool {
        matches!(self, Self::Connected | Self::Listening { .. })
    }

    pub fn is_running(&self) -> bool {
        !matches!(self, Self::Closed { .. })
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Connecting => "Connecting",
            Self::Connected => "Connected",
            Self::Listening { .. } => "Listening",
            Self::Reconnecting { .. } => "Reconnecting",
            Self::Closed { error: Some(_) } => "Failed",
            Self::Closed { error: None } => "Stopped",
        }
    }
}

/// Running counters of a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub polls: u64,
    pub errors: u64,
    /// Requests served (simulators) or frames exchanged (clients).
    pub frames: u64,
    pub last_latency_us: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub at_ms: u64,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModbusMasterSpec, SessionSpec};

    // The engine may move out of process: every message must survive a
    // round trip through its serialized form unchanged.
    #[test]
    fn messages_round_trip_through_json() {
        let open = Command::Open {
            session: SessionId(7),
            spec: SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        };
        let text = serde_json::to_string(&open).unwrap();
        assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), open);

        let event = Event {
            session: SessionId(7),
            kind: EventKind::Written {
                point: 3,
                result: Err("Illegal data address".into()),
            },
        };
        let text = serde_json::to_string(&event).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);

        let locked = Event {
            session: SessionId(7),
            kind: EventKind::Locked {
                point: 4,
                locked: true,
            },
        };
        let text = serde_json::to_string(&locked).unwrap();
        assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), locked);
    }

    #[test]
    fn can_messages_round_trip_through_json() {
        use crate::{
            CanAdapters, CanClientSpec, CanDbcInfo, CanMessageInfo, CanPortInfo, CanSimulatorSpec,
        };
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::CanClient(CanClientSpec::default()),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::CanSimulator(CanSimulatorSpec::default()),
            },
            Command::Can {
                session: SessionId(1),
                request: CanRequest::Send {
                    id: 0x18FE_EE00,
                    extended: true,
                    fd: false,
                    data: vec![1, 2, 3],
                },
            },
            Command::Can {
                session: SessionId(1),
                request: CanRequest::SendMessage {
                    message: "ThrottleCommand".into(),
                    signals: vec![("Throttle".into(), 42.5)],
                },
            },
            Command::ListCanAdapters {
                session: SessionId(3),
            },
            Command::ScanNetwork {
                session: SessionId(4),
                spec: crate::ScanSpec {
                    range: "192.168.1.0/24".into(),
                    probes: vec![crate::ScanProbe::standard(crate::ScanProtocol::S7)],
                    rate_per_s: 50,
                    timeout_ms: 800,
                },
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }
        let events = [
            EventKind::Can(CanEvent::Dbc(CanDbcInfo {
                name: "genset.dbc".into(),
                messages: vec![CanMessageInfo {
                    name: "EEC1".into(),
                    id: 0x0CF0_0400,
                    extended: true,
                    transmitter: "ECU".into(),
                    signals: vec!["EngineSpeed".into()],
                }],
            })),
            EventKind::Can(CanEvent::Sent(Err("Listen only".into()))),
            EventKind::Can(CanEvent::Bus("Error passive".into())),
            EventKind::CanAdapters(Ok(CanAdapters {
                ports: vec![CanPortInfo {
                    path: "/dev/cu.usbmodem1".into(),
                    description: "CANable".into(),
                    likely: true,
                }],
                ..CanAdapters::default()
            })),
        ];
        for kind in events {
            let event = Event {
                session: SessionId(1),
                kind,
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }
    }

    #[test]
    fn mqtt_messages_round_trip_through_json() {
        use crate::{MqttBrokerSpec, MqttClientSpec, MqttQos, MqttSubscription};

        let client = MqttClientSpec {
            host: "broker.example".into(),
            port: 8883,
            client_id: "panel-7".into(),
            username: "operator".into(),
            password: "s3cret".into(),
            tls: true,
            keep_alive_s: 15,
            subscriptions: vec![
                MqttSubscription::new("plant/+/telemetry"),
                MqttSubscription {
                    filter: "site/meter".into(),
                    qos: MqttQos::ExactlyOnce,
                    json_path: "phases[2].v".into(),
                },
            ],
        };
        let broker = MqttBrokerSpec {
            sparkplug: true,
            template: None,
            ..MqttBrokerSpec::default()
        };
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::MqttClient(client),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::MqttBroker(broker),
            },
            Command::Publish {
                session: SessionId(1),
                topic: "plant/inverter/limit".into(),
                payload: "{\"kw\": 42.5}".into(),
                qos: MqttQos::AtLeastOnce,
                retain: true,
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        let events = [
            EventKind::PointsAdded(vec![PointInfo {
                id: 3,
                name: "plant/inverter/ac_power".into(),
                address: "…/ac_power".into(),
                data_type: "Number".into(),
                unit: String::new(),
                writable: true,
                boolean: false,
                states: Vec::new(),
            }]),
            EventKind::Payloads(vec![PointText {
                point: 3,
                text: "1234.5".into(),
            }]),
            EventKind::Published {
                topic: "plant/inverter/limit".into(),
                result: Err("Not connected".into()),
            },
        ];
        for kind in events {
            let event = Event {
                session: SessionId(1),
                kind,
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }

        // Optional fields may be missing from a saved workspace.
        let saved = r##"{"kind":"mqtt_client","host":"h","port":1883,"keep_alive_s":30,
            "subscriptions":[{"filter":"#","qos":"at_most_once"}]}"##;
        let SessionSpec::MqttClient(spec) = serde_json::from_str(saved).unwrap() else {
            panic!("an MQTT client spec");
        };
        assert!(spec.password.is_empty() && !spec.tls);
        assert!(spec.subscriptions[0].json_path.is_empty());
    }

    #[test]
    fn bacnet_messages_round_trip_through_json() {
        let client = crate::BacnetClientSpec {
            host: "plant.local".into(),
            device_instance: Some(4_194_302),
            local_port: crate::BACNET_PORT,
            cov: false,
            priority: 16,
            ..crate::BacnetClientSpec::default()
        };
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::BacnetClient(client),
            },
            // An unknown instance is not the same as instance 0.
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::BacnetClient(crate::BacnetClientSpec {
                    device_instance: None,
                    ..crate::BacnetClientSpec::default()
                }),
            },
            Command::Open {
                session: SessionId(3),
                spec: SessionSpec::BacnetDevice(crate::BacnetDeviceSpec::default()),
            },
            Command::Relinquish {
                session: SessionId(1),
                point: 9,
            },
            Command::DiscoverBacnet {
                session: SessionId(4),
                spec: BacnetDiscoverSpec {
                    bind: "0.0.0.0".into(),
                    broadcast_port: None,
                    directed: vec!["127.0.0.1:47809".into(), "[::1]:47808".into()],
                    wait_ms: 1500,
                },
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        for answer in [
            Ok(vec![BacnetDeviceInfo {
                instance: 1001,
                address: "192.168.1.40".into(),
                port: 47808,
                vendor: "ASHRAE".into(),
                also: vec!["127.0.0.1:47808".into()],
            }]),
            Ok(Vec::new()),
            Err("Who-Is broadcast could not be sent".into()),
        ] {
            let event = Event {
                session: SessionId(4),
                kind: EventKind::BacnetDevices(answer),
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }
    }

    #[test]
    fn dnp3_messages_round_trip_through_json() {
        use crate::{
            Dnp3ControlMode, Dnp3Crob, Dnp3CrobCode, Dnp3MasterSpec, Dnp3Operation,
            Dnp3OutstationSpec, Dnp3PointKind, Dnp3PointName,
        };

        let master = Dnp3MasterSpec {
            host: "rtu-7.substation".into(),
            outstation_address: 1024,
            event_ms: 0,
            control_mode: Dnp3ControlMode::DirectOperate,
            time_sync: false,
            points: vec![Dnp3PointName {
                kind: Dnp3PointKind::AnalogInput,
                index: 3,
                name: "Feeder current A".into(),
                unit: "A".into(),
            }],
            ..Dnp3MasterSpec::default()
        };
        let crob = Dnp3Crob {
            code: Dnp3CrobCode::Trip,
            count: 2,
            on_ms: 250,
            off_ms: 750,
        };
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::Dnp3Master(master),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::Dnp3Outstation(Dnp3OutstationSpec::default()),
            },
            Command::Dnp3 {
                session: SessionId(1),
                action: Dnp3Action::Operate {
                    point: 12,
                    operation: Dnp3Operation::Crob(crob),
                    mode: Dnp3ControlMode::SelectBeforeOperate,
                },
            },
            Command::Dnp3 {
                session: SessionId(1),
                action: Dnp3Action::Operate {
                    point: 13,
                    operation: Dnp3Operation::Analog { value: -12.25 },
                    mode: Dnp3ControlMode::DirectOperate,
                },
            },
            Command::Dnp3 {
                session: SessionId(1),
                action: Dnp3Action::ClassPoll { class: 2 },
            },
            Command::Dnp3 {
                session: SessionId(2),
                action: Dnp3Action::SetOnline {
                    point: 4,
                    online: false,
                },
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        for kind in [
            EventKind::Dnp3Iin(Dnp3Iin {
                iin1: 0x90,
                iin2: 0x02,
            }),
            EventKind::Dnp3Done {
                action: Dnp3Action::TimeSync,
                result: Ok("Time written".into()),
            },
            EventKind::Dnp3Done {
                action: Dnp3Action::ColdRestart,
                result: Err("function code not supported (IIN2.0)".into()),
            },
        ] {
            let event = Event {
                session: SessionId(1),
                kind,
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }

        // A saved master without point names reads back with none.
        let saved = r#"{"kind":"dnp3_master","host":"h","port":20000,"master_address":1,
            "outstation_address":10,"integrity_ms":60000,"event_ms":1000,"timeout_ms":2000,
            "control_mode":"select_before_operate","time_sync":true}"#;
        let SessionSpec::Dnp3Master(spec) = serde_json::from_str(saved).unwrap() else {
            panic!("a DNP3 master spec");
        };
        assert!(spec.points.is_empty());
    }

    #[test]
    fn enip_messages_round_trip_through_json() {
        use crate::{
            CipRequest, CipResponse, CipType, EnipAdapterSpec, EnipAddress, EnipClientSpec,
            EnipDeviceInfo, EnipDiscoverSpec, EnipPoint,
        };

        let client = EnipClientSpec {
            host: "plc-7.local".into(),
            route_path: "1,0".into(),
            poll_ms: 250,
            points: vec![
                EnipPoint {
                    name: "Speed".into(),
                    address: EnipAddress::parse("Program:Main.Motor1.Speed").unwrap(),
                    unit: "RPM".into(),
                },
                EnipPoint {
                    name: String::new(),
                    address: EnipAddress::Attribute {
                        class: 4,
                        instance: 100,
                        attribute: 3,
                        offset: 12,
                        data_type: CipType::Lreal,
                    },
                    unit: String::new(),
                },
            ],
            ..EnipClientSpec::default()
        };
        let request = CipRequest {
            service: 0x10,
            class: 4,
            instance: 150,
            attribute: Some(3),
            data: vec![0, 0x80, 0xFF],
        };
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::EnipClient(client),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::EnipAdapter(EnipAdapterSpec::default()),
            },
            Command::DiscoverEnip {
                session: SessionId(3),
                spec: EnipDiscoverSpec {
                    broadcast_port: None,
                    directed: vec!["127.0.0.1:44819".into()],
                    wait_ms: 1200,
                },
            },
            Command::CipRequest {
                session: SessionId(1),
                request: request.clone(),
            },
            // Get_Attributes_All addresses no attribute: not attribute 0.
            Command::CipRequest {
                session: SessionId(1),
                request: CipRequest {
                    service: 0x01,
                    class: 1,
                    instance: 1,
                    attribute: None,
                    data: Vec::new(),
                },
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        let events = [
            EventKind::EnipDevices(Ok(vec![EnipDeviceInfo {
                address: "192.168.1.20".into(),
                port: 44818,
                product: "1756-L83E/B".into(),
                vendor: "Rockwell Automation/Allen-Bradley".into(),
                device_type: "Programmable Logic Controller".into(),
                revision: "33.11".into(),
                serial: 0x00C0_FFEE,
                also: vec!["127.0.0.1:44818".into()],
            }])),
            EventKind::EnipDevices(Err("Network is unreachable".into())),
            EventKind::CipReply(Ok(CipResponse {
                request,
                data: Vec::new(),
                latency_us: 812,
            })),
            EventKind::CipReply(Err("CIP error 0x14: Attribute not supported".into())),
            EventKind::EnipAddresses(vec![
                "Program:Main.Motor1.Speed".into(),
                "@0x04/100/3+24:REAL".into(),
            ]),
            EventKind::MqttQos(vec![MqttQos::AtMostOnce, MqttQos::ExactlyOnce]),
        ];
        for kind in events {
            let event = Event {
                session: SessionId(1),
                kind,
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }

        // Saved before route paths and points existed: a direct, browse-all client.
        let saved = r#"{"kind":"enip_client","host":"10.0.0.5","port":44818,"poll_ms":1000}"#;
        let SessionSpec::EnipClient(spec) = serde_json::from_str(saved).unwrap() else {
            panic!("an EtherNet/IP client spec");
        };
        assert!(spec.route_path.is_empty() && spec.points.is_empty());
    }

    #[test]
    fn serial_messages_round_trip_through_json() {
        use crate::{
            Direction, LineEnding, LineParser, SerialDeviceSpec, SerialFormat, SerialMacro,
            SerialMonitorSpec,
        };

        let monitor = SerialMonitorSpec {
            line_ending: LineEnding::CrLf,
            parser: LineParser::Csv {
                delimiter: ';',
                names: vec!["Temperature".into(), "Humidity".into()],
            },
            macros: vec![SerialMacro {
                name: "Poll".into(),
                payload: "01 03 00 00 00 0A C5 CD".into(),
                hex: true,
            }],
            ..SerialMonitorSpec::default()
        };
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::SerialMonitor(monitor),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::SerialMonitor(SerialMonitorSpec {
                    parser: LineParser::Regex {
                        pattern: r"T=(?P<temp>-?\d+\.\d+)".into(),
                    },
                    ..SerialMonitorSpec::default()
                }),
            },
            Command::Open {
                session: SessionId(3),
                spec: SessionSpec::SerialDevice(SerialDeviceSpec {
                    format: SerialFormat::Csv,
                    ..SerialDeviceSpec::default()
                }),
            },
            Command::SerialSend {
                session: SessionId(1),
                bytes: vec![0x00, 0x0D, 0x0A, 0xFF],
            },
            Command::SerialLog {
                session: SessionId(1),
                path: Some("/Users/me/Documents/capture.csv".into()),
            },
            Command::SerialLog {
                session: SessionId(1),
                path: None,
            },
            Command::ListSerialPorts {
                session: SessionId(9),
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        let events = [
            EventKind::SerialData(vec![
                SerialChunk {
                    at_ms: 1_700_000_000_000,
                    direction: Direction::Rx,
                    bytes: b"pH=7.21\r\n".to_vec(),
                },
                SerialChunk {
                    at_ms: 1_700_000_000_001,
                    direction: Direction::Tx,
                    bytes: Vec::new(),
                },
            ]),
            EventKind::SerialSent(Ok(6)),
            EventKind::SerialSent(Err("Not connected".into())),
            EventKind::SerialLogging(Ok(Some("/tmp/x.csv".into()))),
            EventKind::SerialLogging(Ok(None)),
            EventKind::SerialLogging(Err("Permission denied".into())),
            EventKind::SerialPorts(Ok(vec![SerialPortInfo {
                path: "/dev/cu.usbserial-0001".into(),
                kind: "USB".into(),
                description: "FTDI FT232R".into(),
            }])),
            EventKind::SerialPorts(Err("Enumerating ports failed".into())),
        ];
        for kind in events {
            let event = Event {
                session: SessionId(1),
                kind,
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }

        // A monitor saved with only its link takes the defaults.
        let saved = r#"{"kind":"serial_monitor","link":{"port":"/dev/cu.x","baud":9600,
            "data_bits":8,"parity":"none","stop_bits":1}}"#;
        let SessionSpec::SerialMonitor(spec) = serde_json::from_str(saved).unwrap() else {
            panic!("a serial monitor spec");
        };
        assert_eq!(spec.parser, LineParser::KeyValue);
        assert_eq!(spec.line_ending, LineEnding::Lf);
        assert!(spec.macros.is_empty());
    }

    #[test]
    fn s7_messages_round_trip_through_json() {
        use crate::{S7Block, S7ClientSpec, S7CpuInfo, S7DiagEntry, S7PlcReport, S7ServerSpec};

        let mut client = S7ClientSpec {
            host: "fe80::1".into(),
            rack: 0,
            slot: 2,
            pdu_size: 240,
            ..S7ClientSpec::default()
        };
        for (name, address, data_type) in [
            ("Run", "Q0.1", crate::S7Type::Bool),
            ("Setpoint", "DB10.DBW4", crate::S7Type::Int),
            ("Batch", "DB10.DBB20", crate::S7Type::String),
            ("Delay", "T3", crate::S7Type::Timer),
        ] {
            client.tags.push(crate::S7TagSpec {
                name: name.into(),
                address: address.parse().unwrap(),
                data_type,
                unit: String::new(),
            });
        }
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::S7Client(client),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::S7Server(S7ServerSpec::default()),
            },
            Command::ReadS7Plc {
                session: SessionId(1),
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        let report = S7PlcReport {
            pdu_size: 240,
            cpu: Ok(S7CpuInfo {
                module_type: "CPU 315-2 PN/DP".into(),
                order_code: "6ES7 315-2EH14-0AB0".into(),
                firmware: "V3.2.6".into(),
                ..S7CpuInfo::default()
            }),
            mode: Ok("RUN".into()),
            diagnostics: Ok(vec![S7DiagEntry {
                timestamp: "2026-10-26 08:00:00.000".into(),
                event_id: 0x4302,
                text: "Mode transition from STARTUP to RUN".into(),
            }]),
            // Each part fails on its own.
            blocks: Err("function not available in this PLC (0x8104)".into()),
        };
        for answer in [Ok(report.clone()), Err("Not connected".into())] {
            let event = Event {
                session: SessionId(1),
                kind: EventKind::S7Plc(answer),
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }
        let blocks = S7PlcReport {
            blocks: Ok(vec![S7Block {
                kind: "DB".into(),
                number: 1,
                language: "DB".into(),
            }]),
            ..report
        };
        let text = serde_json::to_string(&blocks).unwrap();
        assert_eq!(serde_json::from_str::<S7PlcReport>(&text).unwrap(), blocks);
    }

    #[test]
    fn nats_messages_round_trip_through_json() {
        use crate::{
            NatsAuth, NatsClientSpec, NatsConsumer, NatsHeader, NatsReply, NatsServerSpec,
            NatsStoredMessage, NatsStream, NatsStreamDetail, NatsSubscription,
        };

        let client = NatsClientSpec {
            host: "nats.example".into(),
            port: 4443,
            tls: true,
            auth: NatsAuth::Credentials {
                file: "plant.creds".into(),
                creds: "-----BEGIN NATS USER JWT-----\neyJ0…\n------END NATS USER JWT------".into(),
            },
            name: "panel-7".into(),
            subscriptions: vec![
                NatsSubscription::new("plant.*.telemetry"),
                NatsSubscription {
                    subject: "site.meter".into(),
                    queue: "workers".into(),
                    json_path: "phases[2].v".into(),
                },
            ],
        };
        let headers = vec![NatsHeader {
            name: "Nats-Msg-Id".into(),
            value: "42".into(),
        }];
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::NatsClient(client),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::NatsServer(NatsServerSpec {
                    template: None,
                    username: "u".into(),
                    password: "p".into(),
                    ..NatsServerSpec::default()
                }),
            },
            Command::Nats {
                session: SessionId(1),
                request: NatsRequest::Publish {
                    subject: "plant.limit".into(),
                    payload: "{\"kw\": 42.5}".into(),
                    headers: headers.clone(),
                },
            },
            Command::Nats {
                session: SessionId(1),
                request: NatsRequest::Request {
                    subject: "plant.inverter.get".into(),
                    payload: String::new(),
                    headers: Vec::new(),
                    timeout_ms: 2000,
                },
            },
            Command::Nats {
                session: SessionId(1),
                request: NatsRequest::Streams,
            },
            Command::Nats {
                session: SessionId(1),
                request: NatsRequest::Stream {
                    name: "PLANT".into(),
                    messages: 20,
                },
            },
            Command::Nats {
                session: SessionId(1),
                request: NatsRequest::Fetch {
                    stream: "PLANT".into(),
                    consumer: "historian".into(),
                    batch: 10,
                },
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        let stream = NatsStream {
            name: "PLANT".into(),
            subjects: vec!["plant.>".into()],
            messages: 1200,
            bytes: 9600,
            consumers: 1,
            first_seq: 801,
            last_seq: 2000,
            storage: "memory".into(),
        };
        let message = NatsStoredMessage {
            sequence: 2000,
            subject: "plant.inverter.ac_power".into(),
            payload: "1234.5".into(),
            at_ms: 1_790_000_000_000,
        };
        let events = [
            NatsEvent::Reply {
                subject: "plant.inverter.get".into(),
                result: Ok(NatsReply {
                    subject: "_INBOX.abc.1".into(),
                    payload: "{\"ac_power\":1234.5}".into(),
                    headers,
                    bytes: 19,
                    latency_us: 812,
                }),
            },
            NatsEvent::Reply {
                subject: "nobody.home".into(),
                result: Err("No reply within 2000 ms".into()),
            },
            NatsEvent::Streams(Ok(vec![stream.clone()])),
            NatsEvent::Streams(Err("JetStream is not enabled".into())),
            NatsEvent::Stream {
                name: "PLANT".into(),
                result: Ok(NatsStreamDetail {
                    stream,
                    consumers: vec![NatsConsumer {
                        name: "historian".into(),
                        durable: true,
                        kind: "pull".into(),
                        pending: 1200,
                        ack_pending: 0,
                        redelivered: 0,
                    }],
                    messages: vec![message.clone()],
                }),
            },
            NatsEvent::Fetched {
                stream: "PLANT".into(),
                consumer: "historian".into(),
                result: Ok(vec![message]),
            },
        ];
        for nats in events {
            let event = Event {
                session: SessionId(1),
                kind: EventKind::Nats(nats),
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }

        // Optional fields may be missing from a saved workspace.
        let saved = r#"{"kind":"nats_client","host":"h","port":4222,
            "subscriptions":[{"subject":">"}]}"#;
        let SessionSpec::NatsClient(spec) = serde_json::from_str(saved).unwrap() else {
            panic!("a NATS client spec");
        };
        assert_eq!(spec.auth, NatsAuth::None);
        assert!(!spec.tls && spec.subscriptions[0].queue.is_empty());
    }

    #[test]
    fn ble_messages_round_trip_through_json() {
        use crate::{
            BleAdapter, BleClientSpec, BleDecoder, BleDeviceInfo, BleFormat, BleManufacturerData,
            BleProperties, BleServiceData,
        };

        let mut spec = BleClientSpec {
            adapter: BleAdapter::Simulated,
            peripheral: "5C3A1F2E-0000-4000-8000-00000000BEEF".into(),
            name: "Voltrus HRM".into(),
            poll_ms: 0,
            notify: false,
            decoders: Vec::new(),
        };
        spec.set_decoder(
            "00002a6e-0000-1000-8000-00805f9b34fb",
            BleDecoder {
                format: BleFormat::I16Be,
                offset: 2,
                scale: 0.01,
            },
        );
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::BleClient(spec),
            },
            Command::ScanBle {
                session: SessionId(2),
                spec: BleScanSpec {
                    adapter: BleAdapter::System,
                    duration_ms: 5000,
                },
            },
            Command::Ble {
                session: SessionId(1),
                request: BleRequest::Write {
                    point: 4,
                    data: vec![0x00, 0xff, 0x7f],
                },
            },
            Command::Ble {
                session: SessionId(1),
                request: BleRequest::Notify {
                    point: 0,
                    enabled: false,
                },
            },
            Command::Ble {
                session: SessionId(1),
                request: BleRequest::Decode {
                    point: 2,
                    decoder: BleDecoder::of(BleFormat::F64Le),
                },
            },
            Command::Ble {
                session: SessionId(1),
                request: BleRequest::Read { point: 3 },
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        let device = BleDeviceInfo {
            id: "AA:BB:CC:DD:EE:FF".into(),
            name: String::new(),
            address: "AA:BB:CC:DD:EE:FF".into(),
            rssi: Some(-67),
            tx_power: None,
            services: vec!["0000180d-0000-1000-8000-00805f9b34fb".into()],
            manufacturer: vec![BleManufacturerData {
                company: 0x0059,
                data: vec![1, 2, 3],
            }],
            service_data: vec![BleServiceData {
                service: "0000feaa-0000-1000-8000-00805f9b34fb".into(),
                data: Vec::new(),
            }],
            connected: false,
        };
        let events = [
            EventKind::BleDevices(Ok(BleScan {
                devices: vec![device],
                done: false,
            })),
            EventKind::BleDevices(Err("Bluetooth is off".into())),
            EventKind::BleGatt(vec![BleCharacteristicInfo {
                point: 0,
                service: "0000180d-0000-1000-8000-00805f9b34fb".into(),
                uuid: "00002a37-0000-1000-8000-00805f9b34fb".into(),
                properties: BleProperties {
                    notify: true,
                    ..BleProperties::default()
                },
                notifying: true,
                decoder: BleDecoder::default(),
            }]),
        ];
        for kind in events {
            let event = Event {
                session: SessionId(2),
                kind,
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }
    }

    #[test]
    fn opcua_messages_round_trip_through_json() {
        use crate::{
            OpcuaArgument, OpcuaAttribute, OpcuaAuth, OpcuaBrowseNode, OpcuaClientSpec,
            OpcuaEndpoint, OpcuaEvent, OpcuaMethodInfo, OpcuaNode, OpcuaNodeClass, OpcuaRequest,
            OpcuaSecurityMode, OpcuaSecurityPolicy, OpcuaServerSpec,
        };

        let client = OpcuaClientSpec {
            endpoint: "opc.tcp://plc.local:4840/UA".into(),
            policy: OpcuaSecurityPolicy::Aes256Sha256RsaPss,
            mode: OpcuaSecurityMode::SignAndEncrypt,
            auth: OpcuaAuth::Certificate {
                certificate: "/Users/me/operator.der".into(),
                private_key: "/Users/me/operator.pem".into(),
            },
            publishing_ms: 1000,
            sampling_ms: 100,
            nodes: vec![
                OpcuaNode::new("ns=2;s=Plant.Reactor.Temperature", "Reactor › Temperature"),
                OpcuaNode::new("i=2258", ""),
            ],
        };
        let commands = [
            Command::Open {
                session: SessionId(1),
                spec: SessionSpec::OpcuaClient(client),
            },
            Command::Open {
                session: SessionId(2),
                spec: SessionSpec::OpcuaServer(OpcuaServerSpec::default()),
            },
            Command::Opcua {
                session: SessionId(3),
                request: OpcuaRequest::Endpoints {
                    url: "opc.tcp://localhost:4840".into(),
                },
            },
            Command::Opcua {
                session: SessionId(1),
                request: OpcuaRequest::Browse {
                    node_id: "Objects".into(),
                },
            },
            Command::Opcua {
                session: SessionId(1),
                request: OpcuaRequest::Monitor {
                    nodes: vec![OpcuaNode::new("ns=2;s=Plant.Boiler.SteamPressure", "")],
                },
            },
            Command::Opcua {
                session: SessionId(1),
                request: OpcuaRequest::Write {
                    point: 4,
                    text: "  batch 7 ".into(),
                },
            },
            Command::Opcua {
                session: SessionId(1),
                request: OpcuaRequest::Call {
                    object_id: "ns=2;s=Plant.Reactor".into(),
                    method_id: "ns=2;s=Plant.Reactor.StartBatch".into(),
                    arguments: vec!["Pale ale".into(), "250".into()],
                },
            },
        ];
        for command in commands {
            let text = serde_json::to_string(&command).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&text).unwrap(), command);
        }

        let events = [
            OpcuaEvent::Endpoints(Ok(vec![OpcuaEndpoint {
                url: "opc.tcp://localhost:4840/".into(),
                policy: Some(OpcuaSecurityPolicy::Basic256Sha256),
                policy_uri: "http://opcfoundation.org/UA/SecurityPolicy#Basic256Sha256".into(),
                mode: OpcuaSecurityMode::Sign,
                security_level: 3,
                user_tokens: vec!["Anonymous".into(), "UserName".into()],
            }])),
            OpcuaEvent::Endpoints(Err("BadTcpEndpointUrlInvalid".into())),
            OpcuaEvent::Children {
                parent: "i=85".into(),
                result: Ok(vec![OpcuaBrowseNode {
                    node_id: "ns=2;s=Plant".into(),
                    browse_name: "Plant".into(),
                    display_name: "Plant".into(),
                    class: OpcuaNodeClass::Object,
                    data_type: String::new(),
                    has_children: true,
                }]),
            },
            OpcuaEvent::Attributes {
                node_id: "i=2258".into(),
                result: Ok(vec![OpcuaAttribute {
                    name: "Value".into(),
                    value: "2026-10-26T08:30:00Z".into(),
                    status: "Good".into(),
                }]),
            },
            OpcuaEvent::Monitored(vec![
                ("ns=2;s=Plant.Reactor.Level".into(), Ok(())),
                ("ns=2;s=Nope".into(), Err("BadNodeIdUnknown".into())),
            ]),
            OpcuaEvent::Method {
                method_id: "ns=2;s=Plant.Reactor.StartBatch".into(),
                result: Ok(OpcuaMethodInfo {
                    inputs: vec![OpcuaArgument {
                        name: "Quantity".into(),
                        data_type: "Double".into(),
                        description: "Litres".into(),
                    }],
                    outputs: Vec::new(),
                }),
            },
            OpcuaEvent::Called {
                method_id: "ns=2;s=Plant.Reactor.StartBatch".into(),
                result: Err("BadInvalidArgument".into()),
            },
        ];
        for answer in events {
            let event = Event {
                session: SessionId(1),
                kind: EventKind::Opcua(answer),
            };
            let text = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&text).unwrap(), event);
        }

        // A saved user-name client keeps its credentials; a saved server without a user has none.
        let saved = r#"{"kind":"opcua_server","port":4841,"anonymous":true}"#;
        let SessionSpec::OpcuaServer(server) = serde_json::from_str(saved).unwrap() else {
            panic!("an OPC UA server spec");
        };
        assert!(server.username.is_empty() && server.password.is_empty());
    }

    #[test]
    fn cnc_specs_round_trip_and_fill_what_older_files_lack() {
        use crate::{
            FocasClientSpec, FocasProfile, FocasSimulatorSpec, MtconnectAgentSpec,
            MtconnectClientSpec, MtconnectTemplate,
        };
        let specs = [
            SessionSpec::MtconnectClient(MtconnectClientSpec {
                url: "https://demo.mtconnect.org".into(),
                device: "Mazak".into(),
                ..MtconnectClientSpec::default()
            }),
            SessionSpec::MtconnectAgent(MtconnectAgentSpec {
                template: MtconnectTemplate::Lathe,
                shdr: true,
                ..MtconnectAgentSpec::default()
            }),
            SessionSpec::FocasClient(FocasClientSpec {
                macros: vec![500, 501, 510],
                ..FocasClientSpec::default()
            }),
            SessionSpec::FocasSimulator(FocasSimulatorSpec {
                profile: FocasProfile::Series0iF,
                run: false,
                ..FocasSimulatorSpec::default()
            }),
        ];
        for spec in specs {
            let json = serde_json::to_string(&spec).unwrap();
            let back: SessionSpec = serde_json::from_str(&json).unwrap();
            assert_eq!(back, spec, "{json}");
            let open = Command::Open {
                session: SessionId(7),
                spec,
            };
            let json = serde_json::to_string(&open).unwrap();
            assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), open);
        }
        // A file that names only what it changes keeps the defaults for the rest.
        let SessionSpec::FocasClient(client) =
            serde_json::from_str(r#"{"kind":"focas_client","host":"10.0.0.8"}"#).unwrap()
        else {
            panic!("a FANUC client spec");
        };
        assert_eq!((client.port, client.macros.as_slice()), (8193, &[500][..]));
        let SessionSpec::MtconnectAgent(agent) =
            serde_json::from_str(r#"{"kind":"mtconnect_agent","port":5200}"#).unwrap()
        else {
            panic!("an MTConnect agent spec");
        };
        assert_eq!(
            (agent.template, agent.shdr),
            (MtconnectTemplate::Vmc, false)
        );
    }

    #[test]
    fn secsgem_specs_round_trip_and_fill_what_older_files_lack() {
        use crate::{SecsGemClientSpec, SecsGemSimulatorSpec};
        let specs = [
            SessionSpec::SecsGemClient(SecsGemClientSpec {
                svids: vec![10, 11],
                ecids: vec![1001],
                events: vec![100, 101, 300],
                alarms: false,
                ..SecsGemClientSpec::default()
            }),
            SessionSpec::SecsGemSimulator(SecsGemSimulatorSpec {
                device_id: 3,
                run: false,
                ..SecsGemSimulatorSpec::default()
            }),
        ];
        for spec in specs {
            let json = serde_json::to_string(&spec).unwrap();
            let back: SessionSpec = serde_json::from_str(&json).unwrap();
            assert_eq!(back, spec, "{json}");
        }
        let SessionSpec::SecsGemClient(client) =
            serde_json::from_str(r#"{"kind":"secs_gem_client","host":"10.0.0.9"}"#).unwrap()
        else {
            panic!("a SECS/GEM client spec");
        };
        assert_eq!(
            (client.port, client.alarms, client.svids.is_empty()),
            (5000, true, true)
        );
    }
}
