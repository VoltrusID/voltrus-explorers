//! The session engine: runs every protocol session on its own tokio runtime,
//! driven by [`Command`]s, reporting through [`Event`]s.
//!
//! One task owns each session for its whole life; everything else talks to
//! it through its control channel, so a slow device never blocks the app or
//! another session.

mod bacnet;
pub mod ble;
pub mod can;
mod cfx;
pub use cfx::tls as cfx_tls;
mod cnc;
mod dnp3;
mod emit;
mod enip;
mod focas;
#[cfg(feature = "historian")]
mod historian;
mod modbus;
mod mqtt;
mod mtconnect;
mod nats;
pub mod opcua;
mod s7;
mod scan;
mod secsgem;
mod serial;
pub mod templates;

pub use emit::{clock_offset_ms, set_demo_clock};
pub use enip::cip_service_name;
pub use modbus::master::write_registers as modbus_write_registers;
/// In-app virtual serial ports (`virtual:…`): what the serial device
/// simulator plays on where there are no pseudo-terminals (Windows).
pub use serial::in_app as in_app_serial;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use vt_protocol::{
    Command, Dnp3Action, Event, EventKind, MqttQos, SessionId, SessionSpec, SessionState,
};

use emit::Emitter;

/// Sends commands to a running engine. Cheap to clone.
#[derive(Clone, Debug)]
pub struct EngineHandle {
    commands: async_channel::Sender<Command>,
}

impl EngineHandle {
    /// Queue a command. Returns `false` once the engine has shut down.
    pub fn send(&self, command: Command) -> bool {
        self.commands.try_send(command).is_ok()
    }
}

/// Start the engine on its own thread. Events arrive on the returned receiver
/// until the engine shuts down.
pub fn start() -> std::io::Result<(EngineHandle, async_channel::Receiver<Event>)> {
    let (command_tx, command_rx) = async_channel::unbounded();
    let (event_tx, event_rx) = async_channel::unbounded();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("vt-session")
        .enable_all()
        .build()?;
    thread::Builder::new()
        .name("vt-engine".into())
        .spawn(move || runtime.block_on(run(command_rx, event_tx)))?;
    Ok((
        EngineHandle {
            commands: command_tx,
        },
        event_rx,
    ))
}

