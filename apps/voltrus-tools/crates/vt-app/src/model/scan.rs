//! The network scan sheet (⌘K "Scan the network…", the "+" menu): the user
//! types the range, picks the protocols and the pace; the engine probes and
//! reports progress and hits; a click on a hit opens the new-connection
//! editor filled in for it. Nothing connects until the editor is saved.
//!
//! The range is always typed: the sheet suggests none, and ranges over a /24
//! ask for a second click ([`vt_protocol::SCAN_WARN_HOSTS`]) while ranges
//! over a /22 are refused ([`vt_protocol::SCAN_MAX_HOSTS`]). A scan keeps
//! running with the sheet closed, and the sheet shows it again when it is
//! reopened; Stop (or a new scan) ends it. It is Pro
//! ([`vt_store::Feature::NetworkScan`]), like the BACnet and EtherNet/IP
//! device pickers.

use gpui::{AppContext as _, Context, Entity, Subscription, Window};
use vt_protocol::{
    Command as EngineCommand, RangeSize, SCAN_DEFAULT_RATE, SCAN_DEFAULT_TIMEOUT_MS, ScanEvent,
    ScanHit, ScanProtocol, ScanRange, ScanSpec, SessionId,
};
use vt_ui::text_input::{InputEvent, InputKind, TextInput};

use super::editor::{Editor, EditorKind};
use super::licence::{self, Upsell};
use super::{AppModel, Overlay};

/// The scan sheet's state, kept while the sheet is closed.
pub struct ScanState {
    /// The range field; made when the sheet first opens.
    pub range: Option<Entity<TextInput>>,
    /// Protocols to look for.
    pub protocols: Vec<ScanProtocol>,
    /// Connection attempts per second.
    pub rate: u32,
    /// The scan running now, by its request id.
    pub running: Option<SessionId>,
    /// The range of the last scan started, as parsed.
    pub scanned: Option<ScanRange>,
    /// Probes done, of all.
    pub progress: (u32, u32),
    pub hits: Vec<ScanHit>,
    /// Why the range or the scan was refused.
    pub error: Option<String>,
    /// A range over the warning size, waiting for the user's second click:
    /// the text it was parsed from.
    pub confirm: Option<String>,
    /// The last scan ended: stopped by the user (`true`) or finished.
    pub ended: Option<bool>,
    _subscription: Option<Subscription>,
}

impl Default for ScanState {
    fn default() -> Self {
        Self {
            range: None,
            protocols: ScanProtocol::ALL.to_vec(),
            rate: SCAN_DEFAULT_RATE,
            running: None,
            scanned: None,
            progress: (0, 0),
            hits: Vec::new(),
            error: None,
            confirm: None,
            ended: None,
            _subscription: None,
        }
    }
}

impl ScanState {
    /// What the range field holds.
    pub fn range_text(&self, cx: &gpui::App) -> String {
        self.range
            .as_ref()
            .map(|field| field.read(cx).value().to_owned())
            .unwrap_or_default()
    }

    /// The range as typed, checked: `Err` says why it can't be scanned.
    pub fn parsed(&self, cx: &gpui::App) -> Result<ScanRange, String> {
        ScanRange::parse(&self.range_text(cx))
    }
}

