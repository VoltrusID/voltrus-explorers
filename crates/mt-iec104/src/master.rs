//! Controlling station (master): one TCP connection to a controlled station, the session engine
//! on a tokio task, and requests on top: interrogation, counter interrogation, read, clock sync,
//! test command and commands with select and execute.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};

use crate::apci::{Apdu, FrameReader};
use crate::asdu::{Asdu, InfoObject, ObjectData, Sizes};
use crate::elements::{CommandQualifier, Cp56Time2a, SetpointQualifier};
use crate::session::{Action, Role, Session, SessionConfig, SessionState};
use crate::types::{Cot, TypeId, cause};
use crate::{FrameTap, now_unix_ms, record};

/// How to reach a controlled station and how to talk to it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterConfig {
    /// Host name or IP address.
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub session: SessionConfig,
    #[serde(default)]
    pub sizes: Sizes,
    /// Originator address put in the second COT octet of every request.
    #[serde(default)]
    pub originator: u8,
    /// Send STARTDT act as soon as the connection is up.
    #[serde(default = "default_true")]
    pub auto_start: bool,
}

fn default_port() -> u16 {
    2404
}

fn default_true() -> bool {
    true
}

impl MasterConfig {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            session: SessionConfig::default(),
            sizes: Sizes::IEC104,
            originator: 0,
            auto_start: true,
        }
    }
}

/// What the master reports while connected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum MasterEvent {
    Started,
    Stopped,
    /// An ASDU from the station.
    Asdu(Asdu),
    /// An I frame whose ASDU did not decode.
    Undecodable {
        error: String,
    },
    /// A protocol deviation that did not close the connection (lenient mode).
    Warning {
        message: String,
    },
    /// The session state, a few times a second.
    State(SessionState),
    /// The connection is gone; nothing more follows.
    Closed {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MasterError {
    #[error("cannot connect to {0}: {1}")]
    Connect(String, String),
    #[error("connection to {0} not established within t0 ({1} ms)")]
    T0(String, u64),
    #[error("the connection is closed")]
    Closed,
    #[error("{0}")]
    Encode(String),
    #[error("no {what} within {ms} ms")]
    Timeout { what: String, ms: u64 },
}

/// What a command does.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CommandKind {
    /// C_SC_NA_1 / C_SC_TA_1.
    Single { on: bool },
    /// C_DC_NA_1 / C_DC_TA_1 (on = close, off = open for a breaker).
    Double { on: bool },
    /// C_RC_NA_1 / C_RC_TA_1.
    Step { higher: bool },
    /// C_SE_NA_1 / C_SE_TA_1 (normalised, as its 16-bit integer).
    SetpointNormalized { value: i16 },
    /// C_SE_NB_1 / C_SE_TB_1.
    SetpointScaled { value: i16 },
    /// C_SE_NC_1 / C_SE_TC_1.
    SetpointFloat { value: f32 },
    /// C_BO_NA_1 / C_BO_TA_1.
    Bitstring { value: u32 },
}

/// Direct execute, or select then execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandMode {
    Direct,
    SelectExecute,
}

/// A command to one information object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandRequest {
    pub ca: u16,
    pub ioa: u32,
    pub command: CommandKind,
    pub mode: CommandMode,
    /// Use the type with CP56Time2a (58-64), stamped now.
    #[serde(default)]
    pub time_tag: bool,
    /// QU of single, double and step commands (0 = no additional definition).
    #[serde(default)]
    pub qu: u8,
    /// How long to wait for each activation confirmation.
    #[serde(default = "default_actcon_ms")]
    pub actcon_timeout_ms: u64,
    /// How long to wait for the activation termination after the execute was confirmed; 0 to not
    /// wait (some stations never send one).
    #[serde(default = "default_actterm_ms")]
    pub actterm_timeout_ms: u64,
}

fn default_actcon_ms() -> u64 {
    15_000
}

fn default_actterm_ms() -> u64 {
    30_000
}

/// Which step of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandPhase {
    Select,
    Execute,
    /// Deactivation (COT 8): cancels a selection.
    Cancel,
}

