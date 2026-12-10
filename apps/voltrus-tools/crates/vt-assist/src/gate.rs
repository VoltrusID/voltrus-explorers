//! The assistant's gate in front of the engine: what an engine command
//! does to the world ([`Effect`]), and what the assistant may do without
//! the user ([`AssistGate`]).
//!
//! The app runs every assistant action inside an [`ActingFor`] guard. Any
//! engine command sent while a guard lives counts as the assistant's,
//! however deep in existing model code it was sent, so a UI code path
//! called by an assistant action can't pass a command off as the user's.
//! With an assistant origin:
//!
//! - `Local` and `Read` pass;
//! - `Connect` passes only to a target the user saved ([`AssistGate::set_approved`]);
//! - `Serve` (a simulator) passes only when it listens on loopback;
//! - `Network` (scans) and `DeviceWrite` are refused and parked as
//!   [`Pending`] commands. Only [`AssistGate::confirm`], called from the
//!   confirmation sheet's button with no guard alive, releases one, exactly
//!   as it was frozen (a value the user changed in the sheet is the user's);
//! - `File` (paths on disk) is refused: files are the user's to pick.
//!
//! # A new engine command
//!
//! [`effect_of`] matches every [`Command`] variant, and every variant of
//! the request enums inside them, with no wildcard. A new variant doesn't
//! compile until it is classified here; `tests::every_command_is_classified`
//! then needs a sample of it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use vt_protocol::{
    BleRequest, CanAdapter, CfxRequest, CfxRequestKind, Command, Dnp3Action, HistorianRequest,
    NatsRequest, OpcuaRequest, Protocol, Role, SessionId, SessionSpec, opcua_host_port,
};

/// One assistant action (a tool call), for logs and pending cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CallId(pub u64);

impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "call-{}", self.0)
    }
}

/// What a command does to the world outside the app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Effect {
    /// Stays in the app: stopping, local lists, commands to simulators.
    Local,
    /// Asks a connected device without changing it.
    Read,
    /// Opens a connection to `target` (see [`target_of`]).
    Connect { target: String },
    /// Starts a simulator listening on a network port.
    Serve { loopback: bool },
    /// Scans the network or the air for devices.
    Network,
    /// Changes a real device, or plays one on a real bus.
    DeviceWrite,
    /// Reads or writes a file at a path.
    File,
}

impl Effect {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Read => "read",
            Self::Connect { .. } => "connect",
            Self::Serve { .. } => "serve",
            Self::Network => "network",
            Self::DeviceWrite => "device write",
            Self::File => "file",
        }
    }
}

/// A connection's target as the gate compares them: the protocol and the
/// address (`Modbus 192.168.1.10:502`, `Serial /dev/ttyUSB0`).
pub fn target_of(spec: &SessionSpec) -> String {
    format!("{:?} {}", spec.protocol(), spec.address().trim())
}

/// `host:port` of an AMQP URI, as a CFX client's address reads.
fn cfx_host_port(uri: &str) -> String {
    vt_protocol::CfxClientSpec {
        url: uri.to_owned(),
        ..vt_protocol::CfxClientSpec::default()
    }
    .host_port()
}

fn loopback(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host == "localhost" || host == "::1" || host.starts_with("127.")
}