impl AppModel {
    /// Show the scan sheet, with the last scan's results if there was one.
    pub fn open_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_previewed_theme(cx);
        if self.scan.range.is_none() {
            let field = cx.new(|cx| {
                TextInput::new(cx)
                    .placeholder("192.168.1.0/24, 10.0.0.10-10.0.0.40 or 127.0.0.1")
                    .kind(InputKind::Text)
                    .mono()
            });
            let subscription = cx.subscribe_in(
                &field,
                window,
                |model, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Submitted => model.start_scan(cx),
                    InputEvent::Cancelled => model.close_overlay(window, cx),
                    InputEvent::Changed => {
                        // A new range needs its own confirmation.
                        model.scan.confirm = None;
                        model.scan.error = None;
                        cx.notify();
                    }
                    InputEvent::Blurred => {}
                },
            );
            self.scan.range = Some(field);
            self.scan._subscription = Some(subscription);
        }
        if let Some(field) = &self.scan.range {
            field.update(cx, |field, _| field.focus(window));
        }
        self.overlay = Overlay::Scan;
        cx.notify();
    }

    /// Look for, or stop looking for, `protocol`.
    pub fn toggle_scan_protocol(&mut self, protocol: ScanProtocol, cx: &mut Context<Self>) {
        let protocols = &mut self.scan.protocols;
        if let Some(at) = protocols.iter().position(|picked| *picked == protocol) {
            protocols.remove(at);
        } else {
            protocols.push(protocol);
            protocols.sort();
        }
        self.scan.error = None;
        cx.notify();
    }

    pub fn set_scan_rate(&mut self, rate: u32, cx: &mut Context<Self>) {
        self.scan.rate = rate;
        cx.notify();
    }

    /// Scan the typed range: refused when it is malformed or too big, held
    /// for a second click when it is over a /24.
    pub fn start_scan(&mut self, cx: &mut Context<Self>) {
        let text = self.scan.range_text(cx);
        let range = match ScanRange::parse(&text) {
            Ok(range) => range,
            Err(error) => {
                self.scan.error = Some(error);
                cx.notify();
                return;
            }
        };
        if self.scan.protocols.is_empty() {
            self.scan.error = Some("Pick at least one protocol to look for.".into());
            cx.notify();
            return;
        }
        if range.size() == RangeSize::Large && self.scan.confirm.as_deref() != Some(text.as_str()) {
            self.scan.confirm = Some(text);
            self.scan.error = None;
            cx.notify();
            return;
        }
        if !self.pro_allows(Upsell::NetworkScan, cx) {
            return;
        }
        self.stop_scan(cx);
        let simulators: Vec<_> = self
            .workspace
            .connections
            .iter()
            .map(|connection| &connection.spec)
            .collect();
        let probes =
            vt_app_core::scan::probes(&self.scan.protocols, &range, simulators.iter().copied());
        self.next_session += 1;
        let request = SessionId(self.next_session);
        let spec = ScanSpec {
            range: text,
            probes,
            rate_per_s: self.scan.rate,
            timeout_ms: SCAN_DEFAULT_TIMEOUT_MS,
        };
        let scan = &mut self.scan;
        scan.confirm = None;
        scan.error = None;
        scan.ended = None;
        scan.hits.clear();
        scan.progress = (0, 0);
        scan.scanned = Some(range);
        if self.engine.send(EngineCommand::ScanNetwork {
            session: request,
            spec,
        }) {
            self.scan.running = Some(request);
        }
        cx.notify();
    }

    /// Stop the running scan, if any; what it found stays listed.
    pub fn stop_scan(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = self.scan.running.take() {
            self.engine.send(EngineCommand::Close { session: running });
            self.scan.ended = Some(true);
            cx.notify();
        }
    }

    /// An answer to a scan: only the running one's count.
    pub(super) fn scan_event(&mut self, request: SessionId, event: ScanEvent) -> bool {
        if self.scan.running != Some(request) {
            return false;
        }
        let scan = &mut self.scan;
        match event {
            ScanEvent::Progress { done, total } => scan.progress = (done, total),
            ScanEvent::Found(hit) => {
                // Loopback answers from 127.0.0.1 and localhost are one device.
                if !scan.hits.contains(&hit) {
                    scan.hits.push(hit);
                    scan.hits.sort_by(|a, b| {
                        let ip = |hit: &ScanHit| {
                            hit.address
                                .parse::<std::net::Ipv4Addr>()
                                .map_or(0, u32::from)
                        };
                        (ip(a), a.protocol(), a.port).cmp(&(ip(b), b.protocol(), b.port))
                    });
                }
            }
            ScanEvent::Done { result, cancelled } => {
                scan.running = None;
                scan.ended = Some(cancelled);
                if let Err(error) = result {
                    scan.error = Some(error);
                }
            }
        }
        true
    }

    /// The new-connection editor filled in for the `index`th hit. Nothing is
    /// saved or connected until the user saves it.
    pub fn open_scan_hit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.scan.hits.get(index) else {
            return;
        };
        let (name, spec) = vt_app_core::scan::prefill(hit);
        let kind = EditorKind::for_spec(&spec);
        // A connection Community lacks: the upsell, as for any new one.
        if let Some((protocol, role)) = kind.subject()
            && self.licensing.locked(protocol, role)
        {
            self.overlay = Overlay::None;
            self.open_licence_sheet(licence::Sheet::Upsell(Upsell::Protocol(protocol, role)), cx);
            return;
        }
        let editor = Editor::new(kind, Some((None, name, spec)), window, cx);
        self.overlay = Overlay::Editor(Box::new(editor));
        cx.notify();
    }
}