/// How often a session of this spec reports values, in milliseconds: a
/// master's poll interval, a simulator's publish tick. Sizes trend history.
pub fn sample_interval_ms(spec: &SessionSpec) -> u64 {
    match spec {
        SessionSpec::ModbusMaster(master) => master.poll_ms,
        SessionSpec::ModbusSlave(_) => {
            u64::try_from(modbus::slave::PUBLISH_TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::BacnetClient(client) => client.poll_ms,
        SessionSpec::BacnetDevice(_) => {
            u64::try_from(bacnet::device::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::MqttClient(_) => {
            u64::try_from(mqtt::client::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::MqttBroker(_) => {
            u64::try_from(mqtt::simulator::REPORT_TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::OpcuaClient(client) => {
            u64::from(client.publishing_ms.max(opcua::client::MIN_PUBLISHING_MS))
        }
        SessionSpec::OpcuaServer(_) => {
            u64::try_from(opcua::server::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::Dnp3Master(master) => master.sample_ms(),
        SessionSpec::Dnp3Outstation(_) => {
            u64::try_from(dnp3::outstation::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::EnipClient(client) => client.poll_ms,
        SessionSpec::EnipAdapter(_) => {
            u64::try_from(enip::adapter::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::SerialMonitor(_) => {
            u64::try_from(serial::monitor::SAMPLE.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::SerialDevice(_) => {
            u64::try_from(serial::device::REPORT_TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::S7Client(client) => client.poll_ms,
        SessionSpec::S7Server(_) => u64::try_from(s7::server::TICK.as_millis()).unwrap_or(u64::MAX),
        SessionSpec::NatsClient(_) => {
            u64::try_from(nats::client::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::NatsServer(_) => {
            u64::try_from(nats::server::REPORT_TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::BleClient(_) => {
            u64::try_from(ble::client::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::MtconnectClient(client) => client.interval_ms,
        SessionSpec::MtconnectAgent(_) => {
            u64::try_from(mtconnect::agent::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::FocasClient(client) => client.poll_ms,
        SessionSpec::FocasSimulator(_) => {
            u64::try_from(focas::simulator::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::SecsGemClient(client) => client.poll_ms,
        SessionSpec::SecsGemSimulator(_) => {
            u64::try_from(secsgem::simulator::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::CanClient(_) => {
            u64::try_from(can::client::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::CanSimulator(_) => {
            u64::try_from(can::simulator::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::CfxClient(_) => {
            u64::try_from(cfx::client::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        SessionSpec::CfxSimulator(_) => {
            u64::try_from(cfx::simulator::TICK.as_millis()).unwrap_or(u64::MAX)
        }
        #[cfg(feature = "historian")]
        SessionSpec::HistorianClient(spec) => spec
            .latest_poll_ms
            .unwrap_or(vt_protocol::HistorianSpec::DEFAULT_LATEST_POLL_MS),
    }
}

/// Messages from the engine loop to one session task.
#[derive(Debug)]
pub(crate) enum Control {
    Write {
        point: u32,
        value: f64,
    },
    Lock {
        point: u32,
        locked: bool,
    },
    /// Publishing simulators: stop sending a point, or send it again.
    Mute {
        point: u32,
        muted: bool,
    },
    /// Message protocols: publish to a topic.
    Publish {
        topic: String,
        payload: String,
        qos: MqttQos,
        retain: bool,
    },
    /// BACnet clients: give up the command at the session priority.
    Relinquish {
        point: u32,
    },
    Close,
    /// OPC UA clients: browse, read attributes, monitor, write, call.
    Opcua(vt_protocol::OpcuaRequest),
    /// DNP3 sessions: a station command.
    Dnp3(Dnp3Action),
    /// EtherNet/IP clients: send one explicit CIP message.
    CipRequest(vt_protocol::CipRequest),
    /// Serial: write raw bytes to the port.
    SerialSend {
        bytes: Vec<u8>,
    },
    /// Serial: log every chunk to a file, or stop.
    SerialLog {
        path: Option<String>,
    },
    /// S7 clients: read the CPU's identity, mode, diagnostics and blocks.
    ReadS7Plc,
    /// NATS: publish with headers, request/reply, JetStream browsing.
    Nats(vt_protocol::NatsRequest),
    /// BLE clients: read, write, subscribe to or re-decode a characteristic.
    Ble(vt_protocol::BleRequest),
    /// CAN clients: send a frame or a DBC message.
    Can(vt_protocol::CanRequest),
    /// IPC-CFX clients: a request to an endpoint, or a publish.
    Cfx(vt_protocol::CfxRequest),
    /// Historian sessions: search, browse, pick, read, cancel.
    #[cfg(feature = "historian")]
    Historian(vt_protocol::HistorianRequest),
}

/// Longest an Open waits for closing sessions to free its port.
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// The engine's handle on one running session.
struct Session {
    control: mpsc::UnboundedSender<Control>,
    task: JoinHandle<()>,
    /// The port a simulator listens on (TCP for Modbus, UDP for BACnet).
    port: Option<u16>,
}

/// A simulator told to close whose listener may still hold its port.
struct Closing {
    port: u16,
    task: JoinHandle<()>,
}

impl Session {
    fn close(self, closing: &mut Vec<Closing>) {
        let _ = self.control.send(Control::Close);
        closing.retain(|session| !session.task.is_finished());
        if let Some(port) = self.port {
            closing.push(Closing {
                port,
                task: self.task,
            });
        }
    }
}

/// Wait (at most [`CLOSE_WAIT`]) for the closing simulators on `port` to
/// finish, so a simulator restarted on the same port can bind it.
async fn settle(closing: &mut Vec<Closing>, port: u16) {
    let (waiting, rest): (Vec<_>, Vec<_>) = std::mem::take(closing)
        .into_iter()
        .filter(|session| !session.task.is_finished())
        .partition(|session| session.port == port);
    *closing = rest;
    let deadline = Instant::now() + CLOSE_WAIT;
    for session in waiting {
        let _ = tokio::time::timeout_at(deadline, session.task).await;
    }
}

async fn run(commands: async_channel::Receiver<Command>, events: async_channel::Sender<Event>) {
    let mut sessions: HashMap<SessionId, Session> = HashMap::new();
    let mut closing: Vec<Closing> = Vec::new();
    // Network scans, by the id the app gave each: Close under it stops one.
    let mut scans: HashMap<SessionId, JoinHandle<()>> = HashMap::new();
    // OPC UA inventory exports, likewise: the task and its cancel flag.
    let mut inventories: HashMap<SessionId, (JoinHandle<()>, Arc<AtomicBool>)> = HashMap::new();
    while let Ok(command) = commands.recv().await {
        match command {
            Command::Open { session, spec } => {
                if let Some(previous) = sessions.remove(&session) {
                    previous.close(&mut closing);
                }
                let port = match &spec {
                    SessionSpec::ModbusSlave(slave) => slave.tcp_port(),
                    SessionSpec::MqttBroker(broker) => Some(broker.port),
                    SessionSpec::BacnetDevice(device) => Some(device.port),
                    SessionSpec::NatsServer(server) => Some(server.port),
                    SessionSpec::ModbusMaster(_)
                    | SessionSpec::MqttClient(_)
                    | SessionSpec::BacnetClient(_) => None,
                    SessionSpec::OpcuaServer(server) => Some(server.port),
                    SessionSpec::OpcuaClient(_) => None,
                    SessionSpec::Dnp3Outstation(outstation) => Some(outstation.port),
                    SessionSpec::Dnp3Master(_) => None,
                    SessionSpec::EnipAdapter(adapter) => Some(adapter.port),
                    SessionSpec::EnipClient(_) => None,
                    // A virtual serial device's port is a fresh pty each run.
                    SessionSpec::SerialMonitor(_) | SessionSpec::SerialDevice(_) => None,
                    SessionSpec::S7Server(server) => Some(server.port),
                    SessionSpec::S7Client(_) => None,
                    SessionSpec::NatsClient(_) => None,
                    SessionSpec::BleClient(_) => None,
                    SessionSpec::MtconnectAgent(agent) => Some(agent.port),
                    SessionSpec::MtconnectClient(_) => None,
                    SessionSpec::FocasSimulator(simulator) => Some(simulator.port),
                    SessionSpec::FocasClient(_) => None,
                    SessionSpec::SecsGemSimulator(simulator) => Some(simulator.port),
                    SessionSpec::SecsGemClient(_) => None,
                    // Virtual CAN buses are claimed by name, not by port.
                    SessionSpec::CanClient(_) | SessionSpec::CanSimulator(_) => None,
                    SessionSpec::CfxSimulator(simulator) => Some(simulator.port),
                    SessionSpec::CfxClient(_) => None,
                    #[cfg(feature = "historian")]
                    SessionSpec::HistorianClient(_) => None,
                };
                if let Some(port) = port {
                    settle(&mut closing, port).await;
                }
                let (control, control_rx) = mpsc::unbounded_channel();
                let emitter = Emitter::new(session, events.clone());
                let task = tokio::spawn(run_session(spec, control_rx, emitter));
                sessions.insert(
                    session,
                    Session {
                        control,
                        task,
                        port,
                    },
                );
            }
            Command::Close { session } if scans.contains_key(&session) => {
                if let Some(scan) = scans.remove(&session)
                    && !scan.is_finished()
                {
                    scan.abort();
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::Scan(vt_protocol::ScanEvent::Done {
                                result: Ok(()),
                                cancelled: true,
                            }),
                        })
                        .await;
                }
            }
            Command::Close { session } if inventories.contains_key(&session) => {
                if let Some((task, cancel)) = inventories.remove(&session)
                    && !task.is_finished()
                {
                    cancel.store(true, Ordering::Relaxed);
                    task.abort();
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::OpcuaInventory(
                                vt_protocol::OpcuaInventoryEvent::Done {
                                    result: Err("Cancelled".into()),
                                    cancelled: true,
                                },
                            ),
                        })
                        .await;
                }
            }
            Command::OpcuaInventory { session, spec } => {
                inventories.retain(|_, (task, _)| !task.is_finished());
                if let Some((previous, cancel)) = inventories.remove(&session) {
                    cancel.store(true, Ordering::Relaxed);
                    previous.abort();
                }
                let out = Emitter::new(session, events.clone());
                let cancel = Arc::new(AtomicBool::new(false));
                inventories.insert(
                    session,
                    (
                        tokio::spawn(opcua::inventory::run(spec, cancel.clone(), out)),
                        cancel,
                    ),
                );
            }
            Command::ScanNetwork { session, spec } => {
                scans.retain(|_, scan| !scan.is_finished());
                if let Some(previous) = scans.remove(&session) {
                    previous.abort();
                }
                let out = Emitter::new(session, events.clone());
                scans.insert(session, tokio::spawn(scan::run(spec, out)));
            }
            Command::Close { session } => match sessions.remove(&session) {
                Some(running) => running.close(&mut closing),
                None => {
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::State(SessionState::Closed { error: None }),
                        })
                        .await;
                }
            },
            Command::Write {
                session,
                point,
                value,
            } => forward(&sessions, session, Control::Write { point, value }),
            Command::Lock {
                session,
                point,
                locked,
            } => forward(&sessions, session, Control::Lock { point, locked }),
            Command::Mute {
                session,
                point,
                muted,
            } => forward(&sessions, session, Control::Mute { point, muted }),
            Command::Publish {
                session,
                topic,
                payload,
                qos,
                retain,
            } => forward(
                &sessions,
                session,
                Control::Publish {
                    topic,
                    payload,
                    qos,
                    retain,
                },
            ),
            Command::Relinquish { session, point } => {
                forward(&sessions, session, Control::Relinquish { point });
            }
            Command::DiscoverBacnet { session, spec } => {
                let events = events.clone();
                tokio::spawn(async move {
                    let found = bacnet::discover(spec).await;
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::BacnetDevices(found),
                        })
                        .await;
                });
            }
            Command::SerialSend { session, bytes } => {
                forward(&sessions, session, Control::SerialSend { bytes });
            }
            Command::SerialLog { session, path } => {
                forward(&sessions, session, Control::SerialLog { path });
            }
            Command::ListSerialPorts { session } => {
                let events = events.clone();
                tokio::spawn(async move {
                    let found = serial::list_ports().await;
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::SerialPorts(found),
                        })
                        .await;
                });
            }
            Command::Nats { session, request } => {
                if sessions.contains_key(&session) {
                    forward(&sessions, session, Control::Nats(request));
                } else {
                    let out = Emitter::new(session, events.clone());
                    nats::client::refuse(request, "Not connected", &out);
                }
            }
            Command::ScanBle { session, spec } => {
                let events = events.clone();
                tokio::spawn(ble::scan(spec, move |found| {
                    let _ = events.try_send(Event {
                        session,
                        kind: EventKind::BleDevices(found),
                    });
                }));
            }
            Command::Ble { session, request } => {
                forward(&sessions, session, Control::Ble(request));
            }
            Command::Can { session, request } => {
                if sessions.contains_key(&session) {
                    forward(&sessions, session, Control::Can(request));
                } else {
                    Emitter::new(session, events.clone())
                        .can(vt_protocol::CanEvent::Sent(Err("Not connected".into())));
                }
            }
            Command::Cfx { session, request } => {
                if sessions.contains_key(&session) {
                    forward(&sessions, session, Control::Cfx(request));
                } else {
                    let out = Emitter::new(session, events.clone());
                    match request {
                        vt_protocol::CfxRequest::Request { target, kind, .. } => {
                            out.cfx(vt_protocol::CfxEvent::Reply {
                                target,
                                kind,
                                result: Err("Not connected".into()),
                            });
                        }
                        vt_protocol::CfxRequest::Publish { address, .. } => {
                            out.published(address, Err("Not connected".into()));
                        }
                    }
                }
            }
            Command::ListCanAdapters { session } => {
                let events = events.clone();
                tokio::spawn(async move {
                    let found = can::list_adapters().await;
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::CanAdapters(found),
                        })
                        .await;
                });
            }
            #[cfg(feature = "historian")]
            Command::Historian { session, request } => {
                if !matches!(request, vt_protocol::HistorianRequest::Probe { .. })
                    && sessions.contains_key(&session)
                {
                    forward(&sessions, session, Control::Historian(request));
                } else {
                    historian::refuse(request, &Emitter::new(session, events.clone()));
                }
            }
            Command::Shutdown => break,
            Command::Opcua { session, request } => match request {
                vt_protocol::OpcuaRequest::Endpoints { url } => {
                    let events = events.clone();
                    tokio::spawn(async move {
                        let found = opcua::endpoints(url).await;
                        let _ = events
                            .send(Event {
                                session,
                                kind: EventKind::Opcua(vt_protocol::OpcuaEvent::Endpoints(found)),
                            })
                            .await;
                    });
                }
                request => forward(&sessions, session, Control::Opcua(request)),
            },
            Command::Dnp3 { session, action } => {
                forward(&sessions, session, Control::Dnp3(action));
            }
            Command::DiscoverEnip { session, spec } => {
                let events = events.clone();
                tokio::spawn(async move {
                    let found = enip::discover(spec).await;
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::EnipDevices(found),
                        })
                        .await;
                });
            }
            Command::CipRequest { session, request } => {
                forward(&sessions, session, Control::CipRequest(request));
            }
            Command::ReadS7Plc { session } => match sessions.get(&session) {
                Some(running) => {
                    let _ = running.control.send(Control::ReadS7Plc);
                }
                None => {
                    let _ = events
                        .send(Event {
                            session,
                            kind: EventKind::S7Plc(Err("Not connected".into())),
                        })
                        .await;
                }
            },
        }
    }
    for running in sessions.into_values() {
        let _ = running.control.send(Control::Close);
    }
    for scan in scans.into_values() {
        scan.abort();
    }
}

fn forward(sessions: &HashMap<SessionId, Session>, session: SessionId, control: Control) {
    if let Some(running) = sessions.get(&session) {
        let _ = running.control.send(control);
    }
}

async fn run_session(spec: SessionSpec, control: mpsc::UnboundedReceiver<Control>, out: Emitter) {
    match spec {
        SessionSpec::ModbusMaster(spec) => modbus::master::run(spec, control, &out).await,
        SessionSpec::ModbusSlave(spec) => modbus::slave::run(spec, control, &out).await,
        SessionSpec::MqttClient(spec) => mqtt::client::run(spec, control, &out).await,
        SessionSpec::MqttBroker(spec) => mqtt::simulator::run(spec, control, &out).await,
        SessionSpec::BacnetClient(spec) => bacnet::client::run(spec, control, &out).await,
        SessionSpec::BacnetDevice(spec) => bacnet::device::run(spec, control, &out).await,
        SessionSpec::OpcuaClient(spec) => opcua::client::run(spec, control, &out).await,
        SessionSpec::OpcuaServer(spec) => opcua::server::run(spec, control, &out).await,
        SessionSpec::Dnp3Master(spec) => dnp3::master::run(spec, control, &out).await,
        SessionSpec::Dnp3Outstation(spec) => dnp3::outstation::run(spec, control, &out).await,
        SessionSpec::EnipClient(spec) => enip::client::run(spec, control, &out).await,
        SessionSpec::EnipAdapter(spec) => enip::adapter::run(spec, control, &out).await,
        SessionSpec::SerialMonitor(spec) => serial::monitor::run(spec, control, &out).await,
        SessionSpec::SerialDevice(spec) => serial::device::run(spec, control, &out).await,
        SessionSpec::S7Client(spec) => s7::client::run(spec, control, &out).await,
        SessionSpec::S7Server(spec) => s7::server::run(spec, control, &out).await,
        SessionSpec::NatsClient(spec) => nats::client::run(spec, control, &out).await,
        SessionSpec::NatsServer(spec) => nats::server::run(spec, control, &out).await,
        SessionSpec::BleClient(spec) => ble::client::run(spec, control, &out).await,
        SessionSpec::MtconnectClient(spec) => mtconnect::client::run(spec, control, &out).await,
        SessionSpec::MtconnectAgent(spec) => mtconnect::agent::run(spec, control, &out).await,
        SessionSpec::FocasClient(spec) => focas::client::run(spec, control, &out).await,
        SessionSpec::FocasSimulator(spec) => focas::simulator::run(spec, control, &out).await,
        SessionSpec::SecsGemClient(spec) => secsgem::client::run(spec, control, &out).await,
        SessionSpec::SecsGemSimulator(spec) => {
            secsgem::simulator::run(spec, control, &out).await;
        }
        SessionSpec::CanClient(spec) => can::client::run(spec, control, &out).await,
        SessionSpec::CanSimulator(spec) => can::simulator::run(spec, control, &out).await,
        SessionSpec::CfxClient(spec) => cfx::client::run(*spec, control, &out).await,
        SessionSpec::CfxSimulator(spec) => cfx::simulator::run(*spec, control, &out).await,
        #[cfg(feature = "historian")]
        SessionSpec::HistorianClient(spec) => historian::run(*spec, control, &out).await,
    }
}