/// What opening `spec` does. Clients connect; simulators serve on a port,
/// or count as device writes when they play a device on a real bus (an RTU
/// slave on a serial port, a CAN simulator on an adapter).
fn open_effect(spec: &SessionSpec) -> Effect {
    if spec.role() == Role::Client {
        return Effect::Connect {
            target: target_of(spec),
        };
    }
    let serve = |bind: &str| Effect::Serve {
        loopback: loopback(bind),
    };
    match spec {
        SessionSpec::ModbusSlave(spec) if spec.serial.is_some() => Effect::DeviceWrite,
        SessionSpec::ModbusSlave(spec) => serve(&spec.bind),
        SessionSpec::MqttBroker(spec) => serve(&spec.bind),
        // A BACnet device answers on every interface.
        SessionSpec::BacnetDevice(_) => serve("0.0.0.0"),
        SessionSpec::OpcuaServer(spec) => serve(&spec.bind),
        SessionSpec::Dnp3Outstation(spec) => serve(&spec.bind),
        SessionSpec::EnipAdapter(spec) => serve(&spec.bind),
        SessionSpec::MtconnectAgent(spec) => serve(&spec.bind),
        SessionSpec::FocasSimulator(spec) => serve(&spec.bind),
        SessionSpec::SecsGemSimulator(spec) => serve(&spec.bind),
        // A virtual port inside the app.
        SessionSpec::SerialDevice(_) => Effect::Local,
        SessionSpec::S7Server(spec) => serve(&spec.bind),
        SessionSpec::NatsServer(spec) => serve(&spec.bind),
        SessionSpec::CfxSimulator(spec) => serve(&spec.bind),
        SessionSpec::CanSimulator(spec) => match spec.hardware() {
            Some(CanAdapter::Virtual { .. }) | None => Effect::Local,
            Some(_) => Effect::DeviceWrite,
        },
        SessionSpec::ModbusMaster(_)
        | SessionSpec::MqttClient(_)
        | SessionSpec::BacnetClient(_)
        | SessionSpec::OpcuaClient(_)
        | SessionSpec::Dnp3Master(_)
        | SessionSpec::EnipClient(_)
        | SessionSpec::MtconnectClient(_)
        | SessionSpec::FocasClient(_)
        | SessionSpec::SecsGemClient(_)
        | SessionSpec::SerialMonitor(_)
        | SessionSpec::S7Client(_)
        | SessionSpec::NatsClient(_)
        | SessionSpec::BleClient(_)
        | SessionSpec::CanClient(_)
        | SessionSpec::CfxClient(_)
        | SessionSpec::HistorianClient(_) => Effect::Connect {
            target: target_of(spec),
        },
    }
}

/// CIP services that only read: Get_Attributes_All, Get_Attribute_List,
/// Get_Attribute_Single, Read Tag and Read Tag Fragmented.
const CIP_READS: [u8; 5] = [0x01, 0x03, 0x0E, 0x4C, 0x52];

/// What `command` does. `simulator` says whether a session is a simulator:
/// every command to a simulator stays in the app.
///
/// No wildcard, here or in the request matches: see the module docs.
pub fn effect_of(command: &Command, simulator: &dyn Fn(SessionId) -> bool) -> Effect {
    let on = |session: &SessionId, effect: Effect| {
        if simulator(*session) {
            Effect::Local
        } else {
            effect
        }
    };
    match command {
        Command::Open { spec, .. } => open_effect(spec),
        Command::Close { .. } | Command::Shutdown => Effect::Local,
        Command::Lock { .. } | Command::Mute { .. } => Effect::Local,
        Command::ListSerialPorts { .. } | Command::ListCanAdapters { .. } => Effect::Local,
        Command::Write { session, .. }
        | Command::Relinquish { session, .. }
        | Command::Publish { session, .. }
        | Command::SerialSend { session, .. } => on(session, Effect::DeviceWrite),
        Command::DiscoverBacnet { .. }
        | Command::DiscoverEnip { .. }
        | Command::ScanBle { .. }
        | Command::ScanNetwork { .. } => Effect::Network,
        Command::Dnp3 { session, action } => on(
            session,
            match action {
                Dnp3Action::IntegrityPoll | Dnp3Action::ClassPoll { .. } => Effect::Read,
                Dnp3Action::TimeSync
                | Dnp3Action::FreezeCounters
                | Dnp3Action::ColdRestart
                | Dnp3Action::WarmRestart
                | Dnp3Action::Operate { .. }
                | Dnp3Action::SetOnline { .. } => Effect::DeviceWrite,
            },
        ),
        Command::CipRequest { session, request } => on(
            session,
            if CIP_READS.contains(&request.service) {
                Effect::Read
            } else {
                Effect::DeviceWrite
            },
        ),
        Command::SerialLog { .. } => Effect::File,
        // Signs in to the server (a connection there) and writes the inventory to a file: the
        // file is the stricter of the two.
        Command::OpcuaInventory { .. } => Effect::File,
        Command::ReadS7Plc { session } => on(session, Effect::Read),
        Command::Nats { session, request } => on(
            session,
            match request {
                NatsRequest::Publish { .. } | NatsRequest::Request { .. } => Effect::DeviceWrite,
                NatsRequest::Streams | NatsRequest::Stream { .. } | NatsRequest::Fetch { .. } => {
                    Effect::Read
                }
            },
        ),
        Command::Historian { request, .. } => match request {
            HistorianRequest::Probe { spec } => Effect::Connect {
                target: target_of(&SessionSpec::HistorianClient(spec.clone())),
            },
            HistorianRequest::Export { .. } => Effect::File,
            HistorianRequest::Info
            | HistorianRequest::Search { .. }
            | HistorianRequest::Browse { .. }
            | HistorianRequest::Pick { .. }
            | HistorianRequest::Read { .. }
            | HistorianRequest::Latest
            | HistorianRequest::Cancel { .. } => Effect::Read,
        },
        Command::Cfx { session, request } => match request {
            // A request to another address than the connection's opens a connection there.
            CfxRequest::Request { uri, .. } if !uri.trim().is_empty() => Effect::Connect {
                target: format!("{:?} {}", Protocol::Cfx, cfx_host_port(uri)),
            },
            CfxRequest::Request { kind, .. } => on(
                session,
                match kind {
                    CfxRequestKind::GetEndpointInformation | CfxRequestKind::AreYouThere => {
                        Effect::Read
                    }
                    // Makes the equipment's reader read now.
                    CfxRequestKind::IdentifyUnits => Effect::DeviceWrite,
                },
            ),
            CfxRequest::Publish { .. } => on(session, Effect::DeviceWrite),
        },
        Command::Ble { session, request } => on(
            session,
            match request {
                BleRequest::Read { .. } | BleRequest::Notify { .. } => Effect::Read,
                BleRequest::Decode { .. } => Effect::Local,
                BleRequest::Write { .. } => Effect::DeviceWrite,
            },
        ),
        Command::Opcua { session, request } => match request {
            // Asks a server for its endpoints: a connection to that address.
            OpcuaRequest::Endpoints { url } => Effect::Connect {
                target: format!(
                    "{:?} {}",
                    Protocol::Opcua,
                    opcua_host_port(url).unwrap_or(url).trim()
                ),
            },
            OpcuaRequest::Browse { .. }
            | OpcuaRequest::Attributes { .. }
            | OpcuaRequest::Monitor { .. }
            | OpcuaRequest::Method { .. }
            | OpcuaRequest::Addresses { .. } => on(session, Effect::Read),
            OpcuaRequest::Write { .. } | OpcuaRequest::Call { .. } => {
                on(session, Effect::DeviceWrite)
            }
        },
        Command::Can { session, .. } => on(session, Effect::DeviceWrite),
    }
}

