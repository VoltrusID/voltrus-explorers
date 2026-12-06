//! Interop check: this crate's `GemHost` against another stack's equipment.
//!
//! ```text
//! cargo run -p mt-secsgem --example interop_host -- 127.0.0.1:5010
//! ```
//!
//! The equipment on the other end implements the small profile in `interop/README.md`
//! (`interop/secs4java8/Equipment.java`, `interop/python-secsgem/equipment.py`). Every check prints
//! one `PASS <id> ...` or `FAIL <id> ...` line; the exit code is 1 when any check failed.

use std::time::Duration;

use mt_secsgem::{
    Ackc5, CommAck, CommandParam, Drack, Eac, Erack, EventLink, GemHost, GemHostConfig, Hcack,
    HostEvent, Item, Lrack, ReportDef,
};
use tokio::sync::broadcast;
use tokio::time::{Instant, sleep, timeout};

const SV_TEMPERATURE: u64 = 1101;
const SV_STATUS: u64 = 1102;
const EC_SETPOINT: u64 = 2001;
const CE_STARTED: u64 = 3001;
const CE_STOPPED: u64 = 3002;
const ALARM_OVERHEAT: u64 = 4001;
const REPORT: u64 = 10;

struct Checks {
    pass: usize,
    fail: usize,
}

impl Checks {
    fn check(&mut self, id: &str, ok: bool, detail: impl std::fmt::Display) {
        if ok {
            self.pass += 1;
            println!("PASS {id} {detail}");
        } else {
            self.fail += 1;
            println!("FAIL {id} {detail}");
        }
    }
}

/// GEM leaves the choice between "done" (0) and "will be done" (4) to the equipment.
fn command_ok(h: Hcack) -> bool {
    matches!(h, Hcack::Acknowledged | Hcack::AcknowledgedFinishLater)
}

async fn connect(address: &str, within: Duration) -> Result<GemHost, String> {
    let deadline = Instant::now() + within;
    let mut config = GemHostConfig::new(address);
    config.hsms.t3_ms = 10_000;
    config.hsms.linktest_interval_ms = Some(2_000);
    loop {
        match GemHost::connect(config.clone()).await {
            Ok(host) => return Ok(host),
            Err(e) if Instant::now() >= deadline => return Err(e.to_string()),
            Err(_) => sleep(Duration::from_millis(250)).await,
        }
    }
}

/// Events the host published, kept until a check asks for them (they may arrive in any order).
struct Inbox {
    rx: broadcast::Receiver<HostEvent>,
    seen: Vec<HostEvent>,
}

impl Inbox {
    /// Takes the first event `pick` accepts, waiting up to `within` for it to arrive.
    async fn take<T>(
        &mut self,
        within: Duration,
        mut pick: impl FnMut(&HostEvent) -> Option<T>,
    ) -> Option<T> {
        if let Some(i) = self.seen.iter().position(|e| pick(e).is_some()) {
            return pick(&self.seen.remove(i));
        }
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            match timeout(left, self.rx.recv()).await {
                Ok(Ok(ev)) => match pick(&ev) {
                    Some(t) => return Some(t),
                    None => self.seen.push(ev),
                },
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                _ => return None,
            }
        }
    }
}

fn num(item: Option<&Item>) -> Option<f64> {
    item?.as_f64()
}

