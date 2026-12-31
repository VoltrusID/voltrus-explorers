//! Live checks for Voltrus Commissioning: a point opened from its I/O list is
//! watched on the connection that reads it, the values that prove it are
//! signed with this copy's key, and the signed readings are posted.
//!
//! - Nothing runs or is sent until the user presses Start in the inspector.
//! - The first start connects this copy to the user's Commissioning account:
//!   the browser opens the page, which shows the same code as the card.
//! - Checks only read. Signed readings wait on disk until the server has
//!   answered, so a site without internet loses none.
//!
//! What has to be seen is `vt_app_core::live_check`; signing and the calls
//! are `vt_store::commissioning`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Task};
use vt_app_core::ConnectionId;
use vt_app_core::commissioning::CommissioningLink;
use vt_app_core::live_check::{Capture, LiveCheck, Phase};
use vt_protocol::{Area, PointInfo, Quality, Reading, SessionSpec, WordOrder};
use vt_store::commissioning::{
    self, Device, Http, Outcome, Queue, Raw, ReadValue, Service, VAULT_KEY,
};
use vt_store::connection_vault::ConnectionVault;

use super::AppModel;
use super::licence::off_thread;
use super::live::Live;

/// How often running checks look at their value between frames (some
/// protocols only report changes).
const TICK: Duration = Duration::from_millis(500);
/// Ticks between two tries to send what waits, and two looks for the
/// connected account.
const SEND_TICKS: u32 = 60;
const PAIR_TICKS: u32 = 6;
/// How long the card waits for the browser: 15 minutes.
const PAIR_FOR_TICKS: u32 = 1800;

/// A point's check on the connection that reads it.
pub struct Entry {
    pub connection: ConnectionId,
    /// The point's name there; `None` until it is known which one it is.
    pub point: Option<String>,
    /// Where its readings go.
    pub origin: String,
    pub check: Result<LiveCheck, String>,
    /// The link it came from.
    pub link: CommissioningLink,
}

/// Waiting for the user to connect this copy in the browser.
pub struct Pairing {
    pub origin: String,
    pub code: String,
    /// (project, tag) of the check to start then.
    then: (String, String),
    ticks: u32,
}

pub struct LiveChecks {
    pub entries: Vec<Entry>,
    pub pairing: Option<Pairing>,
    /// Why the last start didn't, for the card.
    pub notice: Option<String>,
    device: Option<Device>,
    /// `None`: the key is kept in memory (demo runs and tests).
    vault: Option<ConnectionVault>,
    queue: Queue,
    /// Which step a waiting reading is for: (project, tag, step).
    owners: HashMap<u64, (String, String, usize)>,
    pub(crate) service: Arc<dyn Service>,
    asking: bool,
    sending: bool,
    ticks: u32,
    ticker: Option<Task<()>>,
}

impl LiveChecks {
    pub fn new(workspace: Option<&std::path::Path>) -> Self {
        let dir = workspace.and_then(std::path::Path::parent);
        Self {
            entries: Vec::new(),
            pairing: None,
            notice: None,
            device: None,
            vault: dir.map(ConnectionVault::open),
            queue: dir.map(Queue::open).unwrap_or_default(),
            owners: HashMap::new(),
            service: Arc::new(Http),
            asking: false,
            sending: false,
            ticks: 0,
            ticker: None,
        }
    }

    /// Whether a start is asking Commissioning about this copy.
    pub fn asking(&self) -> bool {
        self.asking
    }

