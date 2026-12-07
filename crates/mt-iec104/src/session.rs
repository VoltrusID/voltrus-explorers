//! The IEC 60870-5-104 transport procedures of one connection, without I/O: sequence numbers,
//! the k and w windows, the t1, t2 and t3 timers and STARTDT/STOPDT/TESTFR. Feed it received
//! frames and the time; it answers with frames to send, ASDUs to deliver and, on a protocol
//! error or a timeout, the reason to close.
//!
//! t0 (connection establishment) belongs to the code that opens the TCP connection.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::apci::{Apci, Apdu, SEQ_MOD, UFunction, seq_distance};

/// Which end of the connection this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    /// Controlling station (master, the TCP client): sends STARTDT.
    Controlling,
    /// Controlled station (outstation, the TCP server): answers STARTDT.
    Controlled,
}

/// Parameters of a connection. Defaults are the values IEC 60870-5-104 gives.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionConfig {
    /// Most I frames sent and not yet acknowledged (1-32767).
    pub k: u16,
    /// Acknowledge at the latest after this many received I frames (1-32767, at most 2/3 k).
    pub w: u16,
    /// t0: connection establishment, in ms.
    pub t0_ms: u64,
    /// t1: wait for the acknowledgement of a sent I frame or of a U activation, in ms.
    pub t1_ms: u64,
    /// t2: acknowledge received I frames at the latest after this long without own data, in ms.
    pub t2_ms: u64,
    /// t3: send TESTFR after this long without any frame received, in ms.
    pub t3_ms: u64,
    /// Close the connection on a protocol error (sequence error, I frame before STARTDT, ...).
    /// When false, the error is reported and the session goes on.
    pub strict: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            k: 12,
            w: 8,
            t0_ms: 30_000,
            t1_ms: 15_000,
            t2_ms: 10_000,
            t3_ms: 20_000,
            strict: true,
        }
    }
}

impl SessionConfig {
    /// The problems with these parameters, if any (the standard's ranges and t2 < t1).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !(1..=32_767).contains(&self.k) {
            out.push(format!("k = {} is outside 1-32767", self.k));
        }
        if !(1..=32_767).contains(&self.w) {
            out.push(format!("w = {} is outside 1-32767", self.w));
        }
        if u32::from(self.w) * 3 > u32::from(self.k) * 2 {
            out.push(format!(
                "w = {} is more than 2/3 of k = {} (the recommended maximum)",
                self.w, self.k
            ));
        }
        if self.t2_ms >= self.t1_ms {
            out.push(format!(
                "t2 = {} ms must be shorter than t1 = {} ms",
                self.t2_ms, self.t1_ms
            ));
        }
        if self.t1_ms == 0 || self.t2_ms == 0 || self.t3_ms == 0 {
            out.push("timers must be longer than 0".into());
        }
        out
    }
}

/// What the session asks its owner to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Write this frame.
    Send(Apdu),
    /// An ASDU arrived in an I frame.
    Deliver(Vec<u8>),
    /// Data transfer started (STARTDT confirmed or accepted).
    Started,
    /// Data transfer stopped (STOPDT confirmed or accepted).
    Stopped,
    /// A protocol deviation that did not close the connection (lenient mode).
    Warning(String),
    /// Close the connection for this reason. The session does nothing more.
    Close(String),
}

/// A snapshot for display: sequence numbers, windows and the time left on each timer.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    pub started: bool,
    /// V(S): next send sequence number.
    pub vs: u16,
    /// V(R): next expected receive sequence number.
    pub vr: u16,
    /// Oldest sequence number the peer has not acknowledged yet.
    pub ack: u16,
    /// I frames sent and not acknowledged (against k).
    pub unacked_sent: u16,
    /// I frames received and not acknowledged yet (against w).
    pub unacked_received: u16,
    pub k: u16,
    pub w: u16,
    /// ASDUs waiting for the k window or for STARTDT.
    pub queued: usize,
    /// Time left until t1 expires, while something waits for an acknowledgement.
    pub t1_left_ms: Option<u64>,
    /// Time left until t2 forces an S frame, while received frames are unacknowledged.
    pub t2_left_ms: Option<u64>,
    /// Time left until t3 sends TESTFR.
    pub t3_left_ms: u64,
    /// The U activation waiting for its confirmation, if any.
    pub pending_u: Option<UFunction>,
}