/// One answer the station gave to a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandStep {
    pub phase: CommandPhase,
    /// actcon, actterm, deactcon, unknown IOA, ...
    pub cause: String,
    pub negative: bool,
    pub at_ms: i64,
}

/// How a command went: every answer in order, and the conclusion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandOutcome {
    pub steps: Vec<CommandStep>,
    /// The execute was confirmed positively (and terminated, when an actterm was awaited).
    pub ok: bool,
    /// Why not, in words.
    pub error: Option<String>,
}

impl CommandRequest {
    pub fn type_id(&self) -> TypeId {
        let base = match self.command {
            CommandKind::Single { .. } => 45,
            CommandKind::Double { .. } => 46,
            CommandKind::Step { .. } => 47,
            CommandKind::SetpointNormalized { .. } => 48,
            CommandKind::SetpointScaled { .. } => 49,
            CommandKind::SetpointFloat { .. } => 50,
            CommandKind::Bitstring { .. } => 51,
        };
        TypeId(if self.time_tag { base + 13 } else { base })
    }

    /// The ASDU for one phase of this command.
    pub fn asdu(&self, phase: CommandPhase, originator: u8) -> Asdu {
        let select = phase == CommandPhase::Select;
        let cq = |state: u8| CommandQualifier {
            state,
            qu: self.qu,
            select,
        };
        let sq = SetpointQualifier { ql: 0, select };
        let data = match self.command {
            CommandKind::Single { on } => ObjectData::SingleCommand {
                qualifier: cq(u8::from(on)),
            },
            CommandKind::Double { on } => ObjectData::DoubleCommand {
                qualifier: cq(if on { 2 } else { 1 }),
            },
            CommandKind::Step { higher } => ObjectData::StepCommand {
                qualifier: cq(if higher { 2 } else { 1 }),
            },
            CommandKind::SetpointNormalized { value } => ObjectData::SetpointNormalized {
                value,
                qualifier: sq,
            },
            CommandKind::SetpointScaled { value } => ObjectData::SetpointScaled {
                value,
                qualifier: sq,
            },
            CommandKind::SetpointFloat { value } => ObjectData::SetpointFloat {
                value,
                qualifier: sq,
            },
            CommandKind::Bitstring { value } => ObjectData::BitstringCommand { value },
        };
        let cot = if phase == CommandPhase::Cancel {
            cause::DEACTIVATION
        } else {
            cause::ACTIVATION
        };
        let time = self
            .time_tag
            .then(|| Cp56Time2a::from_unix_ms(now_unix_ms(), 0));
        Asdu::single(
            self.type_id(),
            Cot::new(cot).with_originator(originator),
            self.ca,
            self.ioa,
            data,
            time,
        )
    }
}

/// Wait for an ASDU of this type, CA and (when given) IOA with one of these causes.
struct Waiter {
    type_id: TypeId,
    ca: u16,
    ioa: Option<u32>,
    causes: Vec<u8>,
    tx: oneshot::Sender<Asdu>,
}

enum Request {
    Send(Vec<u8>),
    StartDt,
    StopDt,
    TestFr,
    Wait(Waiter),
    State(oneshot::Sender<SessionState>),
    Close,
}

/// A connected controlling station. Cloning shares the connection.
#[derive(Clone)]
pub struct Master {
    tx: mpsc::UnboundedSender<Request>,
    sizes: Sizes,
    originator: u8,
}

/// Open a TCP connection to `host` (a name or an IP address) within `t0`.
pub(crate) async fn connect_tcp(
    host: &str,
    port: u16,
    t0_ms: u64,
) -> Result<TcpStream, MasterError> {
    let target = format!("{host}:{port}");
    let bare = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let attempt = async move {
        if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
            return TcpStream::connect((ip, port)).await;
        }
        TcpStream::connect((bare.as_str(), port)).await
    };
    match tokio::time::timeout(Duration::from_millis(t0_ms), attempt).await {
        Err(_) => Err(MasterError::T0(target, t0_ms)),
        Ok(Err(e)) => Err(MasterError::Connect(target, e.to_string())),
        Ok(Ok(stream)) => {
            stream.set_nodelay(true).ok();
            Ok(stream)
        }
    }
}

