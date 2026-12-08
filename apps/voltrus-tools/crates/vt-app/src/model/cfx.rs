//! The IPC-CFX parts of the model: each connection's message stream and stations, the inspector's request
//! form, the CA certificate picker of the editor, a client beside a new simulator, and the demo line.

use std::collections::VecDeque;
use std::ops::Range;

use gpui::{AppContext as _, Context, Entity, PathPromptOptions, Subscription, Window};
use vt_app_core::{Axis, ConnectionId, PaneView};
use vt_protocol::{
    CfxEvent, CfxMessage, CfxReply, CfxRequest, CfxRequestKind, CfxSeverity, CfxSimulatorSpec,
    CfxStation, Command as EngineCommand, SessionSpec,
};
use vt_ui::Icon;
use vt_ui::text_input::{InputEvent, InputKind, TextInput};

use super::AppModel;
use super::palette::{Command, Entry};

/// Messages one connection keeps; older ones leave the list (the traffic view keeps its own).
pub const MESSAGES: usize = 2000;
const DEFAULT_TIMEOUT_MS: u64 = 5000;
/// Ports the demo simulator tries, from the simulator's default.
const DEMO_PORTS: Range<u16> = 5673..5773;

/// A certificate or key file the CFX editors read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CfxFile {
    /// The client's certificate: PEM, or a PKCS#12 bundle with the key.
    ClientCert,
    ClientKey,
    /// The simulator's own server certificate and key.
    SimCert,
    SimKey,
    /// Another CA whose client certificates the simulator accepts.
    SimClientCa,
}

impl CfxFile {
    fn prompt(self) -> &'static str {
        match self {
            Self::ClientCert | Self::SimCert => "Use certificate",
            Self::ClientKey | Self::SimKey => "Use private key",
            Self::SimClientCa => "Use CA certificate",
        }
    }

    fn field(self) -> vt_app_core::forms::Field {
        match self {
            Self::ClientKey | Self::SimKey => vt_app_core::forms::Field::PrivateKey,
            _ => vt_app_core::forms::Field::Certificate,
        }
    }
}

/// The client that watches a simulator: with TLS it trusts the simulator's CA, and when the simulator requires
/// client certificates it gets one from that CA (named after the client).
pub fn cfx_client_of(simulator: &CfxSimulatorSpec, name: &str) -> vt_protocol::CfxClientSpec {
    let mut client = simulator.client();
    if simulator.tls && simulator.require_client_cert && !simulator.ca_key.is_empty() {
        let common_name: String = format!("{name} client")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let common_name = common_name.trim_matches('-').to_owned();
        let _ = vt_engine::cfx_tls::issue_client(simulator, &mut client, &common_name);
    }
    client
}

/// Which messages the stream lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    /// Messages with an error or a warning.
    Problems,
}

/// A request sent from the inspector, and its answer once it came.
#[derive(Clone, Debug)]
pub enum Reply {
    Waiting {
        target: String,
        kind: CfxRequestKind,
    },
    Done {
        target: String,
        kind: CfxRequestKind,
        result: Result<Box<CfxReply>, String>,
    },
}

/// What a CFX session told the app beyond its points.
#[derive(Debug, Default)]
pub struct CfxLive {
    /// Newest last, each with its sequence number in this run.
    pub messages: VecDeque<(u64, CfxMessage)>,
    next: u64,
    pub total: u64,
    pub with_errors: u64,
    pub with_warnings: u64,
    pub stations: Vec<CfxStation>,
    /// The message shown in the detail; `None` follows the newest.
    pub selected: Option<u64>,
    pub filter: Filter,
    pub paused: bool,
    pub reply: Option<Reply>,
}

impl CfxLive {
    pub fn apply(&mut self, event: CfxEvent) {
        match event {
            CfxEvent::Messages(messages) => {
                for message in messages {
                    self.total += 1;
                    match message.worst() {
                        Some(CfxSeverity::Error) => self.with_errors += 1,
                        Some(CfxSeverity::Warning) => self.with_warnings += 1,
                        _ => {}
                    }
                    if self.paused {
                        continue;
                    }
                    self.messages.push_back((self.next, message));
                    self.next += 1;
                }
                while self.messages.len() > MESSAGES {
                    self.messages.pop_front();
                }
            }
            CfxEvent::Stations(stations) => self.stations = stations,
            CfxEvent::Reply {
                target,
                kind,
                result,
            } => {
                self.reply = Some(Reply::Done {
                    target,
                    kind,
                    result,
                });
            }
        }
    }