/// The transport procedures of one connection.
#[derive(Debug)]
pub struct Session {
    cfg: SessionConfig,
    role: Role,
    started: bool,
    vs: u16,
    vr: u16,
    ack: u16,
    /// Send time of each unacknowledged I frame, oldest first.
    sent: VecDeque<Instant>,
    unacked_received: u16,
    first_unacked_received: Option<Instant>,
    last_received: Instant,
    pending_u: Option<(UFunction, Instant)>,
    queue: VecDeque<Vec<u8>>,
    closed: bool,
    /// The last N(R) told to the peer.
    nr_sent: u16,
    /// Fault injection: never acknowledge received I frames (the peer's t1 expires).
    pub withhold_acks: bool,
    /// Fault injection: do not answer TESTFR act.
    pub ignore_testfr: bool,
}

impl Session {
    pub fn new(cfg: SessionConfig, role: Role, now: Instant) -> Self {
        Self {
            cfg,
            role,
            started: false,
            vs: 0,
            vr: 0,
            ack: 0,
            sent: VecDeque::new(),
            unacked_received: 0,
            first_unacked_received: None,
            last_received: now,
            pending_u: None,
            queue: VecDeque::new(),
            closed: false,
            nr_sent: 0,
            withhold_acks: false,
            ignore_testfr: false,
        }
    }