    fn entry(&mut self, project: &str, tag: &str) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .find(|entry| entry.link.project == project && entry.link.tag == tag)
    }

    /// This copy's key: from the vault, or a new one kept there.
    fn device(&mut self) -> Result<&mut Device, String> {
        if self.device.is_none() {
            let saved = match &self.vault {
                Some(vault) => vault.get(VAULT_KEY)?,
                None => None,
            };
            let device = match saved.as_deref().and_then(Device::from_saved) {
                Some(device) => device,
                None => {
                    let device = Device::generate()?;
                    if let Some(vault) = &self.vault {
                        vault.set(VAULT_KEY, &device.to_saved())?;
                    }
                    device
                }
            };
            self.device = Some(device);
        }
        self.device
            .as_mut()
            .ok_or_else(|| "The signing key is missing.".to_owned())
    }

    fn connected(&mut self, origin: &str, id: String) -> Result<(), String> {
        let device = self.device()?;
        device.set_id(origin, Some(id));
        let saved = device.to_saved();
        match &self.vault {
            Some(vault) => vault.set(VAULT_KEY, &saved),
            None => Ok(()),
        }
    }

    /// Commissioning no longer takes this key: the next start makes a new
    /// one (a revoked key can't be connected again).
    fn disconnected(&mut self) {
        self.device = None;
        if let Some(vault) = &self.vault
            && let Err(error) = vault.delete(VAULT_KEY)
        {
            eprintln!("commissioning: {error}");
        }
    }

    fn busy(&self) -> bool {
        self.pairing.is_some()
            || !self.queue.is_empty()
            || self
                .entries
                .iter()
                .any(|entry| matches!(&entry.check, Ok(check) if check.phase == Phase::Running))
    }
}

/// The number of the entry's point on `live`: the one with its name.
pub fn point_of(entry: &Entry, live: &Live) -> Option<u32> {
    let name = entry.point.as_deref()?;
    live.points
        .iter()
        .find(|point| point.name == name)
        .map(|point| point.id)
}

/// The value a check may use now: good, and from a session that is up.
fn value_now(entry: &Entry, live: &Live) -> Option<(PointInfo, Reading)> {
    if !live.state.is_live() {
        return None;
    }
    let (info, reading) = live.point(point_of(entry, live)?)?;
    (reading.quality == Quality::Good && reading.value.is_finite()).then(|| (info.clone(), reading))
}

/// What read the value and where, signed with it.
fn source(spec: &SessionSpec, info: &PointInfo) -> String {
    let device = match spec {
        SessionSpec::ModbusMaster(spec) => format!("{} unit {}", spec.link, spec.unit_id),
        SessionSpec::OpcuaClient(spec) => spec.endpoint.clone(),
        other => other.endpoint(),
    };
    let protocol = format!("{:?}", spec.protocol()).to_ascii_lowercase();
    format!(
        "voltrus-tools/{} {protocol} {device} {}",
        env!("CARGO_PKG_VERSION"),
        info.address
    )
}

/// The registers a Modbus value was decoded from.
fn raw(spec: &SessionSpec, info: &PointInfo, reading: &Reading) -> Option<Raw> {
    let SessionSpec::ModbusMaster(spec) = spec else {
        return None;
    };
    let registers = reading.raw_words().to_vec();
    if registers.is_empty() {
        return None;
    }
    let mut first = 0u32;
    for block in &spec.blocks {
        let index = info.id.checked_sub(first)?;
        if index < u32::from(block.count) {
            return Some(Raw {
                area: match block.area {
                    Area::Coil => "coil",
                    Area::Discrete => "discrete",
                    Area::Input => "input",
                    Area::Holding => "holding",
                },
                address: block.address_of(u16::try_from(index).ok()?)?,
                registers,
                word_order: match spec.word_order {
                    WordOrder::Big => "ABCD",
                    WordOrder::Little => "CDAB",
                    WordOrder::Swapped => "BADC",
                    WordOrder::Reversed => "DCBA",
                },
                scale: block.scale,
            });
        }
        first += u32::from(block.count);
    }
    None
}

#[allow(clippy::float_cmp)]
fn read_value(check: &LiveCheck, value: f64) -> Option<ReadValue> {
    if check.is_digital() {
        Some(ReadValue::State(value == 1.0))
    } else {
        ReadValue::number(value)
    }
}