    /// The listed messages' positions in [`Self::messages`], oldest first.
    pub fn shown(&self) -> Vec<usize> {
        self.messages
            .iter()
            .enumerate()
            .filter(|(_, (_, message))| match self.filter {
                Filter::All => true,
                Filter::Problems => matches!(
                    message.worst(),
                    Some(CfxSeverity::Error | CfxSeverity::Warning)
                ),
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// The message in the detail: the one picked, else the newest listed.
    pub fn current(&self) -> Option<&(u64, CfxMessage)> {
        match self.selected {
            Some(seq) => self.messages.iter().find(|(number, _)| *number == seq),
            None => self
                .shown()
                .last()
                .and_then(|index| self.messages.get(*index)),
        }
    }

    pub fn clear(&mut self) {
        self.messages.clear();
        self.selected = None;
        self.total = 0;
        self.with_errors = 0;
        self.with_warnings = 0;
    }
}

/// The inspector's request form, shared by every CFX connection.
pub struct CfxPanel {
    pub target: Entity<TextInput>,
    pub uri: Entity<TextInput>,
    pub timeout: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

impl CfxPanel {
    pub fn new(window: &mut Window, cx: &mut Context<AppModel>) -> Self {
        let target = cx.new(|cx| TextInput::new(cx).placeholder("LINE1.SMT.PLACER01").mono());
        let uri = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Where the endpoint said, else this connection")
                .mono()
        });
        let timeout = cx.new(|cx| {
            TextInput::new(cx)
                .text(DEFAULT_TIMEOUT_MS.to_string())
                .placeholder("5000")
                .kind(InputKind::Unsigned)
                .mono()
        });
        // Enter asks the endpoint who it is: what a CFX tool is reached for most.
        let subscriptions = [&target, &uri, &timeout]
            .into_iter()
            .map(|field| {
                cx.subscribe_in(field, window, |model, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Submitted => {
                            if let Some(connection) = model.focused_connection() {
                                model.cfx_request(
                                    connection,
                                    CfxRequestKind::GetEndpointInformation,
                                    cx,
                                );
                            }
                        }
                        InputEvent::Cancelled => window.focus(&model.focus),
                        InputEvent::Changed | InputEvent::Blurred => {}
                    }
                })
            })
            .collect();
        Self {
            target,
            uri,
            timeout,
            _subscriptions: subscriptions,
        }
    }
}

/// The palette's IPC-CFX commands.
pub(super) fn palette_entries(model: &AppModel) -> Vec<Entry> {
    let mut entries = vec![
        Entry {
            title: "New IPC-CFX connection…".into(),
            detail: "Watch an electronics line's CFX messages on an AMQP broker, with validation, stations and OEE".into(),
            icon: Icon::Plus,
            command: Command::NewCfxClient,
        },
        Entry {
            title: "New IPC-CFX line simulator…".into(),
            detail: "Play an SMT line (placer, reflow oven, AOI) as CFX endpoints on this computer".into(),
            icon: Icon::Server,
            command: Command::NewCfxSimulator,
        },
        Entry {
            title: "Start the IPC-CFX demo".into(),
            detail: "A simulated SMT line and a client watching it".into(),
            icon: Icon::Zap,
            command: Command::CfxDemo,
        },
    ];
    if model
        .focused_connection()
        .and_then(|connection| model.workspace.connection(connection))
        .is_some_and(|saved| saved.spec.protocol() == vt_protocol::Protocol::Cfx)
    {
        entries.push(Entry {
            title: "Show the CFX line".into(),
            detail: vt_ui::shortcut("Stations, OEE and every message with its problems  ⌘5").into(),
            icon: Icon::CircuitBoard,
            command: Command::View(PaneView::Device),
        });
    }
    entries
}