    pub fn config(&self) -> &SessionConfig {
        &self.cfg
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn state(&self, now: Instant) -> SessionState {
        let left = |since: Instant, ms: u64| {
            ms.saturating_sub(now.saturating_duration_since(since).as_millis() as u64)
        };
        let t1_since = [self.sent.front().copied(), self.pending_u.map(|(_, at)| at)]
            .into_iter()
            .flatten()
            .min();
        SessionState {
            started: self.started,
            vs: self.vs,
            vr: self.vr,
            ack: self.ack,
            unacked_sent: self.sent.len() as u16,
            unacked_received: self.unacked_received,
            k: self.cfg.k,
            w: self.cfg.w,
            queued: self.queue.len(),
            t1_left_ms: t1_since.map(|at| left(at, self.cfg.t1_ms)),
            t2_left_ms: self
                .first_unacked_received
                .map(|at| left(at, self.cfg.t2_ms)),
            t3_left_ms: left(self.last_received, self.cfg.t3_ms),
            pending_u: self.pending_u.map(|(f, _)| f),
        }
    }

    fn violation(&mut self, out: &mut Vec<Action>, what: String) {
        if self.cfg.strict {
            self.closed = true;
            out.push(Action::Close(what));
        } else {
            out.push(Action::Warning(what));
        }
    }

    /// Ask for data transfer (controlling station).
    pub fn start_dt(&mut self, now: Instant) -> Vec<Action> {
        self.send_u_act(UFunction::StartDtAct, now)
    }

    /// Ask to stop data transfer (controlling station). The controlled station confirms once its
    /// I frames are acknowledged.
    pub fn stop_dt(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        // Acknowledge what was received first, as the standard asks before STOPDT.
        self.send_s_if_pending(&mut out);
        out.extend(self.send_u_act(UFunction::StopDtAct, now));
        out
    }

    /// Send TESTFR act.
    pub fn test_fr(&mut self, now: Instant) -> Vec<Action> {
        self.send_u_act(UFunction::TestFrAct, now)
    }

    fn send_u_act(&mut self, function: UFunction, now: Instant) -> Vec<Action> {
        if self.closed {
            return Vec::new();
        }
        self.pending_u = Some((function, now));
        vec![Action::Send(Apdu::u(function))]
    }

    /// Queue an ASDU and send what the window allows.
    pub fn send_asdu(&mut self, asdu: Vec<u8>, now: Instant) -> Vec<Action> {
        if self.closed {
            return Vec::new();
        }
        self.queue.push_back(asdu);
        let mut out = Vec::new();
        self.flush(&mut out, now);
        out
    }

    fn flush(&mut self, out: &mut Vec<Action>, now: Instant) {
        // I frames flow only in the started state (the controlling station may send commands
        // once it has asked for STARTDT and got the confirmation).
        if !self.started {
            return;
        }
        while self.sent.len() < usize::from(self.cfg.k) {
            let Some(asdu) = self.queue.pop_front() else {
                break;
            };
            // An I frame acknowledges what was received, unless acknowledgements are withheld.
            if !self.withhold_acks {
                self.nr_sent = self.vr;
                self.unacked_received = 0;
                self.first_unacked_received = None;
            }
            out.push(Action::Send(Apdu::i(self.vs, self.nr_sent, asdu)));
            self.vs = (self.vs + 1) % SEQ_MOD;
            self.sent.push_back(now);
        }
    }

    fn send_s_if_pending(&mut self, out: &mut Vec<Action>) {
        if self.unacked_received > 0 && !self.withhold_acks {
            self.nr_sent = self.vr;
            out.push(Action::Send(Apdu::s(self.vr)));
            self.unacked_received = 0;
            self.first_unacked_received = None;
        }
    }

    /// Acknowledge sent I frames up to `nr`. Returns false when `nr` acknowledges frames that
    /// were never sent.
    fn acknowledge(&mut self, nr: u16) -> bool {
        let outstanding = seq_distance(self.vs, self.ack);
        let acked = seq_distance(nr, self.ack);
        if acked > outstanding {
            return false;
        }
        for _ in 0..acked {
            self.sent.pop_front();
        }
        self.ack = nr;
        true
    }

    /// A frame arrived.
    pub fn on_frame(&mut self, apdu: Apdu, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if self.closed {
            return out;
        }
        self.last_received = now;
        match apdu.apci {
            Apci::I { ns, nr } => {
                if !self.started {
                    let who = match self.role {
                        Role::Controlled => "I frame received before STARTDT",
                        Role::Controlling => "I frame received before STARTDT con",
                    };
                    self.violation(&mut out, who.into());
                    if self.closed {
                        return out;
                    }
                }
                if ns != self.vr {
                    self.violation(
                        &mut out,
                        format!("sequence error: N(S) = {ns}, expected {}", self.vr),
                    );
                    if self.closed {
                        return out;
                    }
                }
                if !self.acknowledge(nr) {
                    self.violation(
                        &mut out,
                        format!(
                            "N(R) = {nr} acknowledges frames never sent (V(S) = {})",
                            self.vs
                        ),
                    );
                    if self.closed {
                        return out;
                    }
                }
                self.vr = (ns + 1) % SEQ_MOD;
                self.unacked_received += 1;
                self.first_unacked_received.get_or_insert(now);
                out.push(Action::Deliver(apdu.asdu));
                if self.unacked_received >= self.cfg.w {
                    self.send_s_if_pending(&mut out);
                }
                self.flush(&mut out, now);
            }
            Apci::S { nr } => {
                if !self.acknowledge(nr) {
                    self.violation(
                        &mut out,
                        format!(
                            "N(R) = {nr} acknowledges frames never sent (V(S) = {})",
                            self.vs
                        ),
                    );
                    if self.closed {
                        return out;
                    }
                }
                self.flush(&mut out, now);
            }
            Apci::U { function } => match function.confirmation() {
                Some(confirmation) => {
                    // An activation from the peer.
                    match function {
                        UFunction::TestFrAct if self.ignore_testfr => return out,
                        UFunction::StartDtAct => {
                            if self.role == Role::Controlling {
                                self.violation(
                                    &mut out,
                                    "STARTDT act received by the controlling station".into(),
                                );
                                if self.closed {
                                    return out;
                                }
                            }
                            out.push(Action::Send(Apdu::u(confirmation)));
                            if !self.started {
                                self.started = true;
                                out.push(Action::Started);
                            }
                            self.flush(&mut out, now);
                            return out;
                        }
                        UFunction::StopDtAct => {
                            self.send_s_if_pending(&mut out);
                            out.push(Action::Send(Apdu::u(confirmation)));
                            if self.started {
                                self.started = false;
                                out.push(Action::Stopped);
                            }
                            return out;
                        }
                        _ => {}
                    }
                    out.push(Action::Send(Apdu::u(confirmation)));
                }
                None => {
                    // A confirmation: it must answer our pending activation.
                    let expected = self.pending_u.and_then(|(f, _)| f.confirmation());
                    if expected != Some(function) {
                        self.violation(
                            &mut out,
                            format!("{} received without a matching activation", function.name()),
                        );
                        return out;
                    }
                    self.pending_u = None;
                    match function {
                        UFunction::StartDtCon => {
                            self.started = true;
                            out.push(Action::Started);
                            self.flush(&mut out, now);
                        }
                        UFunction::StopDtCon => {
                            self.started = false;
                            out.push(Action::Stopped);
                        }
                        _ => {}
                    }
                }
            },
        }
        out
    }

    /// Run the timers. Call at least every few hundred milliseconds.
    pub fn poll(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if self.closed {
            return out;
        }
        let t1 = Duration::from_millis(self.cfg.t1_ms);
        if let Some(&oldest) = self.sent.front()
            && now.saturating_duration_since(oldest) >= t1
        {
            self.closed = true;
            out.push(Action::Close(format!(
                "t1 expired: I frame not acknowledged within {} ms",
                self.cfg.t1_ms
            )));
            return out;
        }
        if let Some((function, at)) = self.pending_u
            && now.saturating_duration_since(at) >= t1
        {
            self.closed = true;
            out.push(Action::Close(format!(
                "t1 expired: {} not confirmed within {} ms",
                function.name(),
                self.cfg.t1_ms
            )));
            return out;
        }
        if let Some(first) = self.first_unacked_received
            && now.saturating_duration_since(first) >= Duration::from_millis(self.cfg.t2_ms)
        {
            self.send_s_if_pending(&mut out);
        }
        if self.pending_u.is_none()
            && now.saturating_duration_since(self.last_received)
                >= Duration::from_millis(self.cfg.t3_ms)
        {
            out.extend(self.test_fr(now));
            // Count t3 again from now, so a silent peer gets one TESTFR per t3 (t1 closes first).
            self.last_received = now;
        }
        self.flush(&mut out, now);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sends(actions: &[Action]) -> Vec<Apci> {
        actions
            .iter()
            .filter_map(|a| {
                if let Action::Send(apdu) = a {
                    Some(apdu.apci)
                } else {
                    None
                }
            })
            .collect()
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// A controlling and a controlled session after STARTDT.
    fn started_pair(cfg: SessionConfig, t: Instant) -> (Session, Session) {
        let mut master = Session::new(cfg, Role::Controlling, t);
        let mut station = Session::new(cfg, Role::Controlled, t);
        let act = master.start_dt(t);
        let Action::Send(apdu) = &act[0] else {
            panic!()
        };
        let con = station.on_frame(apdu.clone(), t);
        assert!(con.contains(&Action::Started));
        let Action::Send(apdu) = &con[0] else {
            panic!()
        };
        assert!(master.on_frame(apdu.clone(), t).contains(&Action::Started));
        (master, station)
    }

    #[test]
    fn startdt_handshake_and_data_only_after_it() {
        let t = Instant::now();
        let mut master = Session::new(SessionConfig::default(), Role::Controlling, t);
        // Queued before STARTDT con: nothing goes out.
        assert!(master.send_asdu(vec![100], t).is_empty());
        assert_eq!(master.state(t).queued, 1);
        assert_eq!(
            sends(&master.start_dt(t)),
            [Apci::U {
                function: UFunction::StartDtAct
            }]
        );
        let out = master.on_frame(Apdu::u(UFunction::StartDtCon), t);
        assert_eq!(out[0], Action::Started);
        assert_eq!(sends(&out), [Apci::I { ns: 0, nr: 0 }]);
    }

    #[test]
    fn i_frames_before_startdt_close_a_strict_station_and_warn_a_lenient_one() {
        let t = Instant::now();
        let mut station = Session::new(SessionConfig::default(), Role::Controlled, t);
        let out = station.on_frame(Apdu::i(0, 0, vec![100]), t);
        assert!(matches!(&out[0], Action::Close(r) if r.contains("before STARTDT")));
        assert!(station.is_closed());
        let mut lenient = Session::new(
            SessionConfig {
                strict: false,
                ..SessionConfig::default()
            },
            Role::Controlled,
            t,
        );
        let out = lenient.on_frame(Apdu::i(0, 0, vec![100]), t);
        assert!(matches!(&out[0], Action::Warning(_)));
        assert!(out.contains(&Action::Deliver(vec![100])));
    }

    #[test]
    fn the_k_window_holds_frames_until_acknowledged() {
        let t = Instant::now();
        let cfg = SessionConfig {
            k: 3,
            w: 2,
            ..SessionConfig::default()
        };
        let (_, mut station) = started_pair(cfg, t);
        let mut sent = 0;
        for i in 0..5u8 {
            sent += sends(&station.send_asdu(vec![1, i], t)).len();
        }
        assert_eq!(sent, 3, "k = 3");
        assert_eq!(station.state(t).queued, 2);
        // The master acknowledges two: two more go out.
        let out = station.on_frame(Apdu::s(2), t);
        assert_eq!(
            sends(&out),
            [Apci::I { ns: 3, nr: 0 }, Apci::I { ns: 4, nr: 0 }]
        );
        assert_eq!(station.state(t).unacked_sent, 3);
    }

    #[test]
    fn w_received_frames_force_an_acknowledgement_and_t2_sends_one_for_fewer() {
        let t = Instant::now();
        let cfg = SessionConfig {
            w: 2,
            ..SessionConfig::default()
        };
        let (mut master, _) = started_pair(cfg, t);
        assert!(sends(&master.on_frame(Apdu::i(0, 0, vec![1]), t)).is_empty());
        assert_eq!(
            sends(&master.on_frame(Apdu::i(1, 0, vec![2]), t)),
            [Apci::S { nr: 2 }]
        );
        // One more, then nothing until t2.
        master.on_frame(Apdu::i(2, 0, vec![3]), t);
        assert!(sends(&master.poll(t + ms(9_999))).is_empty());
        assert_eq!(sends(&master.poll(t + ms(10_000))), [Apci::S { nr: 3 }]);
    }

    #[test]
    fn t1_closes_when_an_i_frame_stays_unacknowledged() {
        let t = Instant::now();
        let (mut master, _) = started_pair(SessionConfig::default(), t);
        master.send_asdu(vec![100], t);
        assert_eq!(master.state(t + ms(5_000)).t1_left_ms, Some(10_000));
        assert!(
            master
                .poll(t + ms(14_999))
                .iter()
                .all(|a| !matches!(a, Action::Close(_)))
        );
        let out = master.poll(t + ms(15_000));
        assert!(matches!(&out[0], Action::Close(r) if r.starts_with("t1 expired")));
    }

    #[test]
    fn t3_sends_testfr_and_t1_closes_when_it_is_not_confirmed() {
        let t = Instant::now();
        let (mut master, mut station) = started_pair(SessionConfig::default(), t);
        let out = master.poll(t + ms(20_000));
        assert_eq!(
            sends(&out),
            [Apci::U {
                function: UFunction::TestFrAct
            }]
        );
        // A station that answers keeps the link up.
        let Action::Send(act) = &out[0] else { panic!() };
        let con = station.on_frame(act.clone(), t + ms(20_010));
        let Action::Send(con) = &con[0] else { panic!() };
        master.on_frame(con.clone(), t + ms(20_020));
        assert_eq!(master.state(t + ms(20_020)).pending_u, None);
        // A station that does not answer: t1 after the TESTFR closes.
        station.ignore_testfr = true;
        let out = master.poll(t + ms(40_020));
        let Action::Send(act) = &out[0] else { panic!() };
        assert!(station.on_frame(act.clone(), t + ms(40_030)).is_empty());
        let out = master.poll(t + ms(55_020));
        assert!(matches!(&out[0], Action::Close(r) if r.contains("TESTFR act not confirmed")));
    }

    #[test]
    fn sequence_errors_and_bad_acknowledgements_close() {
        let t = Instant::now();
        let (mut master, _) = started_pair(SessionConfig::default(), t);
        let out = master.on_frame(Apdu::i(5, 0, vec![1]), t);
        assert!(matches!(&out[0], Action::Close(r) if r.contains("N(S) = 5, expected 0")));
        let (mut master, _) = started_pair(SessionConfig::default(), t);
        let out = master.on_frame(Apdu::s(3), t);
        assert!(matches!(&out[0], Action::Close(r) if r.contains("never sent")));
    }

    #[test]
    fn stopdt_acknowledges_first_and_stops_both_sides() {
        let t = Instant::now();
        let (mut master, mut station) = started_pair(SessionConfig::default(), t);
        master.on_frame(Apdu::i(0, 0, vec![1]), t);
        let out = master.stop_dt(t);
        assert_eq!(
            sends(&out),
            [
                Apci::S { nr: 1 },
                Apci::U {
                    function: UFunction::StopDtAct
                }
            ]
        );
        let Action::Send(stop) = &out[1] else {
            panic!()
        };
        let reply = station.on_frame(stop.clone(), t);
        assert!(reply.contains(&Action::Stopped));
        let con = reply
            .iter()
            .find_map(|a| {
                if let Action::Send(apdu) = a {
                    Some(apdu.clone())
                } else {
                    None
                }
            })
            .unwrap();
        assert!(master.on_frame(con, t).contains(&Action::Stopped));
        assert!(!master.is_started() && !station.is_started());
    }

    #[test]
    fn sequence_numbers_wrap_at_32768() {
        let t = Instant::now();
        let cfg = SessionConfig {
            k: 2,
            ..SessionConfig::default()
        };
        let (_, mut station) = started_pair(cfg, t);
        station.vs = 32_767;
        station.ack = 32_767;
        let out = station.send_asdu(vec![1], t);
        assert_eq!(sends(&out), [Apci::I { ns: 32_767, nr: 0 }]);
        assert_eq!(
            sends(&station.send_asdu(vec![2], t)),
            [Apci::I { ns: 0, nr: 0 }]
        );
        assert!(
            station
                .on_frame(Apdu::s(1), t)
                .iter()
                .all(|a| !matches!(a, Action::Close(_)))
        );
        assert_eq!(station.state(t).unacked_sent, 0);
    }

    #[test]
    fn parameter_checks() {
        assert!(SessionConfig::default().problems().is_empty());
        let bad = SessionConfig {
            k: 3,
            w: 3,
            t2_ms: 20_000,
            ..SessionConfig::default()
        };
        let problems = bad.problems();
        assert!(problems.iter().any(|p| p.contains("2/3")));
        assert!(problems.iter().any(|p| p.contains("t2")));
    }
}