impl Master {
    /// Connect (within t0), start the session task and, with `auto_start`, send STARTDT act.
    /// Every frame goes to `tap` when given.
    pub async fn connect(
        config: MasterConfig,
        tap: Option<FrameTap>,
    ) -> Result<(Self, mpsc::UnboundedReceiver<MasterEvent>), MasterError> {
        let problems = config.session.problems();
        if !problems.is_empty() {
            return Err(MasterError::Encode(problems.join("; ")));
        }
        let stream = connect_tcp(&config.host, config.port, config.session.t0_ms).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        tokio::spawn(run(stream, config.clone(), rx, events_tx, tap));
        let master = Self {
            tx,
            sizes: config.sizes,
            originator: config.originator,
        };
        if config.auto_start {
            master.start_dt()?;
        }
        Ok((master, events_rx))
    }

    fn request(&self, r: Request) -> Result<(), MasterError> {
        self.tx.send(r).map_err(|_| MasterError::Closed)
    }

    pub fn start_dt(&self) -> Result<(), MasterError> {
        self.request(Request::StartDt)
    }

    pub fn stop_dt(&self) -> Result<(), MasterError> {
        self.request(Request::StopDt)
    }

    pub fn test_fr(&self) -> Result<(), MasterError> {
        self.request(Request::TestFr)
    }

    /// Close the connection.
    pub fn close(&self) {
        let _ = self.tx.send(Request::Close);
    }

    /// The session state now.
    pub async fn state(&self) -> Result<SessionState, MasterError> {
        let (tx, rx) = oneshot::channel();
        self.request(Request::State(tx))?;
        rx.await.map_err(|_| MasterError::Closed)
    }

    /// Queue an ASDU for sending (it goes out once STARTDT is confirmed and the k window allows).
    pub fn send_asdu(&self, asdu: &Asdu) -> Result<(), MasterError> {
        let bytes = asdu
            .encode(self.sizes)
            .map_err(|e| MasterError::Encode(e.to_string()))?;
        self.request(Request::Send(bytes))
    }

    /// Send `asdu` and wait for the station's ASDU of the same type, CA and IOA with one of
    /// `causes`.
    pub async fn exchange(
        &self,
        asdu: &Asdu,
        causes: &[u8],
        timeout_ms: u64,
        what: &str,
    ) -> Result<Asdu, MasterError> {
        let rx = self.wait_for(
            asdu.type_id,
            asdu.ca,
            asdu.objects.first().map(|o| o.ioa),
            causes,
        )?;
        self.send_asdu(asdu)?;
        self.await_reply(rx, timeout_ms, what).await
    }

    fn wait_for(
        &self,
        type_id: TypeId,
        ca: u16,
        ioa: Option<u32>,
        causes: &[u8],
    ) -> Result<oneshot::Receiver<Asdu>, MasterError> {
        let (tx, rx) = oneshot::channel();
        self.request(Request::Wait(Waiter {
            type_id,
            ca,
            ioa,
            causes: causes.to_vec(),
            tx,
        }))?;
        Ok(rx)
    }