fn iso(ms: u64) -> Option<String> {
    let time = chrono::DateTime::from_timestamp_millis(i64::try_from(ms).ok()?)?;
    Some(time.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

impl AppModel {
    /// The link's point is on `connection` now: offer its live check.
    pub fn add_live_check(
        &mut self,
        link: &CommissioningLink,
        connection: ConnectionId,
        point: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // Only Commissioning itself gets signed readings.
        let Some(origin) = link
            .report
            .as_deref()
            .and_then(commissioning::trusted_origin)
            .filter(|_| !link.tag.is_empty())
        else {
            return;
        };
        self.checks.entries.retain(|entry| {
            (entry.link.project.as_str(), entry.link.tag.as_str())
                != (link.project.as_str(), link.tag.as_str())
        });
        self.checks.entries.push(Entry {
            connection,
            point,
            origin,
            check: LiveCheck::new(link.clone()),
            link: link.clone(),
        });
        cx.notify();
    }

    /// The user says `point` is the entry's point.
    pub fn attach_live_check(
        &mut self,
        project: &str,
        tag: &str,
        point: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = self.checks.entry(project, tag) {
            entry.point = Some(point);
            cx.notify();
        }
    }

    /// Start (or start over). The first time, connect this copy first.
    pub fn start_live_check(&mut self, project: &str, tag: &str, cx: &mut Context<Self>) {
        self.checks.notice = None;
        let Some(origin) = self
            .checks
            .entry(project, tag)
            .map(|entry| entry.origin.clone())
        else {
            return;
        };
        let device = match self.checks.device() {
            Ok(device) => device,
            Err(error) => {
                self.checks.notice = Some(format!("The signing key could not be kept: {error}"));
                cx.notify();
                return;
            }
        };
        if device.id(&origin).is_some() {
            if let Some(Entry {
                check: Ok(check), ..
            }) = self.checks.entry(project, tag)
            {
                check.start();
            }
            self.checks.pairing = None;
            self.run_check_ticker(cx);
            cx.notify();
            return;
        }
        let pairing = Pairing {
            code: device.code(),
            then: (project.to_owned(), tag.to_owned()),
            ticks: 0,
            origin,
        };
        let page = device.connect_url(&pairing.origin);
        self.find_device(pairing, Some(page), cx);
    }

    /// Ask Commissioning whether this copy is connected. If so start the
    /// waiting check; if not, open `page` (the first time) and keep asking.
    fn find_device(&mut self, pairing: Pairing, page: Option<String>, cx: &mut Context<Self>) {
        if self.checks.asking {
            return;
        }
        let Ok(key) = self.checks.device().map(|device| device.public_key()) else {
            return;
        };
        self.checks.asking = true;
        cx.notify();
        let service = self.checks.service.clone();
        let origin = pairing.origin.clone();
        off_thread(
            cx,
            move || service.find_device(&origin, &key),
            move |model, answer, cx| {
                model.checks.asking = false;
                match answer {
                    Ok(Some(id)) => {
                        model.checks.pairing = None;
                        let (project, tag) = pairing.then;
                        match model.checks.connected(&pairing.origin, id) {
                            Ok(()) => model.start_live_check(&project, &tag, cx),
                            Err(error) => {
                                model.checks.notice =
                                    Some(format!("The signing key could not be kept: {error}"));
                            }
                        }
                    }
                    // The page is open: the ticker asks again.
                    Ok(None) => {
                        if let Some(page) = page {
                            cx.open_url(&page);
                            model.checks.pairing = Some(pairing);
                            model.run_check_ticker(cx);
                        }
                    }
                    Err(error) => {
                        eprintln!("commissioning: {error}");
                        if page.is_some() {
                            model.checks.notice = Some(
                                "Commissioning could not be reached. Connecting this computer \
                                 needs internet once; after that, checks work without it."
                                    .into(),
                            );
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    pub fn cancel_live_pairing(&mut self, cx: &mut Context<Self>) {
        self.checks.pairing = None;
        cx.notify();
    }

    pub fn stop_live_check(&mut self, project: &str, tag: &str, cx: &mut Context<Self>) {
        if let Some(Entry {
            check: Ok(check), ..
        }) = self.checks.entry(project, tag)
        {
            check.phase = Phase::Ready;
        }
        cx.notify();
    }

    /// Runs while a check, the browser or the server is waited for.
    pub(super) fn run_check_ticker(&mut self, cx: &mut Context<Self>) {
        if self.checks.ticker.is_some() || !self.checks.busy() {
            return;
        }
        self.checks.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                match this.update(cx, |model, cx| model.check_tick(cx)) {
                    Ok(true) => {}
                    _ => break,
                }
            }
        }));
    }

    /// `false` when nothing is left to do.
    fn check_tick(&mut self, cx: &mut Context<Self>) -> bool {
        self.checks.ticks = self.checks.ticks.wrapping_add(1);
        self.observe_checks(cx);
        if self.checks.ticks.is_multiple_of(SEND_TICKS) {
            self.send_readings(cx);
        }
        if let Some(pairing) = &mut self.checks.pairing {
            pairing.ticks += 1;
            if pairing.ticks > PAIR_FOR_TICKS {
                self.checks.pairing = None;
                cx.notify();
            } else if pairing.ticks.is_multiple_of(PAIR_TICKS) {
                let again = Pairing {
                    origin: pairing.origin.clone(),
                    code: pairing.code.clone(),
                    then: pairing.then.clone(),
                    ticks: pairing.ticks,
                };
                self.find_device(again, None, cx);
            }
        }
        if self.checks.busy() {
            return true;
        }
        self.checks.ticker = None;
        false
    }

    /// Give every running check its value; sign and queue what it takes.
    pub(super) fn observe_checks(&mut self, cx: &mut Context<Self>) {
        let now = super::watch::now();
        let mut taken: Vec<(usize, Capture, PointInfo, Reading, u64)> = Vec::new();
        let mut changed = false;
        for (index, entry) in self.checks.entries.iter_mut().enumerate() {
            if !matches!(&entry.check, Ok(check) if check.phase == Phase::Running) {
                continue;
            }
            let live = self.live.get(&entry.connection);
            let read = live.and_then(|live| {
                value_now(entry, live).map(|(info, reading)| (info, reading, live.last_frame_ms))
            });
            let Ok(check) = &mut entry.check else {
                continue;
            };
            let before = check.holding();
            let capture = check.observe(now, read.as_ref().map(|(_, reading, _)| reading.value));
            changed |= before != check.holding();
            if let Some((capture, (info, reading, at))) = capture.zip(read) {
                taken.push((index, capture, info, reading, at));
            }
        }
        if changed || !taken.is_empty() {
            cx.notify();
        }
        if taken.is_empty() {
            return;
        }
        for (index, capture, info, reading, at) in taken {
            if let Err(error) = self.queue_reading(index, capture, &info, &reading, at)
                && let Ok(check) = &mut self.checks.entries[index].check
            {
                check.refused(error);
            }
        }
        self.send_readings(cx);
    }

    fn queue_reading(
        &mut self,
        index: usize,
        capture: Capture,
        info: &PointInfo,
        reading: &Reading,
        at_ms: u64,
    ) -> Result<(), String> {
        let entry = &self.checks.entries[index];
        let (origin, project, tag) = (
            entry.origin.clone(),
            entry.link.project.clone(),
            entry.link.tag.clone(),
        );
        let spec = self
            .workspace
            .connection(entry.connection)
            .map(|saved| saved.spec.clone())
            .ok_or("The connection was deleted.")?;
        let value = entry
            .check
            .as_ref()
            .ok()
            .and_then(|check| read_value(check, capture.value))
            .ok_or("This value can't be recorded.")?;
        let unsigned = commissioning::Reading {
            point: tag.clone(),
            value,
            timestamp: iso(at_ms).ok_or("This computer's clock is wrong.")?,
            source: source(&spec, info),
            raw: raw(&spec, info, reading),
        };
        let signed = self
            .checks
            .device()?
            .sign(&origin, &project, &unsigned)
            .ok_or("This computer is not connected to Commissioning any more. Start again.")?;
        let (id, saved) = self.checks.queue.push(&origin, &project, signed);
        if let Err(error) = saved {
            eprintln!("commissioning: a reading is only kept in memory: {error}");
        }
        self.checks.owners.insert(id, (project, tag, capture.step));
        Ok(())
    }

    /// Send what waits, one request at a time; it stays until answered.
    pub(crate) fn send_readings(&mut self, cx: &mut Context<Self>) {
        if self.checks.sending || self.checks.queue.is_empty() {
            return;
        }
        self.checks.sending = true;
        let service = self.checks.service.clone();
        let waiting = self.checks.queue.waiting().to_vec();
        off_thread(
            cx,
            move || commissioning::send(service.as_ref(), &waiting),
            move |model, answers, cx| {
                model.checks.sending = false;
                let reached = !answers.is_empty();
                model.apply_answers(answers, cx);
                // More was taken while these were on their way.
                if reached && !model.checks.queue.is_empty() {
                    model.send_readings(cx);
                }
                cx.notify();
            },
        );
    }

    fn apply_answers(&mut self, answers: Vec<(u64, Outcome)>, cx: &mut Context<Self>) {
        let ids: Vec<u64> = answers.iter().map(|(id, _)| *id).collect();
        let points: HashMap<u64, String> = self
            .checks
            .queue
            .waiting()
            .iter()
            .filter(|waiting| ids.contains(&waiting.id))
            .map(|waiting| {
                let tag = waiting.reading["point"].as_str().unwrap_or_default();
                (waiting.id, tag.to_owned())
            })
            .collect();
        if let Err(error) = self.checks.queue.remove(&ids) {
            eprintln!("commissioning: {error}");
        }
        for (id, outcome) in answers {
            let owner = self.checks.owners.remove(&id);
            let check = owner.as_ref().and_then(|(project, tag, step)| {
                let entry = self.checks.entry(project, tag)?;
                Some((entry.check.as_mut().ok()?, *step))
            });
            match (outcome, check) {
                (Outcome::Recorded { verified, reason }, Some((check, step))) => {
                    let before = check.phase == Phase::Verified;
                    check.received(step, verified, reason.as_deref());
                    if verified && !before {
                        let tag = check.link.tag.clone();
                        self.show_toast(format!("{tag} is verified live."), false, cx);
                    }
                }
                (Outcome::Recorded { .. }, None) => {}
                (Outcome::NotConnected, check) => {
                    let text = "This computer was disconnected in Commissioning, so the reading \
                                was not taken. Start again to connect it.";
                    match check {
                        Some((check, _)) => check.refused(text.into()),
                        None => self.show_toast(text, true, cx),
                    }
                    self.checks.disconnected();
                }
                (Outcome::Refused(reason), Some((check, _))) => check.refused(reason),
                (Outcome::Refused(reason), None) => {
                    let tag = points.get(&id).map(String::as_str).unwrap_or_default();
                    self.show_toast(
                        format!("A waiting reading of {tag} was not taken. {reason}"),
                        true,
                        cx,
                    );
                }
            }
        }
    }

    /// The Commissioning project's page of an entry.
    pub fn open_live_check_project(&self, project: &str, tag: &str, cx: &mut Context<Self>) {
        let url = self
            .checks
            .entries
            .iter()
            .find(|entry| entry.link.project == project && entry.link.tag == tag)
            .and_then(|entry| entry.link.project_url.clone());
        if let Some(url) = url {
            cx.open_url(&url);
        }
    }
}