/// A command the assistant asked for and the gate parked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub id: u64,
    pub call: CallId,
    pub effect: Effect,
    /// Frozen: confirming sends exactly this (with the user's value, if
    /// they changed it in the sheet).
    pub command: Command,
}

/// What the gate did with a command, for the action log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    /// Parked for the user's confirmation as [`Pending`] `id`.
    Pending {
        id: u64,
    },
    Refused {
        reason: String,
    },
    /// Released by the user from the confirmation sheet.
    Confirmed {
        id: u64,
    },
    /// Dropped by the user.
    Cancelled {
        id: u64,
    },
}

/// One decision of the gate about an assistant command (user commands
/// aren't recorded: the gate passes them untouched).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub call: CallId,
    pub session: Option<SessionId>,
    pub effect: Effect,
    pub outcome: Outcome,
    /// The command, for the log line and the history file.
    pub command: Command,
}

/// Why a confirmation didn't send anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmError {
    /// An assistant action is running: only the user confirms.
    AssistantActive,
    /// Confirmed or cancelled already, or never parked.
    NoSuchPending,
    /// The value typed in the sheet doesn't fit the command.
    BadEdit(String),
}

impl fmt::Display for ConfirmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AssistantActive => f.write_str("Only you can confirm, not the assistant"),
            Self::NoSuchPending => f.write_str("This request was already handled"),
            Self::BadEdit(why) => f.write_str(why),
        }
    }
}

/// What the user changed in the sheet before confirming.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// A point write's new value.
    Value(f64),
}

/// The assistant's gate. Shared (`Rc`) between the model and its engine
/// wrapper, like the licence gate.
#[derive(Debug, Default)]
pub struct AssistGate {
    origin: Rc<Cell<Option<CallId>>>,
    approved: RefCell<HashSet<String>>,
    simulators: RefCell<HashMap<SessionId, bool>>,
    pending: RefCell<Vec<Pending>>,
    next_pending: Cell<u64>,
    decisions: RefCell<Vec<Decision>>,
}

