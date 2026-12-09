//! One engine for the life of a command: open a session, wait for what it
//! reports, close it.

use std::time::Duration;

use async_channel::Receiver;
use tokio::time::{Instant, timeout_at};
use vt_engine::EngineHandle;
use vt_protocol::{
    Command, Event, EventKind, LogLevel, PointInfo, Quality, SessionId, SessionSpec, SessionState,
    ValueFrame,
};

/// After a frame with a bad reading, how long to wait for a better one
/// before reporting it (OPC UA's first notification may not carry every
/// variable yet).
const SETTLE: Duration = Duration::from_millis(1500);

pub struct Driver {
    engine: EngineHandle,
    events: Receiver<Event>,
    next: u64,
}

/// A session's points and one frame of their values.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub points: Vec<PointInfo>,
    pub frame: ValueFrame,
}

impl Driver {
    pub fn start() -> Result<Self, String> {
        let (engine, events) =
            vt_engine::start().map_err(|error| format!("Could not start the engine: {error}"))?;
        Ok(Self {
            engine,
            events,
            next: 1,
        })
    }

    /// A fresh session or request id.
    pub fn next_id(&mut self) -> SessionId {
        let id = SessionId(self.next);
        self.next += 1;
        id
    }

    pub fn send(&self, command: Command) {
        let _ = self.engine.send(command);
    }

    /// The next event of `session` before `deadline`; others are dropped
    /// (simulators the MCP server runs report all the time).
    pub async fn next_event(&self, session: SessionId, deadline: Instant) -> Option<EventKind> {
        loop {
            match timeout_at(deadline, self.events.recv()).await {
                Ok(Ok(event)) if event.session == session => return Some(event.kind),
                Ok(Ok(_)) => {}
                Ok(Err(_)) | Err(_) => return None,
            }
        }
    }

    /// The next event of any session; `None` once the engine has stopped.
    pub async fn next_any(&self) -> Option<Event> {
        self.events.recv().await.ok()
    }

    /// Open `spec`, wait for its points and one frame of values, close it.
    pub async fn snapshot(
        &mut self,
        spec: SessionSpec,
        wait: Duration,
    ) -> Result<Snapshot, String> {
        let wait = connect_wait(&spec, wait);
        let session = self.open(spec);
        let result = self.first_frame(session, wait).await;
        self.close(session).await;
        result
    }

    pub fn open(&mut self, spec: SessionSpec) -> SessionId {
        let session = self.next_id();
        self.send(Command::Open { session, spec });
        session
    }

    /// Close `session` and wait (briefly) for it to say it has.
    pub async fn close(&self, session: SessionId) {
        self.send(Command::Close { session });
        let deadline = Instant::now() + Duration::from_secs(3);
        while let Some(kind) = self.next_event(session, deadline).await {
            if matches!(kind, EventKind::State(SessionState::Closed { .. })) {
                break;
            }
        }
    }

    /// Points and the first frame of an open session.
    pub async fn first_frame(
        &self,
        session: SessionId,
        wait: Duration,
    ) -> Result<Snapshot, String> {
        let deadline = Instant::now() + wait;
        let mut watch = Watch::default();
        let mut settle: Option<Instant> = None;
        loop {
            let until = settle.map_or(deadline, |settle| settle.min(deadline));
            let Some(kind) = self.next_event(session, until).await else {
                if let Some(snapshot) = watch.best.take() {
                    return Ok(snapshot);
                }
                return Err(watch.timeout_reason(wait));
            };
            // A one-off read doesn't sit through the reconnect loop.
            if let EventKind::State(SessionState::Reconnecting { reason, .. }) = &kind {
                return Err(reason.clone());
            }
            match watch.take(kind)? {
                Seen::Frame(snapshot) => {
                    if snapshot
                        .frame
                        .readings
                        .iter()
                        .all(|reading| reading.quality == Quality::Good)
                    {
                        return Ok(snapshot);
                    }
                    settle.get_or_insert_with(|| Instant::now() + SETTLE);
                    watch.best = Some(snapshot);
                }
                Seen::Other => {}
            }
        }
    }

    /// Call `each` with every frame of an open session until it returns
    /// `false` or the session fails. Reconnects are reported, not fatal.
    pub async fn frames(
        &self,
        session: SessionId,
        first_wait: Duration,
        mut each: impl FnMut(&Snapshot) -> bool,
        mut on_log: impl FnMut(&str),
    ) -> Result<(), String> {
        let mut watch = Watch::default();
        let mut deadline = Instant::now() + first_wait;
        loop {
            let Some(kind) = self.next_event(session, deadline).await else {
                if watch.points.is_none() {
                    return Err(watch.timeout_reason(first_wait));
                }
                // Quiet (a slow poll or nothing published): keep waiting.
                deadline = Instant::now() + Duration::from_secs(3600);
                continue;
            };
            if let EventKind::State(SessionState::Reconnecting { reason, .. }) = &kind {
                on_log(&format!("reconnecting: {reason}"));
                continue;
            }
            if let Seen::Frame(snapshot) = watch.take(kind)? {
                deadline = Instant::now() + Duration::from_secs(3600);
                if !each(&snapshot) {
                    return Ok(());
                }
            }
        }
    }
}

/// OPC UA clients make their certificate and find the endpoint before they
/// connect: give them at least 15 s.
pub fn connect_wait(spec: &SessionSpec, wait: Duration) -> Duration {
    match spec {
        SessionSpec::OpcuaClient(_) => wait.max(Duration::from_secs(15)),
        _ => wait,
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = self.engine.send(Command::Shutdown);
    }
}

#[derive(Default)]
struct Watch {
    points: Option<Vec<PointInfo>>,
    last_error: Option<String>,
    best: Option<Snapshot>,
}

enum Seen {
    Frame(Snapshot),
    Other,
}

impl Watch {
    fn take(&mut self, kind: EventKind) -> Result<Seen, String> {
        match kind {
            EventKind::Points(points) => self.points = Some(points),
            EventKind::PointsAdded(added) => self.points.get_or_insert_with(Vec::new).extend(added),
            EventKind::Values(frame) => {
                if let Some(points) = &self.points
                    && !points.is_empty()
                    && frame.readings.len() >= points.len()
                {
                    return Ok(Seen::Frame(Snapshot {
                        points: points.clone(),
                        frame,
                    }));
                }
            }
            EventKind::State(SessionState::Closed { error: Some(error) }) => return Err(error),
            EventKind::State(SessionState::Closed { error: None }) => {
                return Err(self
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "The session stopped".into()));
            }
            EventKind::State(SessionState::Reconnecting { reason, .. }) => {
                self.last_error = Some(reason);
            }
            EventKind::Log(entry) if entry.level == LogLevel::Error => {
                self.last_error = Some(entry.message);
            }
            _ => {}
        }
        Ok(Seen::Other)
    }

    fn timeout_reason(&self, wait: Duration) -> String {
        match &self.last_error {
            Some(error) => error.clone(),
            None => format!("No answer within {:.1} s", wait.as_secs_f64()),
        }
    }
}