    async fn await_reply(
        &self,
        rx: oneshot::Receiver<Asdu>,
        timeout_ms: u64,
        what: &str,
    ) -> Result<Asdu, MasterError> {
        match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Err(_) => Err(MasterError::Timeout {
                what: what.into(),
                ms: timeout_ms,
            }),
            Ok(Err(_)) => Err(MasterError::Closed),
            Ok(Ok(asdu)) => Ok(asdu),
        }
    }

    fn cot(&self, cause: u8) -> Cot {
        Cot::new(cause).with_originator(self.originator)
    }

    /// Interrogation command (station: QOI 20, group n: QOI 20 + n). The data arrives as
    /// [`MasterEvent::Asdu`] with COT 20-36; this sends the activation only.
    pub fn interrogation(&self, ca: u16, qoi: u8) -> Result<(), MasterError> {
        self.send_asdu(&Asdu::single(
            TypeId::C_IC_NA_1,
            self.cot(cause::ACTIVATION),
            ca,
            0,
            ObjectData::Interrogation { qoi },
            None,
        ))
    }

    /// Interrogation and wait for the activation termination (the end of the data).
    pub async fn interrogation_complete(
        &self,
        ca: u16,
        qoi: u8,
        timeout_ms: u64,
    ) -> Result<Asdu, MasterError> {
        let rx = self.wait_for(
            TypeId::C_IC_NA_1,
            ca,
            Some(0),
            &[cause::ACTIVATION_TERM, 44, 45, 46, 47],
        )?;
        self.interrogation(ca, qoi)?;
        self.await_reply(rx, timeout_ms, "interrogation termination")
            .await
    }

    /// Counter interrogation command with QCC.
    pub fn counter_interrogation(&self, ca: u16, qcc: u8) -> Result<(), MasterError> {
        self.send_asdu(&Asdu::single(
            TypeId::C_CI_NA_1,
            self.cot(cause::ACTIVATION),
            ca,
            0,
            ObjectData::CounterInterrogation { qcc },
            None,
        ))
    }

    /// Read command for one IOA; the value arrives with COT 5 (request).
    pub fn read(&self, ca: u16, ioa: u32) -> Result<(), MasterError> {
        self.send_asdu(&Asdu::single(
            TypeId::C_RD_NA_1,
            self.cot(cause::REQUEST),
            ca,
            ioa,
            ObjectData::Read,
            None,
        ))
    }

    /// Clock synchronisation with `time`, waiting for the confirmation.
    pub async fn clock_sync(
        &self,
        ca: u16,
        time: Cp56Time2a,
        timeout_ms: u64,
    ) -> Result<Asdu, MasterError> {
        let asdu = Asdu::single(
            TypeId::C_CS_NA_1,
            self.cot(cause::ACTIVATION),
            ca,
            0,
            ObjectData::ClockSync,
            Some(time),
        );
        self.exchange(
            &asdu,
            &[cause::ACTIVATION_CON, 44, 45, 46, 47],
            timeout_ms,
            "clock sync confirmation",
        )
        .await
    }

    /// Test command with time tag (C_TS_TA_1), waiting for the confirmation.
    pub async fn test_command(
        &self,
        ca: u16,
        counter: u16,
        timeout_ms: u64,
    ) -> Result<Asdu, MasterError> {
        let time = Cp56Time2a::from_unix_ms(now_unix_ms(), 0);
        let asdu = Asdu::single(
            TypeId::C_TS_TA_1,
            self.cot(cause::ACTIVATION),
            ca,
            0,
            ObjectData::TestCommand { counter },
            Some(time),
        );
        self.exchange(
            &asdu,
            &[cause::ACTIVATION_CON, 44, 45, 46, 47],
            timeout_ms,
            "test command confirmation",
        )
        .await
    }

    /// Send one phase of a command and wait for its confirmation (actcon or deactcon, or a
    /// negative "unknown ..." answer).
    pub async fn command_phase(
        &self,
        req: &CommandRequest,
        phase: CommandPhase,
    ) -> Result<CommandStep, MasterError> {
        let asdu = req.asdu(phase, self.originator);
        let expect = if phase == CommandPhase::Cancel {
            cause::DEACTIVATION_CON
        } else {
            cause::ACTIVATION_CON
        };
        let what = match phase {
            CommandPhase::Select => "select confirmation",
            CommandPhase::Execute => "execute confirmation",
            CommandPhase::Cancel => "deactivation confirmation",
        };
        let reply = self
            .exchange(
                &asdu,
                &[expect, 44, 45, 46, 47],
                req.actcon_timeout_ms,
                what,
            )
            .await?;
        Ok(CommandStep {
            phase,
            cause: Cot::cause_name(reply.cot.cause),
            negative: reply.cot.negative || reply.cot.cause >= 44,
            at_ms: now_unix_ms(),
        })
    }

    /// Run a command to the end: select (when asked), execute, then wait for the activation
    /// termination. "ok" means the station confirmed and terminated it; whether the equipment
    /// moved shows in the monitored point, which the caller watches.
    pub async fn command(&self, req: &CommandRequest) -> CommandOutcome {
        self.command_guarded(req, &|| true).await
    }

    /// [`Self::command`], asking `may_send` before the select and again before the execute: a
    /// caller that may lose the right to command (the passive node of a redundant pair) stops
    /// there, and the station's selection times out by itself.
    pub async fn command_guarded(
        &self,
        req: &CommandRequest,
        may_send: &(dyn Fn() -> bool + Sync),
    ) -> CommandOutcome {
        const REFUSED: &str = "not allowed to send commands now";
        let mut steps = Vec::new();
        let fail = |steps: Vec<CommandStep>, error: String| CommandOutcome {
            steps,
            ok: false,
            error: Some(error),
        };
        if !may_send() {
            return fail(steps, REFUSED.into());
        }
        if req.mode == CommandMode::SelectExecute {
            match self.command_phase(req, CommandPhase::Select).await {
                Err(e) => return fail(steps, e.to_string()),
                Ok(step) if step.negative => {
                    let cause = step.cause.clone();
                    steps.push(step);
                    return fail(
                        steps,
                        format!("select refused by the station ({cause}, negative)"),
                    );
                }
                Ok(step) => steps.push(step),
            }
        }
        if !may_send() {
            return fail(steps, format!("selected, but {REFUSED}: execute not sent"));
        }
        // Register for the termination before the execute goes out.
        let term = if req.actterm_timeout_ms > 0 {
            match self.wait_for(
                req.type_id(),
                req.ca,
                Some(req.ioa),
                &[cause::ACTIVATION_TERM],
            ) {
                Ok(rx) => Some(rx),
                Err(e) => return fail(steps, e.to_string()),
            }
        } else {
            None
        };
        match self.command_phase(req, CommandPhase::Execute).await {
            Err(e) => return fail(steps, e.to_string()),
            Ok(step) if step.negative => {
                let cause = step.cause.clone();
                steps.push(step);
                return fail(
                    steps,
                    format!("execute refused by the station ({cause}, negative)"),
                );
            }
            Ok(step) => steps.push(step),
        }
        if let Some(rx) = term {
            match self
                .await_reply(rx, req.actterm_timeout_ms, "activation termination")
                .await
            {
                Err(e) => return fail(steps, format!("accepted, but {e}")),
                Ok(reply) => steps.push(CommandStep {
                    phase: CommandPhase::Execute,
                    cause: Cot::cause_name(reply.cot.cause),
                    negative: reply.cot.negative,
                    at_ms: now_unix_ms(),
                }),
            }
        }
        CommandOutcome {
            steps,
            ok: true,
            error: None,
        }
    }
}