impl AppModel {
    /// The editor's CA certificate picker: read the chosen PEM file into the form.
    pub fn choose_cfx_ca(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use certificate".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = std::fs::read_to_string(&path);
            let _ = this.update(cx, |model, cx| {
                let Some(editor) = model.editor_mut() else {
                    return;
                };
                match read {
                    Ok(pem) if pem.contains("-----BEGIN CERTIFICATE-----") => {
                        editor.cfx.ca_file = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        editor.cfx.ca_pem = pem;
                        editor.error = None;
                    }
                    Ok(_) => {
                        editor.error = Some(vt_app_core::forms::FormError {
                            field: vt_app_core::forms::Field::Certificate,
                            message: format!("{} holds no PEM certificate", path.display()),
                        });
                    }
                    Err(error) => {
                        editor.error = Some(vt_app_core::forms::FormError {
                            field: vt_app_core::forms::Field::Certificate,
                            message: format!("Cannot read {}: {error}", path.display()),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The editor's pickers for certificates and keys: read the chosen file into the form. A `.p12` / `.pfx`
    /// bundle is kept whole (base64); PEM files are checked for what they should hold.
    pub fn choose_cfx_file(&mut self, file: CfxFile, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(file.prompt().into()),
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
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let error = |message: String| vt_app_core::forms::FormError {
                    field: file.field(),
                    message,
                };
                let bytes = match read {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        editor.error =
                            Some(error(format!("Cannot read {}: {err}", path.display())));
                        cx.notify();
                        return;
                    }
                };
                let bundle = vt_protocol::is_pkcs12_name(&name);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let fields = &mut editor.cfx;
                let problem = match file {
                    CfxFile::ClientCert | CfxFile::SimCert if bundle => None,
                    CfxFile::ClientCert | CfxFile::SimCert | CfxFile::SimClientCa
                        if !text.contains("-----BEGIN CERTIFICATE-----") =>
                    {
                        Some(if text.contains("PRIVATE KEY-----") {
                            format!("{name} holds a private key, not a certificate")
                        } else {
                            format!(
                                "{name} holds no PEM certificate (or choose a .p12 / .pfx bundle)"
                            )
                        })
                    }
                    CfxFile::ClientKey | CfxFile::SimKey if !text.contains("PRIVATE KEY-----") => {
                        Some(if text.contains("-----BEGIN CERTIFICATE-----") {
                            format!("{name} holds a certificate, not a private key")
                        } else {
                            format!("{name} holds no PEM private key")
                        })
                    }
                    _ => None,
                };
                if let Some(message) = problem {
                    editor.error = Some(error(message));
                    cx.notify();
                    return;
                }
                match file {
                    CfxFile::ClientCert => {
                        fields.client_cert_file = name.clone();
                        if bundle {
                            fields.client_pkcs12 = vt_engine::cfx_tls::encode_bundle(&bytes);
                            fields.client_cert_pem.clear();
                            fields.client_key_file.clear();
                            fields.client_key_pem.clear();
                        } else {
                            fields.client_cert_pem = text;
                            fields.client_pkcs12.clear();
                            // A PEM file may hold the key too.
                            if fields.client_key_pem.is_empty()
                                && fields.client_cert_pem.contains("PRIVATE KEY-----")
                            {
                                fields.client_key_file = name;
                                fields.client_key_pem = fields.client_cert_pem.clone();
                            }
                        }
                    }
                    CfxFile::ClientKey => {
                        fields.client_key_file = name;
                        fields.client_key_pem = text;
                    }
                    CfxFile::SimCert => {
                        fields.sim_cert_file = name.clone();
                        if bundle {
                            fields.sim_pkcs12 = vt_engine::cfx_tls::encode_bundle(&bytes);
                            fields.sim_cert_pem.clear();
                            fields.sim_key_file.clear();
                            fields.sim_key_pem.clear();
                        } else {
                            fields.sim_cert_pem = text;
                            fields.sim_pkcs12.clear();
                            if fields.sim_key_pem.is_empty()
                                && fields.sim_cert_pem.contains("PRIVATE KEY-----")
                            {
                                fields.sim_key_file = name;
                                fields.sim_key_pem = fields.sim_cert_pem.clone();
                            }
                        }
                    }
                    CfxFile::SimKey => {
                        fields.sim_key_file = name;
                        fields.sim_key_pem = text;
                    }
                    CfxFile::SimClientCa => {
                        fields.sim_client_ca_file = name;
                        fields.sim_client_ca_pem = text;
                    }
                }
                editor.error = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// The simulator editor's TLS switch: a CA of its own is made the first time.
    pub fn toggle_cfx_simulator_tls(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor_mut() else {
            return;
        };
        editor.cfx.sim_tls = !editor.cfx.sim_tls;
        if editor.cfx.sim_tls
            && (editor.cfx.sim_ca_pem.is_empty() || editor.cfx.sim_ca_key.is_empty())
        {
            let name = editor.name.read(cx).value().to_owned();
            match vt_engine::cfx_tls::new_ca(&name) {
                Ok((pem, key)) => {
                    editor.cfx.sim_ca_pem = pem;
                    editor.cfx.sim_ca_key = key;
                }
                Err(message) => {
                    editor.cfx.sim_tls = false;
                    editor.error = Some(vt_app_core::forms::FormError {
                        field: vt_app_core::forms::Field::Certificate,
                        message,
                    });
                }
            }
        }
        cx.notify();
    }

    /// A new CA for the simulator: clients that trusted the old one must trust the new one.
    pub fn regenerate_cfx_simulator_ca(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor_mut() else {
            return;
        };
        let name = editor.name.read(cx).value().to_owned();
        match vt_engine::cfx_tls::new_ca(&name) {
            Ok((pem, key)) => {
                editor.cfx.sim_ca_pem = pem;
                editor.cfx.sim_ca_key = key;
                editor.error = None;
            }
            Err(message) => {
                editor.error = Some(vt_app_core::forms::FormError {
                    field: vt_app_core::forms::Field::Certificate,
                    message,
                });
            }
        }
        cx.notify();
    }

    /// Simulators in this workspace that listen with TLS from their own CA: what a client can trust in one
    /// click. Their name, id and CA fingerprint.
    pub fn cfx_tls_simulators(&self) -> Vec<(String, ConnectionId, String)> {
        self.workspace
            .connections
            .iter()
            .filter_map(|saved| match &saved.spec {
                SessionSpec::CfxSimulator(simulator)
                    if simulator.tls && !simulator.ca_pem.is_empty() =>
                {
                    Some((
                        saved.name.clone(),
                        saved.id,
                        vt_engine::cfx_tls::fingerprint(&simulator.ca_pem),
                    ))
                }
                _ => None,
            })
            .collect()
    }

    /// Trust a simulator of this workspace: its CA becomes the client's CA certificate, so its certificate is
    /// checked properly rather than accepted blindly.
    pub fn trust_cfx_simulator(&mut self, simulator: ConnectionId, cx: &mut Context<Self>) {
        let Some((name, ca_pem)) = self
            .workspace
            .connections
            .iter()
            .find_map(|saved| match &saved.spec {
                SessionSpec::CfxSimulator(spec) if saved.id == simulator => {
                    Some((saved.name.clone(), spec.ca_pem.clone()))
                }
                _ => None,
            })
        else {
            return;
        };
        let Some(editor) = self.editor_mut() else {
            return;
        };
        editor.cfx.ca_pem = ca_pem;
        editor.cfx.ca_file = format!("{name} (simulator's CA)");
        editor.cfx.accept_invalid_certs = false;
        editor.error = None;
        cx.notify();
    }

    /// Save the simulator's CA certificate (from its editor) to a file, for another program to trust.
    pub fn save_cfx_simulator_ca(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor_mut() else {
            return;
        };
        let pem = editor.cfx.sim_ca_pem.clone();
        if pem.is_empty() {
            return;
        }
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let directory = home
            .as_ref()
            .map(|home| home.join("Documents"))
            .filter(|documents| documents.is_dir())
            .or(home)
            .unwrap_or_else(std::env::temp_dir);
        let path = cx.prompt_for_new_path(&directory, Some("cfx-simulator-ca.pem"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = path.await else {
                return;
            };
            let written = std::fs::write(&path, pem);
            let _ = this.update(cx, |model, cx| match written {
                Ok(()) => model.show_toast(
                    format!("Saved the simulator's CA certificate to {}", path.display()),
                    false,
                    cx,
                ),
                Err(err) => {
                    model.show_toast(format!("Cannot write {}: {err}", path.display()), true, cx)
                }
            });
        })
        .detach();
    }

    /// After a new CFX simulator is saved: a client watching it, side by side, on its line view.
    pub(super) fn add_cfx_client(
        &mut self,
        name: &str,
        simulator: &CfxSimulatorSpec,
        cx: &mut Context<Self>,
    ) {
        let client = self.workspace.add_connection(
            format!("{name} client"),
            SessionSpec::CfxClient(Box::new(cfx_client_of(simulator, name))),
        );
        self.workspace
            .split(client, Axis::Horizontal, PaneView::Device);
        self.connect(client, cx);
    }

    /// A simulated SMT line and a client watching it, side by side: the client on its line view. `encrypted`:
    /// the simulator listens with TLS from its own CA and requires client certificates, and the client trusts
    /// that CA and signs in with a certificate from it.
    pub fn start_cfx_demo(
        &mut self,
        encrypted: bool,
        cx: &mut Context<Self>,
    ) -> Option<(ConnectionId, ConnectionId)> {
        if !self.pro_allows(super::licence::Upsell::Demo, cx) {
            return None;
        }
        let Some(port) = self.free_cnc_port(DEMO_PORTS, |spec| match spec {
            SessionSpec::CfxSimulator(simulator) => Some(simulator.port),
            _ => None,
        }) else {
            self.show_toast(
                "No free port between 5673 and 5772 for the simulator",
                true,
                cx,
            );
            return None;
        };
        let mut spec = CfxSimulatorSpec {
            port,
            ..CfxSimulatorSpec::default()
        };
        if encrypted {
            match vt_engine::cfx_tls::new_ca("SMT line simulator") {
                Ok((ca_pem, ca_key)) => {
                    spec.tls = true;
                    spec.ca_pem = ca_pem;
                    spec.ca_key = ca_key;
                    spec.require_client_cert = true;
                }
                Err(message) => {
                    self.show_toast(message, true, cx);
                    return None;
                }
            }
        }
        let (simulator_name, client_name) = if encrypted {
            ("SMT line simulator (CFX, TLS)", "SMT line 1 (CFX, TLS)")
        } else {
            ("SMT line simulator (CFX)", "SMT line 1 (CFX)")
        };
        let simulator = self.workspace.add_connection(
            simulator_name,
            SessionSpec::CfxSimulator(Box::new(spec.clone())),
        );
        let client = self.workspace.add_connection(
            client_name,
            SessionSpec::CfxClient(Box::new(cfx_client_of(&spec, "SMT line 1"))),
        );
        self.show_side_by_side(client, simulator, cx);
        if let Some(pane) = self
            .workspace
            .panes
            .iter_mut()
            .find(|pane| pane.connection == client)
        {
            pane.view = PaneView::Device;
        }
        Some((client, simulator))
    }

    /// Send a request from the inspector to the endpoint named in its form (or the station picked).
    pub fn cfx_request(
        &mut self,
        connection: ConnectionId,
        kind: CfxRequestKind,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.live.get(&connection).and_then(|live| live.session) else {
            self.show_toast("Connect first to send requests", true, cx);
            return;
        };
        let target = self.cfx.target.read(cx).value().trim().to_owned();
        let target = if target.is_empty() {
            match self
                .live
                .get(&connection)
                .and_then(|live| live.cfx.stations.first())
            {
                Some(station) => station.handle.clone(),
                None => {
                    self.show_toast("Name the endpoint to ask (its CFX handle)", true, cx);
                    return;
                }
            }
        } else {
            target
        };
        let uri = self.cfx.uri.read(cx).value().trim().to_owned();
        let timeout_ms = self
            .cfx
            .timeout
            .read(cx)
            .value()
            .trim()
            .parse()
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(100, 60_000);
        if let Some(live) = self.live.get_mut(&connection) {
            live.cfx.reply = Some(Reply::Waiting {
                target: target.clone(),
                kind,
            });
        }
        self.engine.send(EngineCommand::Cfx {
            session,
            request: CfxRequest::Request {
                uri,
                target,
                kind,
                timeout_ms,
            },
        });
        cx.notify();
    }

    /// A simulator's "Send a broken message": what validation reports, shown on demand.
    pub fn cfx_send_broken(&mut self, simulator: ConnectionId, point: u32, cx: &mut Context<Self>) {
        if let Some(session) = self.live.get(&simulator).and_then(|live| live.session) {
            self.engine.send(EngineCommand::Write {
                session,
                point,
                value: 1.0,
            });
        }
        cx.notify();
    }

    /// Pick a station: it becomes the request's target.
    pub fn cfx_pick_station(&mut self, handle: &str, window: &mut Window, cx: &mut Context<Self>) {
        let handle = handle.to_owned();
        let _ = window;
        self.cfx
            .target
            .update(cx, |input, cx| input.set_text(handle, cx));
        cx.notify();
    }

    pub fn cfx_select(
        &mut self,
        connection: ConnectionId,
        seq: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if let Some(live) = self.live.get_mut(&connection) {
            live.cfx.selected = seq;
        }
        cx.notify();
    }

    pub fn cfx_filter(&mut self, connection: ConnectionId, filter: Filter, cx: &mut Context<Self>) {
        if let Some(live) = self.live.get_mut(&connection) {
            live.cfx.filter = filter;
        }
        cx.notify();
    }

    pub fn cfx_toggle_pause(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if let Some(live) = self.live.get_mut(&connection) {
            live.cfx.paused = !live.cfx.paused;
        }
        cx.notify();
    }

    pub fn cfx_clear(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if let Some(live) = self.live.get_mut(&connection) {
            live.cfx.clear();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vt_protocol::{CfxIssue, Direction};

    fn message(name: &str, severity: Option<CfxSeverity>) -> CfxMessage {
        CfxMessage {
            at_ms: 0,
            direction: Direction::Rx,
            address: "cfx".into(),
            name: name.into(),
            source: "LINE1.SMT.AOI01".into(),
            target: String::new(),
            request_id: String::new(),
            unique_id: String::new(),
            time_stamp: String::new(),
            subject: String::new(),
            encoding: String::new(),
            bytes: 0,
            json: "{}".into(),
            issues: severity
                .map(|severity| CfxIssue {
                    severity,
                    path: "MessageBody".into(),
                    message: "x".into(),
                })
                .into_iter()
                .collect(),
            valid: severity != Some(CfxSeverity::Error),
        }
    }

    #[test]
    fn the_stream_counts_filters_follows_and_keeps_a_bounded_list() {
        let mut live = CfxLive::default();
        live.apply(CfxEvent::Messages(vec![
            message("CFX.Production.WorkStarted", None),
            message(
                "CFX.ResourcePerformance.StationStateChanged",
                Some(CfxSeverity::Error),
            ),
            message("CFX.Production.WorkCompleted", Some(CfxSeverity::Note)),
            message("CFX.Heartbeat", Some(CfxSeverity::Warning)),
        ]));
        assert_eq!(
            (live.total, live.with_errors, live.with_warnings),
            (4, 1, 1)
        );
        assert_eq!(live.shown().len(), 4);
        assert_eq!(
            live.current().map(|(_, m)| m.short_name()),
            Some("Heartbeat"),
            "follows the newest"
        );
        live.filter = Filter::Problems;
        assert_eq!(live.shown(), vec![1, 3]);
        live.selected = Some(1);
        assert_eq!(
            live.current().map(|(_, m)| m.short_name()),
            Some("StationStateChanged")
        );
        live.paused = true;
        live.apply(CfxEvent::Messages(vec![message("CFX.Heartbeat", None)]));
        assert_eq!(
            (live.messages.len(), live.total),
            (4, 5),
            "paused: counted, not listed"
        );
        live.paused = false;
        live.apply(CfxEvent::Messages(
            (0..MESSAGES)
                .map(|_| message("CFX.Heartbeat", None))
                .collect(),
        ));
        assert_eq!(live.messages.len(), MESSAGES);
        live.clear();
        assert!(live.messages.is_empty() && live.total == 0);
    }
}