/// While alive, commands sent count as `call`'s. Restores the previous
/// origin when dropped, so guards nest.
#[must_use = "the origin is reset when the guard is dropped"]
pub struct ActingFor {
    origin: Rc<Cell<Option<CallId>>>,
    previous: Option<CallId>,
}

impl Drop for ActingFor {
    fn drop(&mut self) {
        self.origin.set(self.previous);
    }
}

/// The session a command acts on.
pub fn session_of(command: &Command) -> Option<SessionId> {
    match command {
        Command::Shutdown => None,
        Command::Open { session, .. }
        | Command::Close { session }
        | Command::Write { session, .. }
        | Command::Lock { session, .. }
        | Command::Mute { session, .. }
        | Command::Publish { session, .. }
        | Command::Relinquish { session, .. }
        | Command::DiscoverBacnet { session, .. }
        | Command::Dnp3 { session, .. }
        | Command::DiscoverEnip { session, .. }
        | Command::CipRequest { session, .. }
        | Command::SerialSend { session, .. }
        | Command::SerialLog { session, .. }
        | Command::ListSerialPorts { session }
        | Command::ReadS7Plc { session }
        | Command::Nats { session, .. }
        | Command::ScanBle { session, .. }
        | Command::Ble { session, .. }
        | Command::Opcua { session, .. }
        | Command::Can { session, .. }
        | Command::Cfx { session, .. }
        | Command::ListCanAdapters { session }
        | Command::ScanNetwork { session, .. }
        | Command::OpcuaInventory { session, .. }
        | Command::Historian { session, .. } => Some(*session),
    }
}

impl AssistGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Run as the assistant's `call` until the guard drops.
    pub fn acting_for(&self, call: CallId) -> ActingFor {
        let previous = self.origin.replace(Some(call));
        ActingFor {
            origin: self.origin.clone(),
            previous,
        }
    }

    /// The assistant action running now, if any.
    pub fn origin(&self) -> Option<CallId> {
        self.origin.get()
    }

    /// The targets the user saved (every saved connection's, see
    /// [`target_of`]). Replaces the previous set.
    pub fn set_approved(&self, targets: impl IntoIterator<Item = String>) {
        *self.approved.borrow_mut() = targets.into_iter().collect();
    }

    pub fn is_approved(&self, target: &str) -> bool {
        self.approved.borrow().contains(target)
    }

    fn is_simulator(&self, session: SessionId) -> bool {
        self.simulators
            .borrow()
            .get(&session)
            .copied()
            .unwrap_or(false)
    }

    pub fn effect(&self, command: &Command) -> Effect {
        effect_of(command, &|session| self.is_simulator(session))
    }

    /// Whether `command` may reach the engine now. Commands outside an
    /// [`ActingFor`] guard are the user's and always pass. An assistant's
    /// write or scan is parked as [`Pending`]; see the module docs.
    pub fn admit(&self, command: &Command) -> bool {
        let effect = self.effect(command);
        let pass = match self.origin.get() {
            None => true,
            Some(call) => {
                let outcome = match &effect {
                    Effect::Local | Effect::Read => Outcome::Passed,
                    Effect::Serve { loopback: true } => Outcome::Passed,
                    Effect::Serve { loopback: false } => Outcome::Refused {
                        reason: "The assistant starts simulators on 127.0.0.1 only".into(),
                    },
                    Effect::Connect { target } if self.is_approved(target) => Outcome::Passed,
                    Effect::Connect { .. } => Outcome::Refused {
                        reason: "The assistant connects only to connections you saved".into(),
                    },
                    Effect::File => Outcome::Refused {
                        reason: "Files are yours to pick: the assistant can't read or write them"
                            .into(),
                    },
                    Effect::Network | Effect::DeviceWrite => {
                        let id = self.next_pending.get() + 1;
                        self.next_pending.set(id);
                        self.pending.borrow_mut().push(Pending {
                            id,
                            call,
                            effect: effect.clone(),
                            command: command.clone(),
                        });
                        Outcome::Pending { id }
                    }
                };
                let pass = outcome == Outcome::Passed;
                self.decisions.borrow_mut().push(Decision {
                    call,
                    session: session_of(command),
                    effect: effect.clone(),
                    outcome,
                    command: command.clone(),
                });
                pass
            }
        };
        if pass {
            self.track(command);
        }
        pass
    }

    /// Remember which sessions are simulators, as they open and close.
    fn track(&self, command: &Command) {
        match command {
            Command::Open { session, spec } => {
                self.simulators
                    .borrow_mut()
                    .insert(*session, spec.role() == Role::Simulator);
            }
            Command::Close { session } => {
                self.simulators.borrow_mut().remove(session);
            }
            _ => {}
        }
    }

    /// Commands waiting for the user, oldest first.
    pub fn pending(&self) -> Vec<Pending> {
        self.pending.borrow().clone()
    }

    /// Release pending command `id`, for the sheet's Confirm button only:
    /// refused while an assistant action runs, and each one is released
    /// once. Returns the command to send (outside any guard, so it passes).
    pub fn confirm(&self, id: u64, edit: Option<Edit>) -> Result<Command, ConfirmError> {
        if self.origin.get().is_some() {
            return Err(ConfirmError::AssistantActive);
        }
        let mut pending = self.pending.borrow_mut();
        let index = pending
            .iter()
            .position(|waiting| waiting.id == id)
            .ok_or(ConfirmError::NoSuchPending)?;
        let mut command = pending[index].command.clone();
        if let Some(Edit::Value(new)) = edit {
            match &mut command {
                Command::Write { value, .. } => *value = new,
                _ => {
                    return Err(ConfirmError::BadEdit(
                        "Only a point write takes a new value".into(),
                    ));
                }
            }
        }
        let parked = pending.remove(index);
        drop(pending);
        self.decisions.borrow_mut().push(Decision {
            call: parked.call,
            session: session_of(&command),
            effect: parked.effect,
            outcome: Outcome::Confirmed { id },
            command: command.clone(),
        });
        Ok(command)
    }

    /// Drop pending command `id` (the sheet's Cancel, or its card's ✕).
    pub fn cancel(&self, id: u64) -> bool {
        let mut pending = self.pending.borrow_mut();
        let Some(index) = pending.iter().position(|waiting| waiting.id == id) else {
            return false;
        };
        let parked = pending.remove(index);
        drop(pending);
        self.decisions.borrow_mut().push(Decision {
            call: parked.call,
            session: session_of(&parked.command),
            effect: parked.effect,
            outcome: Outcome::Cancelled { id },
            command: parked.command,
        });
        true
    }

    /// Decisions since the last call, for the session logs and the history.
    pub fn take_decisions(&self) -> Vec<Decision> {
        self.decisions.take()
    }
}

