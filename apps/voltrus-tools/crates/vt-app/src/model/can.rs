//! The CAN part of the model: the editor's adapter picker and DBC file, the
//! inspector's send card, a client beside a new simulator, the demo and the
//! palette commands.

use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, PathPromptOptions, Subscription, Window};
use vt_app_core::forms::{CanAdapterKind, Field, FormError};
use vt_app_core::{Axis, ConnectionId, PaneView};
use vt_protocol::{
    CanAdapters, CanDbc, CanDbcInfo, CanEvent, CanRequest, CanSimulatorSpec,
    Command as EngineCommand, SessionId, SessionSpec, parse_can_id, parse_hex,
};
use vt_ui::Icon;
use vt_ui::text_input::{InputEvent, TextInput};

use super::AppModel;
use super::editor::{EditorKind, NEW_CAN_CLIENT_NAME, dbc_summary};
use super::palette::{Command, Entry};

/// How often an open adapter picker looks again.
const ADAPTER_REFRESH: Duration = Duration::from_secs(2);
/// DBC messages the send card offers as shortcuts.
const SHORTCUTS: usize = 6;

/// What a CAN client session told the app beyond its points.
#[derive(Debug, Default)]
pub struct CanLive {
    /// The DBC it decodes with.
    pub dbc: Option<CanDbcInfo>,
    /// The outcome of the last send from the inspector.
    pub sent: Option<Result<String, String>>,
    /// The controller's error state, once the adapter reported one.
    pub bus: Option<String>,
}

impl CanLive {
    pub fn apply(&mut self, event: CanEvent) {
        match event {
            CanEvent::Dbc(info) => self.dbc = Some(info),
            CanEvent::Sent(result) => self.sent = Some(result),
            CanEvent::Bus(state) => self.bus = Some(state),
        }
    }

    /// DBC messages worth a shortcut in the send card: those of nodes not
    /// heard on the bus yet (commands and requests of a tester), in the
    /// DBC's order.
    pub fn shortcuts(&self, seen: &[vt_protocol::PointInfo]) -> Vec<(String, String)> {
        let Some(dbc) = &self.dbc else {
            return Vec::new();
        };
        let heard: Vec<&str> = dbc
            .messages
            .iter()
            .filter(|message| {
                seen.iter()
                    .any(|point| point.address.split(' ').next() == Some(message.name.as_str()))
            })
            .map(|message| message.transmitter.as_str())
            .collect();
        dbc.messages
            .iter()
            .filter(|message| !message.signals.is_empty())
            .filter(|message| !heard.contains(&message.transmitter.as_str()))
            .take(SHORTCUTS)
            .map(|message| {
                let signals = message
                    .signals
                    .iter()
                    .map(|signal| format!("{signal}=0"))
                    .collect::<Vec<_>>()
                    .join(", ");
                (message.name.clone(), signals)
            })
            .collect()
    }
}

/// A row of the editor's adapter picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanPick {
    Port(String),
    Device(String),
    Interface(String),
    Bus(String),
}

/// The inspector's send card: an identifier (or a DBC message's name) and
/// hex bytes (or `Signal=value` pairs).
pub struct CanSendForm {
    pub id: Entity<TextInput>,
    pub data: Entity<TextInput>,
    pub extended: bool,
    pub fd: bool,
    _subscriptions: Vec<Subscription>,
}

impl CanSendForm {
    pub fn new(window: &mut Window, cx: &mut Context<AppModel>) -> Self {
        let id = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("123, 18FEEE00 or a DBC message")
                .mono()
        });
        let data = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("DE AD BE EF or Signal=1, Other=2")
                .mono()
        });
        let subscriptions = [&id, &data]
            .into_iter()
            .map(|field| {
                cx.subscribe_in(field, window, |model, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Submitted => model.send_can(window, cx),
                        InputEvent::Cancelled => window.focus(&model.focus),
                        InputEvent::Changed | InputEvent::Blurred => {}
                    }
                })
            })
            .collect();
        Self {
            id,
            data,
            extended: false,
            fd: false,
            _subscriptions: subscriptions,
        }
    }
}