async fn run(
    stream: TcpStream,
    config: MasterConfig,
    mut requests: mpsc::UnboundedReceiver<Request>,
    events: mpsc::UnboundedSender<MasterEvent>,
    tap: Option<FrameTap>,
) {
    let (mut reader, mut writer) = stream.into_split();
    let mut session = Session::new(config.session, Role::Controlling, Instant::now());
    let mut frames = FrameReader::new();
    let mut waiters: Vec<Waiter> = Vec::new();
    let mut buf = vec![0u8; 4096];
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut ticks: u32 = 0;
    let reason = 'conn: loop {
        let actions = tokio::select! {
            read = reader.read(&mut buf) => {
                let n = match read {
                    Ok(0) => break 'conn "connection closed by the station".to_string(),
                    Ok(n) => n,
                    Err(e) => break 'conn format!("read failed: {e}"),
                };
                frames.push(&buf[..n]);
                let mut actions = Vec::new();
                loop {
                    match frames.next_frame() {
                        Ok(None) => break,
                        Err(e) => break 'conn format!("framing error: {e}"),
                        Ok(Some(frame)) => {
                            record(&tap, false, &frame, config.sizes);
                            match Apdu::decode(&frame) {
                                Ok(apdu) => actions.extend(session.on_frame(apdu, Instant::now())),
                                Err(e) => break 'conn format!("invalid frame: {e}"),
                            }
                        }
                    }
                }
                actions
            }
            request = requests.recv() => {
                let now = Instant::now();
                match request {
                    None | Some(Request::Close) => break 'conn "closed by this master".to_string(),
                    Some(Request::Send(asdu)) => session.send_asdu(asdu, now),
                    Some(Request::StartDt) => session.start_dt(now),
                    Some(Request::StopDt) => session.stop_dt(now),
                    Some(Request::TestFr) => session.test_fr(now),
                    Some(Request::Wait(w)) => { waiters.push(w); Vec::new() }
                    Some(Request::State(tx)) => { let _ = tx.send(session.state(now)); Vec::new() }
                }
            }
            _ = tick.tick() => {
                ticks = ticks.wrapping_add(1);
                waiters.retain(|w| !w.tx.is_closed());
                let now = Instant::now();
                if ticks.is_multiple_of(2) {
                    let _ = events.send(MasterEvent::State(session.state(now)));
                }
                session.poll(now)
            }
        };
        for action in actions {
            match action {
                Action::Send(apdu) => {
                    let frame = match apdu.encode() {
                        Ok(f) => f,
                        Err(e) => break 'conn format!("cannot encode frame: {e}"),
                    };
                    if let Err(e) = writer.write_all(&frame).await {
                        break 'conn format!("write failed: {e}");
                    }
                    record(&tap, true, &frame, config.sizes);
                }
                Action::Deliver(octets) => match Asdu::decode(&octets, config.sizes) {
                    Ok(asdu) => {
                        let ioa = asdu.objects.first().map(|o| o.ioa);
                        if let Some(i) = waiters.iter().position(|w| {
                            w.type_id == asdu.type_id
                                && w.ca == asdu.ca
                                && w.causes.contains(&asdu.cot.cause)
                                && (w.ioa.is_none() || w.ioa == ioa)
                        }) {
                            let _ = waiters.swap_remove(i).tx.send(asdu.clone());
                        }
                        let _ = events.send(MasterEvent::Asdu(asdu));
                    }
                    Err(e) => {
                        let _ = events.send(MasterEvent::Undecodable {
                            error: e.to_string(),
                        });
                    }
                },
                Action::Started => {
                    let _ = events.send(MasterEvent::Started);
                }
                Action::Stopped => {
                    let _ = events.send(MasterEvent::Stopped);
                }
                Action::Warning(message) => {
                    let _ = events.send(MasterEvent::Warning { message });
                }
                Action::Close(reason) => break 'conn reason,
            }
        }
    };
    let _ = writer.shutdown().await;
    let _ = events.send(MasterEvent::Closed { reason });
}