/// A history line for a gate decision.
pub fn history_entry(
    at_ms: u64,
    decision: &Decision,
    connection: Option<String>,
) -> crate::history::Entry {
    let mut entry =
        crate::history::Entry::note(at_ms, &crate::history::command_name(&decision.command), "");
    entry.call = Some(decision.call.0);
    entry.connection = connection;
    entry.session = decision.session;
    entry.effect = Some(decision.effect.name().to_owned());
    entry.outcome = Some(match &decision.outcome {
        Outcome::Passed => "passed".to_owned(),
        Outcome::Pending { id } => format!("pending {id}"),
        Outcome::Refused { reason } => format!("refused: {reason}"),
        Outcome::Confirmed { id } => format!("confirmed {id}"),
        Outcome::Cancelled { id } => format!("cancelled {id}"),
    });
    entry.confirmer =
        matches!(decision.outcome, Outcome::Confirmed { .. }).then(|| "you".to_owned());
    entry.command = Some(decision.command.clone());
    entry
}

/// The line a session's Log view shows for a decision, e.g.
/// `Assistant: write 55 to HR 200 Setpoint (confirmed by you)`.
pub fn log_line(decision: &Decision, point: Option<&str>) -> String {
    let what = match &decision.command {
        Command::Write {
            point: index,
            value,
            ..
        } => format!(
            "write {value} to {}",
            point.map_or_else(|| format!("point {index}"), str::to_owned)
        ),
        Command::Open { .. } => "connect".to_owned(),
        Command::Close { .. } => "disconnect".to_owned(),
        other => crate::history::command_name(other).replace('_', " "),
    };
    let how = match &decision.outcome {
        Outcome::Passed => "done".to_owned(),
        Outcome::Pending { .. } => "waiting for your confirmation".to_owned(),
        Outcome::Refused { reason } => format!("refused: {reason}"),
        Outcome::Confirmed { .. } => "confirmed by you".to_owned(),
        Outcome::Cancelled { .. } => "cancelled by you".to_owned(),
    };
    format!("Assistant: {what} ({how})")
}

#[cfg(test)]
mod tests;