/// `Throttle=80, Enable=1` as signal values.
fn parse_signals(text: &str) -> Result<Vec<(String, f64)>, String> {
    let mut signals = Vec::new();
    for item in text
        .split([',', ';'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let (name, value) = item
            .split_once('=')
            .ok_or_else(|| format!("\"{item}\" is not Signal=value"))?;
        let value: f64 = value
            .trim()
            .parse()
            .map_err(|_| format!("\"{}\" is not a number", value.trim()))?;
        signals.push((name.trim().to_owned(), value));
    }
    Ok(signals)
}

/// What the send card's fields ask for.
fn send_request(
    id: &str,
    data: &str,
    extended: bool,
    fd: bool,
    dbc: Option<&CanDbcInfo>,
) -> Result<CanRequest, String> {
    let id = id.trim();
    if let Some(message) = dbc.and_then(|dbc| dbc.messages.iter().find(|m| m.name == id)) {
        return Ok(CanRequest::SendMessage {
            message: message.name.clone(),
            signals: parse_signals(data)?,
        });
    }
    let (number, long) = parse_can_id(id).map_err(|error| {
        if dbc.is_some() {
            format!("{error}, or a message of the DBC")
        } else {
            error
        }
    })?;
    let data = parse_hex(data)?;
    let limit = if fd { 64 } else { 8 };
    if data.len() > limit {
        return Err(format!(
            "A {} frame carries at most {limit} bytes, not {}",
            if fd { "CAN FD" } else { "classic CAN" },
            data.len()
        ));
    }
    Ok(CanRequest::Send {
        id: number,
        extended: extended || long,
        fd,
        data,
    })
}

/// The palette's CAN commands.
pub(super) fn palette_entries() -> Vec<Entry> {
    vec![
        Entry {
            title: "New CAN connection…".into(),
            detail: "Watch a CAN bus through an SLCAN or gs_usb adapter, with a DBC".into(),
            icon: Icon::Plus,
            command: Command::NewCanClient,
        },
        Entry {
            title: "New CAN bus simulator…".into(),
            detail: "Play a genset's ECUs on a virtual CAN bus in this app".into(),
            icon: Icon::Server,
            command: Command::NewCanSimulator,
        },
        Entry {
            title: "Start the CAN demo".into(),
            detail: "A simulated genset and a client decoding it with its DBC".into(),
            icon: Icon::Zap,
            command: Command::CanDemo,
        },
    ]
}

impl AppModel {
    // ── Editor ────────────────────────────────────────────────────────────

    /// Called as an editor opens: a CAN client's adapter picker looks now
    /// and every few seconds while it stays open; a new simulator gets a bus
    /// no saved simulator uses.
    pub(super) fn prepare_can_editor(&mut self, cx: &mut Context<Self>) {
        let bus = self.free_can_bus();
        let Some(editor) = self.editor_mut() else {
            return;
        };
        if editor.kind == EditorKind::CanSimulator && editor.editing.is_none() {
            // A new simulator plays on a free virtual bus unless told otherwise.
            editor.can.kind = CanAdapterKind::Virtual;
            let field = editor.can.sim_bus.clone();
            field.update(cx, |input, cx| input.set_text(bus, cx));
        }
        match editor.kind {
            EditorKind::CanClient | EditorKind::CanSimulator => {
                let task = cx.spawn(async move |this, cx| {
                    loop {
                        if this
                            .update(cx, |model, cx| model.list_can_adapters(cx))
                            .is_err()
                        {
                            break;
                        }
                        cx.background_executor().timer(ADAPTER_REFRESH).await;
                    }
                });
                editor.can._refresh = Some(task);
                self.list_can_adapters(cx);
            }
            _ => {}
        }
    }

    /// Ask the engine what CAN adapters there are, if a client editor is open.
    pub fn list_can_adapters(&mut self, cx: &mut Context<Self>) {
        self.next_session += 1;
        let request = SessionId(self.next_session);
        let Some(editor) = self.editor_mut() else {
            return;
        };
        if !matches!(
            editor.kind,
            EditorKind::CanClient | EditorKind::CanSimulator
        ) || editor.can.request.is_some()
        {
            return;
        }
        editor.can.request = Some(request);
        self.engine
            .send(EngineCommand::ListCanAdapters { session: request });
        cx.notify();
    }

    pub(super) fn can_adapters_found(
        &mut self,
        request: SessionId,
        found: Result<CanAdapters, String>,
    ) {
        let Some(editor) = self.editor_mut() else {
            return;
        };
        if editor.can.request != Some(request) {
            return;
        }
        editor.can.request = None;
        editor.can.adapters = Some(found);
    }

    pub fn set_can_adapter_kind(&mut self, kind: CanAdapterKind, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor_mut() {
            editor.can.kind = kind;
            editor.error = None;
            cx.notify();
        }
    }

    /// Fill the open editor from a row of the adapter picker.
    pub fn pick_can_adapter(&mut self, pick: &CanPick, cx: &mut Context<Self>) {
        let Some(editor) = self.editor_mut() else {
            return;
        };
        editor.error = None;
        let (field, value) = match pick {
            CanPick::Port(path) => (editor.can.port.clone(), path.clone()),
            CanPick::Device(id) => (editor.can.device.clone(), id.clone()),
            CanPick::Interface(name) => (editor.can.ifname.clone(), name.clone()),
            CanPick::Bus(bus) => (editor.can.bus.clone(), bus.clone()),
        };
        field.update(cx, |input, cx| input.set_text(value.clone(), cx));
        if editor.name.read(cx).value().trim() == NEW_CAN_CLIENT_NAME {
            let label = match pick {
                CanPick::Port(path) => format!(
                    "CAN on {}",
                    vt_protocol::short_port(path).trim_start_matches("/dev/")
                ),
                CanPick::Device(_) => "CAN on gs_usb".to_owned(),
                CanPick::Interface(name) => format!("CAN on {name}"),
                CanPick::Bus(bus) => format!("CAN on {bus}"),
            };
            let name = editor.name.clone();
            name.update(cx, |input, cx| input.set_text(label, cx));
        }
        cx.notify();
    }

    pub fn set_can_dbc(&mut self, dbc: CanDbc, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor_mut() {
            editor.can.dbc_summary = dbc_summary(&dbc);
            editor.can.dbc = dbc;
            editor.error = None;
            cx.notify();
        }
    }

    /// The editor's DBC picker: read the chosen file into the form (the
    /// sandbox grants the app the file the user picked), and check it.
    pub fn choose_can_dbc(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use DBC".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = std::fs::read(&path);
            let _ = this.update(cx, |model, cx| {
                let Some(editor) = model.editor_mut() else {
                    return;
                };
                let text = read
                    .map_err(|error| format!("Cannot read {}: {error}", path.display()))
                    // DBC files from Windows tools are often Latin-1.
                    .map(|bytes| match String::from_utf8(bytes) {
                        Ok(text) => text,
                        Err(error) => error.into_bytes().iter().map(|&b| char::from(b)).collect(),
                    })
                    .and_then(|text| {
                        vt_engine::can::dbc_summary(&text)
                            .map(|summary| (text, summary))
                            .map_err(|error| {
                                format!("{} is not a DBC this app can read: {error}", path.display())
                            })
                    });
                match text {
                    Ok((text, summary)) => {
                        editor.can.dbc = CanDbc::File {
                            name: path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                            text,
                        };
                        editor.can.dbc_summary = Some(summary);
                        editor.error = None;
                    }
                    Err(message) => {
                        editor.error = Some(FormError {
                            field: Field::Dbc,
                            message,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A virtual bus no saved simulator plays on.
    fn free_can_bus(&self) -> String {
        let taken: Vec<&str> = self
            .workspace
            .connections
            .iter()
            .filter_map(|saved| match &saved.spec {
                SessionSpec::CanSimulator(simulator) if simulator.hardware().is_none() => {
                    Some(simulator.bus.as_str())
                }
                _ => None,
            })
            .collect();
        (0..)
            .map(|index| format!("vbus{index}"))
            .find(|bus| !taken.contains(&bus.as_str()))
            .unwrap_or_else(|| vt_protocol::CAN_VIRTUAL_BUS.to_owned())
    }

    // ── Inspector ─────────────────────────────────────────────────────────

    /// Send the inspector's frame (or DBC message) from the focused client.
    pub fn send_can(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection) = self.focused_connection() else {
            return;
        };
        let id = self.can_send.id.read(cx).value().to_owned();
        let data = self.can_send.data.read(cx).value().to_owned();
        let (extended, fd) = (self.can_send.extended, self.can_send.fd);
        let Some(live) = self.live.get_mut(&connection) else {
            return;
        };
        let Some(session) = live.session else {
            return;
        };
        match send_request(&id, &data, extended, fd, live.can.dbc.as_ref()) {
            Ok(request) => {
                live.can.sent = None;
                self.engine.send(EngineCommand::Can { session, request });
                window.focus(&self.focus);
            }
            Err(error) => live.can.sent = Some(Err(error)),
        }
        cx.notify();
    }

    pub fn toggle_can_extended(&mut self, cx: &mut Context<Self>) {
        self.can_send.extended = !self.can_send.extended;
        cx.notify();
    }

    pub fn toggle_can_fd(&mut self, cx: &mut Context<Self>) {
        self.can_send.fd = !self.can_send.fd;
        cx.notify();
    }

    /// Fill the send card with a DBC message and its signals.
    pub fn fill_can_message(&mut self, message: String, signals: String, cx: &mut Context<Self>) {
        let (id, data) = (self.can_send.id.clone(), self.can_send.data.clone());
        id.update(cx, |input, cx| input.set_text(message, cx));
        data.update(cx, |input, cx| input.set_text(signals, cx));
        cx.notify();
    }

    // ── Simulators and the demo ───────────────────────────────────────────

    /// After a new CAN simulator is saved: a client decoding it, side by
    /// side, where the app can open its bus a second time.
    pub(super) fn add_can_client(
        &mut self,
        name: &str,
        simulator: &CanSimulatorSpec,
        cx: &mut Context<Self>,
    ) {
        // An SLCAN or gs_usb adapter is the simulator's alone.
        let Some(client) = simulator.in_app_client() else {
            return;
        };
        let client = self
            .workspace
            .add_connection(format!("{name} client"), SessionSpec::CanClient(client));
        self.workspace
            .split(client, Axis::Horizontal, PaneView::Points);
        self.connect(client, cx);
    }

    /// A simulated genset on a virtual bus and a client decoding it with its
    /// DBC, side by side.
    pub fn start_can_demo(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(ConnectionId, ConnectionId)> {
        if !self.pro_allows(super::licence::Upsell::Demo, cx) {
            return None;
        }
        let spec = CanSimulatorSpec {
            bus: self.free_can_bus(),
            ..CanSimulatorSpec::default()
        };
        let client = spec.client();
        let simulator = self
            .workspace
            .add_connection("CAN genset simulator", SessionSpec::CanSimulator(spec));
        let client = self
            .workspace
            .add_connection("Genset (CAN)", SessionSpec::CanClient(client));
        self.show_side_by_side(client, simulator, cx);
        Some((client, simulator))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::CanMessageInfo;

    fn dbc() -> CanDbcInfo {
        CanDbcInfo {
            name: "genset".into(),
            messages: vec![
                CanMessageInfo {
                    name: "EEC1".into(),
                    id: 0x0CF0_0400,
                    extended: true,
                    transmitter: "ECU".into(),
                    signals: vec!["EngineSpeed".into()],
                },
                CanMessageInfo {
                    name: "ThrottleCommand".into(),
                    id: 0x511,
                    extended: false,
                    transmitter: "Tester".into(),
                    signals: vec!["Throttle".into()],
                },
            ],
        }
    }

    #[test]
    fn the_send_card_takes_frames_and_dbc_messages() {
        assert_eq!(
            send_request("123", "de ad", false, false, None),
            Ok(CanRequest::Send {
                id: 0x123,
                extended: false,
                fd: false,
                data: vec![0xDE, 0xAD]
            })
        );
        // Long identifiers are 29-bit without asking; the box forces it.
        assert!(matches!(
            send_request("18FEEE00", "", false, false, None),
            Ok(CanRequest::Send { extended: true, .. })
        ));
        assert!(matches!(
            send_request("7", "", true, false, None),
            Ok(CanRequest::Send { extended: true, .. })
        ));
        assert!(send_request("123", "00 01 02 03 04 05 06 07 08", false, false, None).is_err());
        assert!(send_request("123", "00 01 02 03 04 05 06 07 08", false, true, None).is_ok());
        assert_eq!(
            send_request("ThrottleCommand", "Throttle=80", false, false, Some(&dbc())),
            Ok(CanRequest::SendMessage {
                message: "ThrottleCommand".into(),
                signals: vec![("Throttle".into(), 80.0)]
            })
        );
        assert!(send_request("Nope", "", false, false, Some(&dbc())).is_err());
        assert!(send_request("ThrottleCommand", "Throttle", false, false, Some(&dbc())).is_err());
    }

    #[test]
    fn shortcuts_offer_the_messages_nobody_sent_yet() {
        let live = CanLive {
            dbc: Some(dbc()),
            ..CanLive::default()
        };
        let seen = vec![vt_protocol::PointInfo {
            id: 0,
            name: "EngineSpeed".into(),
            address: "EEC1 0CF00400".into(),
            data_type: "16-bit".into(),
            unit: "rpm".into(),
            writable: true,
            boolean: false,
            states: Vec::new(),
        }];
        assert_eq!(
            live.shortcuts(&seen),
            vec![("ThrottleCommand".to_owned(), "Throttle=0".to_owned())]
        );
    }

    #[test]
    fn palette_commands_open_one_editor_per_role_and_a_demo() {
        let commands: Vec<Command> = palette_entries()
            .into_iter()
            .map(|entry| entry.command)
            .collect();
        for command in [
            Command::NewCanClient,
            Command::NewCanSimulator,
            Command::CanDemo,
        ] {
            assert!(commands.contains(&command), "{command:?}");
        }
    }
}