/// Values of the objects of an ASDU, for code that wants numbers: (IOA, value, quality octet,
/// time). Commands and system objects give nothing.
pub fn monitored_values(asdu: &Asdu) -> Vec<(u32, f64, u8, Option<Cp56Time2a>)> {
    asdu.objects
        .iter()
        .filter_map(|o: &InfoObject| object_value(&o.data).map(|(v, q)| (o.ioa, v, q, o.time)))
        .collect()
}

/// The numeric value and quality octet of monitored data.
pub fn object_value(data: &ObjectData) -> Option<(f64, u8)> {
    use ObjectData::*;
    Some(match data {
        Single { value, quality } => (f64::from(u8::from(*value)), *quality),
        Double { value, quality } => (f64::from(value.bits()), *quality),
        Step { value, quality, .. } => (f64::from(*value), *quality),
        Bitstring { value, quality } => (f64::from(*value), *quality),
        Normalized { value, quality } => (
            crate::elements::normalized_to_f64(*value),
            quality.unwrap_or(0),
        ),
        Scaled { value, quality } => (f64::from(*value), *quality),
        Float { value, quality } => (f64::from(*value), *quality),
        Counter { reading } => (
            f64::from(reading.value),
            if reading.invalid {
                crate::elements::quality::IV
            } else {
                0
            },
        ),
        ProtectionEvent { state, quality, .. } => (f64::from(state.bits()), *quality),
        _ => return None,
    })
}