#[tokio::main]
async fn main() {
    let address = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:5010".into());
    let mut c = Checks { pass: 0, fail: 0 };
    let step = Duration::from_secs(10);

    let host = match connect(&address, Duration::from_secs(60)).await {
        Ok(h) => {
            c.check("hsms-select", true, format!("selected {address}"));
            h
        }
        Err(e) => {
            c.check("hsms-select", false, e);
            println!("RESULT pass={} fail={}", c.pass, c.fail);
            std::process::exit(1);
        }
    };
    let mut events = Inbox {
        rx: host.subscribe(),
        seen: Vec::new(),
    };

    let r = host.establish_communications().await;
    c.check(
        "S1F13",
        matches!(&r, Ok((CommAck::Accepted, Some(id))) if id.mdln == "INTEROP"),
        format!("{r:?}"),
    );

    let r = host.status_variables(&[SV_TEMPERATURE, SV_STATUS]).await;
    c.check(
        "S1F3",
        matches!(&r, Ok(v) if v.len() == 2 && v[0].as_f64().is_some() && v[1].as_str() == Some("IDLE")),
        format!("{r:?}"),
    );

    let r = host
        .status_variable_names(&[SV_TEMPERATURE, SV_STATUS])
        .await;
    c.check(
        "S1F11",
        matches!(&r, Ok(v) if v.len() == 2 && v[0].name == "Temperature" && v[0].units == "C" && v[1].name == "Status"),
        format!("{r:?}"),
    );

    let r = host.equipment_constants(&[EC_SETPOINT]).await;
    c.check(
        "S2F13",
        matches!(&r, Ok(v) if num(v.first()) == Some(50.0)),
        format!("{r:?}"),
    );

    let r = host.equipment_constant_names(&[EC_SETPOINT]).await;
    c.check(
        "S2F29",
        matches!(&r, Ok(v) if v.len() == 1 && v[0].name == "Setpoint" && v[0].min.as_f64() == Some(0.0)
            && v[0].max.as_f64() == Some(100.0) && v[0].units == "C"),
        format!("{r:?}"),
    );

    let r = host
        .set_equipment_constants(&[(EC_SETPOINT, Item::u4(75))])
        .await;
    let back = host.equipment_constants(&[EC_SETPOINT]).await;
    c.check(
        "S2F15-accept",
        matches!(r, Ok(Eac::Accepted)) && matches!(&back, Ok(v) if num(v.first()) == Some(75.0)),
        format!("{r:?}, read back {back:?}"),
    );

    let r = host
        .set_equipment_constants(&[(EC_SETPOINT, Item::u4(500))])
        .await;
    let back = host.equipment_constants(&[EC_SETPOINT]).await;
    c.check(
        "S2F15-out-of-range",
        matches!(r, Ok(Eac::OutOfRange)) && matches!(&back, Ok(v) if num(v.first()) == Some(75.0)),
        format!("{r:?}, read back {back:?}"),
    );

    let r = host.set_equipment_constants(&[(9999, Item::u4(1))]).await;
    c.check(
        "S2F15-unknown",
        matches!(r, Ok(Eac::ConstantDoesNotExist)),
        format!("{r:?}"),
    );

    let r = host
        .define_reports(&[ReportDef {
            rptid: REPORT,
            vids: vec![SV_TEMPERATURE, SV_STATUS],
        }])
        .await;
    c.check("S2F33", matches!(r, Ok(Drack::Accepted)), format!("{r:?}"));

    let r = host
        .link_event_reports(&[
            EventLink {
                ceid: CE_STARTED,
                rptids: vec![REPORT],
            },
            EventLink {
                ceid: CE_STOPPED,
                rptids: vec![REPORT],
            },
        ])
        .await;
    c.check("S2F35", matches!(r, Ok(Lrack::Accepted)), format!("{r:?}"));

    let r = host.enable_events(true, &[CE_STARTED, CE_STOPPED]).await;
    c.check("S2F37", matches!(r, Ok(Erack::Accepted)), format!("{r:?}"));

    let r = host.enable_alarms(true, Some(ALARM_OVERHEAT)).await;
    c.check("S5F3", matches!(r, Ok(Ackc5::Accepted)), format!("{r:?}"));

    let r = host
        .remote_command(
            "START",
            &[CommandParam::new("PPID", Item::ascii("RECIPE1"))],
        )
        .await;
    c.check(
        "S2F41-START",
        matches!(&r, Ok(reply) if command_ok(reply.hcack)),
        format!("{r:?}"),
    );
    let ev = events
        .take(step, |e| match e {
            HostEvent::EventReport(r) if r.ceid == CE_STARTED => Some(r.clone()),
            _ => None,
        })
        .await;
    c.check(
        "S6F11-started",
        matches!(&ev, Some(r) if r.reports.len() == 1 && r.reports[0].rptid == REPORT
            && r.reports[0].values.len() == 2 && r.reports[0].values[1].as_str() == Some("RUNNING")),
        format!("{ev:?}"),
    );
    let al = events
        .take(step, |e| match e {
            HostEvent::Alarm(a) if a.alid == ALARM_OVERHEAT => Some(a.clone()),
            _ => None,
        })
        .await;
    c.check(
        "S5F1-set",
        matches!(&al, Some(a) if a.is_set()),
        format!("{al:?}"),
    );

    // secsgem marks an alarm set only once its S5F1 has been answered: give it a moment.
    sleep(Duration::from_millis(300)).await;
    let r = host.list_alarms(&[ALARM_OVERHEAT]).await;
    c.check(
        "S5F5",
        matches!(&r, Ok(v) if v.len() == 1 && v[0].alid == ALARM_OVERHEAT && v[0].is_set()),
        format!("{r:?}"),
    );

    let r = host.remote_command("STOP", &[]).await;
    c.check(
        "S2F41-STOP",
        matches!(&r, Ok(reply) if command_ok(reply.hcack)),
        format!("{r:?}"),
    );
    let ev = events
        .take(step, |e| match e {
            HostEvent::EventReport(r) if r.ceid == CE_STOPPED => Some(r.clone()),
            _ => None,
        })
        .await;
    c.check(
        "S6F11-stopped",
        matches!(&ev, Some(r) if r.reports.len() == 1 && r.reports[0].values.get(1).and_then(Item::as_str) == Some("IDLE")),
        format!("{ev:?}"),
    );
    let al = events
        .take(step, |e| match e {
            HostEvent::Alarm(a) if a.alid == ALARM_OVERHEAT => Some(a.clone()),
            _ => None,
        })
        .await;
    c.check(
        "S5F1-cleared",
        matches!(&al, Some(a) if !a.is_set()),
        format!("{al:?}"),
    );

    let r = host.remote_command("NOPE", &[]).await;
    c.check(
        "S2F41-unknown",
        matches!(&r, Ok(reply) if reply.hcack == Hcack::CommandDoesNotExist),
        format!("{r:?}"),
    );

    // Link loss: the equipment drops TCP on DROP and listens again a moment later.
    let r = host.remote_command("DROP", &[]).await;
    let closed = events
        .take(step, |e| match e {
            HostEvent::Closed { reason } => Some(reason.clone()),
            _ => None,
        })
        .await;
    c.check(
        "link-loss-detected",
        closed.is_some(),
        format!("DROP {r:?}, closed {closed:?}"),
    );
    drop(host);
    // A host reconnects until a session works again: a session that selects and then dies (T6 on
    // linktest) is retried like a refused connect.
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut attempts = 0;
    let mut last = String::new();
    let mut ok = false;
    while !ok && Instant::now() < deadline {
        attempts += 1;
        match connect(&address, Duration::from_secs(10)).await {
            Ok(host) => {
                let r = host.establish_communications().await;
                let sv = host.status_variables(&[SV_STATUS]).await;
                ok = matches!(r, Ok((CommAck::Accepted, _))) && sv.is_ok();
                last = format!("S1F13 {r:?}, S1F3 {sv:?}");
                if ok {
                    host.disconnect();
                    sleep(Duration::from_millis(200)).await;
                }
            }
            Err(e) => last = e,
        }
    }
    c.check(
        "reconnect",
        ok,
        format!("after {attempts} attempt(s): {last}"),
    );

    println!("RESULT pass={} fail={}", c.pass, c.fail);
    std::process::exit(if c.fail == 0 { 0 } else { 1 });
}
