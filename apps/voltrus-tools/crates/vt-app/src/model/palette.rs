//! The command palette (⌘K), the new-tab picker (⌘T, the tab strip's "+":
//! saved connections to open and new ones to start) and the theme picker,
//! which are the palette listing fewer entries.

use gpui::{
    AppContext as _, Context, Entity, SharedString, Subscription, UniformListScrollHandle, Window,
};
use vt_app_core::{ConnectionId, PaneView, search};
use vt_protocol::Role;
use vt_ui::Icon;
use vt_ui::text_input::{InputEvent, TextInput};

use super::AppModel;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Open(ConnectionId),
    Toggle(ConnectionId),
    Edit(ConnectionId),
    NewMaster,
    NewSlave,
    QuickStart,
    NewMqttClient,
    NewMqttBroker,
    MqttDemo,
    SplitRight,
    SplitDown,
    ClosePane,
    ToggleSidebar,
    ToggleInspector,
    View(PaneView),
    ChooseTheme,
    Theme(String),
    NewBacnetClient,
    NewBacnetDevice,
    BacnetDemo,
    NewOpcuaClient,
    NewOpcuaServer,
    OpcuaDemo,
    NewDnp3Master,
    NewDnp3Outstation,
    Dnp3Demo,
    /// A DNP3 station command for a connection's session.
    Dnp3(ConnectionId, vt_protocol::Dnp3Action),
    NewEnipClient,
    NewEnipAdapter,
    EnipDemo,
    NewSerialMonitor,
    NewSerialDevice,
    SerialDemo,
    /// Send a serial connection's macro, by index.
    SerialMacro(ConnectionId, usize),
    NewS7Client,
    NewS7Server,
    S7Demo,
    /// Read an S7 client's CPU identity, mode, diagnostics and blocks again.
    ReadS7Plc(ConnectionId),
    NewMtconnectClient,
    NewMtconnectAgent,
    MtconnectDemo,
    NewFocasClient,
    NewFocasSimulator,
    FocasDemo,
    NewSecsGemClient,
    NewSecsGemSimulator,
    SecsGemDemo,
    NewCanClient,
    NewCanSimulator,
    CanDemo,
    NewCfxClient,
    NewCfxSimulator,
    CfxDemo,
    NewNatsClient,
    NewNatsServer,
    NatsDemo,
    /// Send the inspector's NATS request from the focused client.
    NatsRequest,
    /// Show the focused NATS client's JetStream streams.
    NatsJetStream,
    NewBleClient,
    BleDemo,
    NewHistorianClient,
    HistorianDemo,
    /// The About sheet: the app menu's first item on macOS.
    About,
    /// "Report a problem or suggest something…": an email to support.
    ReportProblem,
    /// Voltrus Tools Pro (sold builds): the app menu's "Voltrus Tools Pro…".
    ShowPro,
    /// Quit: ⌘Q and the app menu on macOS.
    Quit,
    /// Settings (⌘,).
    Settings,
    /// The community forum, in the browser.
    OpenForum,
    /// The new-tab picker (⌘T).
    NewTab,
    /// AI register mapping: the focused Modbus connection's editor on the
    /// register map, or a new Modbus connection's.
    FindRegisterMap,
    /// The register library: a new Modbus connection from a checked map.
    RegisterLibrary,
    /// Pin a point to the watch list, or take it off.
    Watch(ConnectionId, u32),
    /// Show or hide the watch list.
    ToggleWatchList,
    /// "Try demo": the demo line and its watch list, free.
    TryDemo,
    /// The demo with the person's register-page point list as its PLC.
    TryDemoWithPoints,
    /// Turn the demo's scripted fault (the MQTT gateway going quiet) on or
    /// off.
    DemoFault(bool),
    /// End the scripted fault: the demo's gateway publishes again.
    RestoreGateway,
    /// Save the watch list or a session's capture as CSV or an HTML report.
    Export(super::report::Source, super::report::Format),
    /// The network scan sheet.
    ScanNetwork,
    /// Export the focused OPC UA client's address-space inventory.
    ExportOpcuaInventory(ConnectionId),
    /// Open an OPC UA inventory file in the offline viewer.
    OpenOpcuaInventory,
    /// Read a drawing's PLC I/O list (EPLAN, AutoCAD Electrical, QElectroTech ...).
    OpenDrawings,
    /// The drawing I/O list sheet again, on the last drawing.
    ShowDrawings,
    /// Licence-key builds: the Pro sheet with the licence key field open and focused.
    EnterLicenceKey,
    /// Sold builds, signed out: Settings with the account row, and sign in.
    SignIn,
    /// The sign-in sheet hasn't answered: finish signing in in the browser.
    SignInInBrowser,
    /// Signed in: Settings with the account row, and sign out.
    SignOut,
    /// Signed in: Settings with the account row, and open the console's
    /// account deletion page (App Review 5.1.1(v)).
    DeleteAccount,
}

/// What a command needs from the licence, for its Pro badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// A new connection of this protocol in this role.
    Session(vt_protocol::Protocol, Role),
    /// A demo plant.
    Demo,
    /// The network scan.
    Scan,
}

impl Command {
    /// What running this command needs, when that can be Pro.
    pub fn needs(&self) -> Option<Needs> {
        use vt_protocol::Protocol as P;
        use vt_protocol::Role::{Client, Simulator};
        Some(match self {
            Self::NewMaster => Needs::Session(P::Modbus, Client),
            Self::NewSlave => Needs::Session(P::Modbus, Simulator),
            Self::NewMqttClient => Needs::Session(P::Mqtt, Client),
            Self::NewMqttBroker => Needs::Session(P::Mqtt, Simulator),
            Self::NewBacnetClient => Needs::Session(P::Bacnet, Client),
            Self::NewBacnetDevice => Needs::Session(P::Bacnet, Simulator),
            Self::NewOpcuaClient => Needs::Session(P::Opcua, Client),
            Self::NewOpcuaServer => Needs::Session(P::Opcua, Simulator),
            Self::NewDnp3Master => Needs::Session(P::Dnp3, Client),
            Self::NewDnp3Outstation => Needs::Session(P::Dnp3, Simulator),
            Self::NewEnipClient => Needs::Session(P::Enip, Client),
            Self::NewEnipAdapter => Needs::Session(P::Enip, Simulator),
            Self::NewSerialMonitor => Needs::Session(P::Serial, Client),
            Self::NewSerialDevice => Needs::Session(P::Serial, Simulator),
            Self::NewS7Client => Needs::Session(P::S7, Client),
            Self::NewS7Server => Needs::Session(P::S7, Simulator),
            Self::NewMtconnectClient => Needs::Session(P::Mtconnect, Client),
            Self::NewMtconnectAgent => Needs::Session(P::Mtconnect, Simulator),
            Self::NewFocasClient => Needs::Session(P::Focas, Client),
            Self::NewFocasSimulator => Needs::Session(P::Focas, Simulator),
            Self::NewSecsGemClient => Needs::Session(P::SecsGem, Client),
            Self::NewSecsGemSimulator => Needs::Session(P::SecsGem, Simulator),
            Self::NewCanClient => Needs::Session(P::Can, Client),
            Self::NewCanSimulator => Needs::Session(P::Can, Simulator),
            Self::NewCfxClient => Needs::Session(P::Cfx, Client),
            Self::NewCfxSimulator => Needs::Session(P::Cfx, Simulator),
            Self::NewNatsClient => Needs::Session(P::Nats, Client),
            Self::NewNatsServer => Needs::Session(P::Nats, Simulator),
            Self::NewBleClient => Needs::Session(P::Ble, Client),
            Self::NewHistorianClient => Needs::Session(P::Historian, Client),
            Self::QuickStart
            | Self::MqttDemo
            | Self::BacnetDemo
            | Self::OpcuaDemo
            | Self::Dnp3Demo
            | Self::EnipDemo
            | Self::SerialDemo
            | Self::S7Demo
            | Self::MtconnectDemo
            | Self::FocasDemo
            | Self::SecsGemDemo
            | Self::CanDemo
            | Self::CfxDemo
            | Self::NatsDemo
            | Self::BleDemo => Needs::Demo,
            Self::ScanNetwork => Needs::Scan,
            _ => return None,
        })
    }
}

pub struct Entry {
    pub title: SharedString,
    pub detail: SharedString,
    pub icon: Icon,
    pub command: Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Commands,
    /// A new tab: saved connections to open, new connections, simulators
    /// and demos to start.
    Open,
    Themes,
}

pub struct Palette {
    pub mode: Mode,
    pub input: Entity<TextInput>,
    pub selected: usize,
    /// Theme to restore when the theme picker is dismissed.
    pub original_theme: Option<String>,
    pub scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl Palette {
    pub fn new(
        mode: Mode,
        original_theme: Option<String>,
        window: &mut Window,
        cx: &mut Context<AppModel>,
    ) -> Self {
        let placeholder = match mode {
            Mode::Commands => "Search connections and commands…",
            Mode::Open => "Open a connection, or start a new one…",
            Mode::Themes => "Search themes…",
        };
        let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder).bare());
        let subscription = cx.subscribe_in(
            &input,
            window,
            |model, _, event: &InputEvent, window, cx| match event {
                InputEvent::Changed => {
                    if let Some(palette) = model.palette_mut() {
                        palette.selected = 0;
                    }
                    model.preview_selected_theme(cx);
                    cx.notify();
                }
                InputEvent::Submitted => model.confirm_palette(window, cx),
                InputEvent::Cancelled => model.close_overlay(window, cx),
                InputEvent::Blurred => {}
            },
        );
        input.update(cx, |input, _| input.focus(window));
        Self {
            mode,
            input,
            selected: 0,
            original_theme,
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        }
    }

    pub fn query(&self, cx: &gpui::App) -> String {
        self.input.read(cx).value().to_owned()
    }
}

/// Palette entries matching `query`, best first.
pub fn entries(model: &AppModel, mode: Mode, query: &str) -> Vec<Entry> {
    let mut entries = match mode {
        Mode::Commands => commands(model),
        Mode::Open => commands(model)
            .into_iter()
            .filter(|entry| opens_a_tab(&entry.command))
            .collect(),
        Mode::Themes => model
            .catalog
            .names()
            .map(|name| Entry {
                title: name.to_owned().into(),
                detail: SharedString::default(),
                icon: Icon::Palette,
                command: Command::Theme(name.to_owned()),
            })
            .collect(),
    };
    if query.trim().is_empty() {
        // Grouped by section, in the order they were listed within one.
        entries.sort_by_key(|entry| section(&entry.command) as u8);
        return entries;
    }
    let mut scored: Vec<(i32, Entry)> = entries
        .drain(..)
        .filter_map(|entry| score_entry(&entry, query).map(|score| (score, entry)))
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().map(|(_, entry)| entry).collect()
}

/// How well `query` matches an entry: its title counts most, then its
/// keywords, then its description.
fn score_entry(entry: &Entry, query: &str) -> Option<i32> {
    search::score_fields(
        query,
        &[
            (&entry.title, 3),
            (keywords(&entry.command), 2),
            (&entry.detail, 1),
        ],
    )
}

/// Words a command is also found by, beyond its title and description.
pub fn keywords(command: &Command) -> &'static str {
    match command {
        Command::FindRegisterMap => {
            "ai assistant map mapping register registers datasheet manual modbus lookup"
        }
        Command::RegisterLibrary => {
            "register map library device preset template modbus meter drive vfd inverter \
             checked manufacturer model"
        }
        Command::ScanNetwork => {
            "scan network subnet discover find devices ip range plc lan sweep modbus s7 opc ua mqtt \
             ethernet/ip bacnet"
        }
        Command::Settings => "settings preferences options appearance privacy ping data folder",
        Command::NewTab => "tab open connection",
        Command::ChooseTheme => "appearance colours colors dark light",
        Command::About => "version licence license",
        Command::ReportProblem => "feedback bug support help",
        Command::OpenForum => "forum community help ask questions",
        Command::Quit => "exit close",
        Command::TryDemo | Command::TryDemoWithPoints => {
            "try demo tour sample simulator start getting started point list csv register page"
        }
        Command::Export(..) => "export save report csv html pdf print capture diagnostic",
        Command::EnterLicenceKey => "licence license key activate serial unlock pro register code",
        Command::SignIn => "sign in log in login account voltrus console apple google",
        Command::SignInInBrowser => "sign in log in login browser account",
        Command::SignOut => "sign out log out logout account",
        Command::DeleteAccount => "delete remove close account erase data privacy gdpr",
        Command::OpenDrawings | Command::ShowDrawings => {
            "drawing drawings electrical schematic eplan autocad electrical acade qelectrotech qet \
             automationml aml dwg dxf sdf i/o list io assignment tag table plc tags siemens compare \
             drift diff terminal sheet wiring"
        }
        Command::ExportOpcuaInventory(_) | Command::OpenOpcuaInventory => {
            "opc ua opcua inventory address space nodes export csv json browse path nsu namespace \
             offline tag list"
        }
        Command::DemoFault(_) | Command::RestoreGateway => {
            "demo scripted fault gateway mqtt stale quiet stop restore resume off on"
        }
        Command::Watch(..) | Command::ToggleWatchList => {
            "watch list pin monitor stale compare side by side"
        }
        _ => "",
    }
}

/// What the new-tab picker lists: saved connections to open and whatever
/// starts a new one.
pub fn opens_a_tab(command: &Command) -> bool {
    matches!(command, Command::Open(_)) || section(command) == Section::New
}

/// The group an entry is listed under while the query is empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Connections,
    Actions,
    New,
    View,
    Themes,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Section::Connections => "Connections",
            Section::Actions => "Actions",
            Section::New => "New",
            Section::View => "View",
            Section::Themes => "Themes",
        }
    }
}

pub fn section(command: &Command) -> Section {
    use Command::*;
    match command {
        Open(_) | Toggle(_) | Edit(_) => Section::Connections,
        Dnp3(..)
        | SerialMacro(..)
        | ReadS7Plc(_)
        | NatsRequest
        | NatsJetStream
        | Watch(..)
        | Export(..)
        | DemoFault(_)
        | RestoreGateway
        | ExportOpcuaInventory(_)
        | OpenOpcuaInventory
        | OpenDrawings
        | ShowDrawings => Section::Actions,
        SplitRight | SplitDown | ClosePane | ToggleSidebar | ToggleInspector | ToggleWatchList
        | View(_) | ChooseTheme | About | ReportProblem | ShowPro | EnterLicenceKey | Quit
        | Settings | NewTab | OpenForum | SignIn | SignInInBrowser | SignOut | DeleteAccount => {
            Section::View
        }
        Theme(_) => Section::Themes,
        NewMaster | NewSlave | QuickStart | NewMqttClient | NewMqttBroker | MqttDemo
        | NewBacnetClient | NewBacnetDevice | BacnetDemo | NewOpcuaClient | NewOpcuaServer
        | OpcuaDemo | NewDnp3Master | NewDnp3Outstation | Dnp3Demo | NewEnipClient
        | NewEnipAdapter | EnipDemo | NewSerialMonitor | NewSerialDevice | SerialDemo
        | NewS7Client | NewS7Server | S7Demo | NewMtconnectClient | NewMtconnectAgent
        | MtconnectDemo | NewFocasClient | NewFocasSimulator | FocasDemo | NewSecsGemClient
        | NewSecsGemSimulator | SecsGemDemo | NewCanClient | NewCanSimulator | CanDemo
        | NewCfxClient | NewCfxSimulator | CfxDemo | NewNatsClient | NewNatsServer | NatsDemo
        | NewBleClient | BleDemo | NewHistorianClient | HistorianDemo | FindRegisterMap
        | RegisterLibrary | TryDemo | TryDemoWithPoints | ScanNetwork => Section::New,
    }
}

/// One line of the palette list: a section label or an entry (by index into
/// [`entries`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Header(Section),
    Entry(usize),
}

/// The list's lines: section labels between groups while browsing (empty
/// query, commands), plain ranked entries while searching.
pub fn rows(entries: &[Entry], mode: Mode, query: &str) -> Vec<Row> {
    let grouped = mode != Mode::Themes && query.trim().is_empty();
    let mut rows = Vec::with_capacity(entries.len() + 6);
    let mut current = None;
    for (index, entry) in entries.iter().enumerate() {
        let here = section(&entry.command);
        if grouped && current != Some(here) {
            rows.push(Row::Header(here));
            current = Some(here);
        }
        rows.push(Row::Entry(index));
    }
    rows
}

/// The row showing entry `index`, for scrolling it into view.
pub fn row_of(rows: &[Row], index: usize) -> usize {
    rows.iter()
        .position(|row| *row == Row::Entry(index))
        .unwrap_or(index)
}

fn commands(model: &AppModel) -> Vec<Entry> {
    let mut entries = Vec::new();
    for connection in &model.workspace.connections {
        let running = model
            .live
            .get(&connection.id)
            .is_some_and(|live| live.state.is_running());
        let simulator = connection.spec.role() == Role::Simulator;
        entries.push(Entry {
            title: connection.name.clone().into(),
            detail: format!("Open · {}", connection.spec.endpoint()).into(),
            icon: if simulator { Icon::Server } else { Icon::Cpu },
            command: Command::Open(connection.id),
        });
        entries.push(Entry {
            title: format!(
                "{} {}",
                match (running, simulator) {
                    (true, true) => "Stop",
                    (true, false) => "Disconnect",
                    (false, true) => "Start",
                    (false, false) => "Connect",
                },
                connection.name
            )
            .into(),
            detail: connection.spec.endpoint().into(),
            icon: if running { Icon::Unplug } else { Icon::Play },
            command: Command::Toggle(connection.id),
        });
        entries.push(Entry {
            title: format!("Edit {}", connection.name).into(),
            detail: "Connection settings".into(),
            icon: Icon::Pencil,
            command: Command::Edit(connection.id),
        });
    }
    entries.push(Entry {
        title: "Try the demo".into(),
        detail: "A small line on this computer: Modbus, OPC UA, MQTT and S7 simulators, \
                 their clients and a watch list"
            .into(),
        icon: Icon::Zap,
        command: Command::TryDemo,
    });
    entries.push(Entry {
        title: "Try the demo with your point list…".into(),
        detail: "A register page's modbus-point-list.csv simulated as the demo's PLC".into(),
        icon: Icon::Zap,
        command: Command::TryDemoWithPoints,
    });
    let fixed = [
        (
            "New Modbus connection…",
            "Poll a device over TCP or RTU",
            Icon::Plus,
            Command::NewMaster,
        ),
        (
            "New Modbus simulator…",
            "Serve a device template on this computer",
            Icon::Server,
            Command::NewSlave,
        ),
        (
            "Start the demo plant",
            "A simulated inverter and a client polling it",
            Icon::Zap,
            Command::QuickStart,
        ),
        (
            "New MQTT connection…",
            "Subscribe to a broker's topics and publish to it",
            Icon::Plus,
            Command::NewMqttClient,
        ),
        (
            "New MQTT broker simulator…",
            "A broker on this computer publishing a device template",
            Icon::Server,
            Command::NewMqttBroker,
        ),
        (
            "Start the MQTT demo plant",
            "An inverter on a simulated broker and a client subscribed to it",
            Icon::Zap,
            Command::MqttDemo,
        ),
        (
            "New BACnet connection…",
            "Discover a device with Who-Is, read its objects, command them",
            Icon::Plus,
            Command::NewBacnetClient,
        ),
        (
            "New BACnet device simulator…",
            "Play an air handler, chiller or VAV box on this computer",
            Icon::Server,
            Command::NewBacnetDevice,
        ),
        (
            "Start the BACnet demo",
            "A simulated air handler and a client subscribed to it",
            Icon::Zap,
            Command::BacnetDemo,
        ),
        (
            "New OPC UA connection…",
            "Sign in to a server, browse its address space, monitor and write",
            Icon::Plus,
            Command::NewOpcuaClient,
        ),
        (
            "New OPC UA server simulator…",
            "Serve a process plant's address space on this computer",
            Icon::Server,
            Command::NewOpcuaServer,
        ),
        (
            "Start the OPC UA demo",
            "A simulated process plant and a client browsing it",
            Icon::Zap,
            Command::OpcuaDemo,
        ),
        (
            "New DNP3 connection…",
            "Poll an outstation: integrity and class polls, controls, time sync",
            Icon::Plus,
            Command::NewDnp3Master,
        ),
        (
            "New DNP3 outstation simulator…",
            "Play a feeder, transformer bay or solar plant on this computer",
            Icon::Server,
            Command::NewDnp3Outstation,
        ),
        (
            "Start the DNP3 demo",
            "A simulated distribution feeder and a master polling it",
            Icon::Zap,
            Command::Dnp3Demo,
        ),
        (
            "New EtherNet/IP connection…",
            "Find a device with ListIdentity, read Logix tags and assemblies, send CIP messages",
            Icon::Plus,
            Command::NewEnipClient,
        ),
        (
            "New EtherNet/IP adapter simulator…",
            "Play a motor drive, tank farm or packaging line on this computer",
            Icon::Server,
            Command::NewEnipAdapter,
        ),
        (
            "Start the EtherNet/IP demo",
            "A simulated motor drive and a client reading its tags",
            Icon::Zap,
            Command::EnipDemo,
        ),
        (
            "Split right",
            "Show another connection beside this one",
            Icon::Columns,
            Command::SplitRight,
        ),
        (
            "Split down",
            "Show another connection below this one",
            Icon::Rows,
            Command::SplitDown,
        ),
        ("Close pane", "", Icon::X, Command::ClosePane),
        (
            "Toggle sidebar",
            "",
            Icon::PanelLeft,
            Command::ToggleSidebar,
        ),
        (
            "Toggle inspector",
            "",
            Icon::PanelRight,
            Command::ToggleInspector,
        ),
        (
            "Show points",
            "",
            Icon::Table,
            Command::View(PaneView::Points),
        ),
        (
            "Show trend",
            "",
            Icon::ChartLine,
            Command::View(PaneView::Trend),
        ),
        (
            "Show traffic",
            "",
            Icon::ArrowUpDown,
            Command::View(PaneView::Traffic),
        ),
        (
            "Show log",
            "",
            Icon::ScrollText,
            Command::View(PaneView::Log),
        ),
        (
            "Choose theme…",
            "Colour schemes, previewed live",
            Icon::Palette,
            Command::ChooseTheme,
        ),
        (
            "New serial connection…",
            "Open a port: terminal, sends, macros, logging, lines into trends",
            Icon::Plus,
            Command::NewSerialMonitor,
        ),
        (
            "New serial device simulator…",
            "An instrument printing its values on a virtual port",
            Icon::Server,
            Command::NewSerialDevice,
        ),
        (
            "Start the serial demo",
            "A water analyser on a virtual port and a monitor trending its lines",
            Icon::Zap,
            Command::SerialDemo,
        ),
        (
            "New NATS connection…",
            "Subscribe to subjects, publish, request and browse JetStream",
            Icon::Plus,
            Command::NewNatsClient,
        ),
        (
            "New NATS server simulator…",
            "A NATS server with JetStream on this computer publishing a device",
            Icon::Server,
            Command::NewNatsServer,
        ),
        (
            "Start the NATS demo",
            "An inverter on a simulated NATS server and a client subscribed to it",
            Icon::Zap,
            Command::NatsDemo,
        ),
        (
            "Send NATS request",
            "The inspector's subject and payload, from the focused connection",
            Icon::Send,
            Command::NatsRequest,
        ),
        (
            "Browse JetStream",
            "Streams, consumers and stored messages of the focused connection",
            Icon::Database,
            Command::NatsJetStream,
        ),
        (
            "New Bluetooth LE connection…",
            "Scan for a peripheral, browse its GATT services, read, write and subscribe",
            Icon::Bluetooth,
            Command::NewBleClient,
        ),
        (
            "Start the Bluetooth LE demo",
            "A simulated heart rate monitor and environment sensor",
            Icon::Zap,
            Command::BleDemo,
        ),
    ];
    entries.extend(
        fixed
            .into_iter()
            .map(|(title, detail, icon, command)| Entry {
                title: title.into(),
                detail: detail.into(),
                icon,
                command,
            }),
    );
    {
        entries.push(Entry {
            title: "New historian connection…".into(),
            detail: "Read tag history from Ignition or TimescaleDB / PostgreSQL tables".into(),
            icon: Icon::Plus,
            command: Command::NewHistorianClient,
        });
        entries.push(Entry {
            title: "Start the historian demo".into(),
            detail: "A built-in historian with 30 days of a pump, a tank and a motor".into(),
            icon: Icon::Zap,
            command: Command::HistorianDemo,
        });
    }
    entries.extend(app_menu_entries());
    entries.push(Entry {
        title: "Community forum…".into(),
        detail: "Ask and answer questions at forum.voltrus.id".into(),
        icon: Icon::Info,
        command: Command::OpenForum,
    });
    entries.push(Entry {
        title: "Settings…".into(),
        detail: format!(
            "Theme, usage ping, account, data folder · {}",
            vt_ui::shortcut("⌘,")
        )
        .into(),
        icon: Icon::Cog,
        command: Command::Settings,
    });
    entries.push(Entry {
        title: "New tab…".into(),
        detail: format!("Open a connection or start one · {}", vt_ui::shortcut("⌘T")).into(),
        icon: Icon::Plus,
        command: Command::NewTab,
    });
    if let Some(connection) = model.focused_connection().filter(|&connection| {
        model
            .workspace
            .connection(connection)
            .is_some_and(|saved| matches!(saved.spec, vt_protocol::SessionSpec::OpcuaClient(_)))
    }) {
        entries.push(Entry {
            title: "Export OPC UA inventory…".into(),
            detail:
                "Every node of this server to CSV or JSON: ns= and nsu= ids, browse paths, types"
                    .into(),
            icon: Icon::Download,
            command: Command::ExportOpcuaInventory(connection),
        });
    }
    entries.extend(licence_key_entry(
        model.licensing.uses_keys(),
        model.licensing.licence.paid(),
    ));
    entries.extend(account_entries(
        model.licensing.has_account() && model.licensing.licence != vt_store::Licence::Unrestricted,
        model.licensing.user.is_some(),
        model.licensing.offer_browser,
    ));
    if model.drawings.sheet.is_some() {
        entries.push(Entry {
            title: "Show drawing I/O list".into(),
            detail: "The drawing opened last, its points and how they compare with the PLC".into(),
            icon: Icon::Table,
            command: Command::ShowDrawings,
        });
    }
    entries.push(Entry {
        title: "Open drawing I/O list…".into(),
        detail: "EPLAN, AutoCAD Electrical, QElectroTech, AutomationML or a PLC tag table: the \
                 points, then how they compare with the PLC"
            .into(),
        icon: Icon::Table,
        command: Command::OpenDrawings,
    });
    entries.push(Entry {
        title: "Open OPC UA inventory…".into(),
        detail: "Browse an exported inventory file offline, with no server".into(),
        icon: Icon::File,
        command: Command::OpenOpcuaInventory,
    });
    entries.push(Entry {
        title: "Scan the network…".into(),
        detail: "Find Modbus, S7, OPC UA, MQTT, EtherNet/IP and BACnet devices on a subnet".into(),
        icon: Icon::Network,
        command: Command::ScanNetwork,
    });
    entries.push(Entry {
        title: "Register library…".into(),
        detail: format!(
            "Modbus maps of {} meters, drives and inverters, checked against their manuals",
            model.library_view().index.devices.len()
        )
        .into(),
        icon: Icon::Table,
        command: Command::RegisterLibrary,
    });
    // Every sold copy lists it, whatever the licence: the entry says what
    // running it needs (Pro, a sign-in, a renewal).
    if model.ai_access() != super::register_map::AiAccess::Hidden {
        entries.push(Entry {
            title: "Map registers with AI…".into(),
            detail: "Drop a manual or register list, review the points, apply".into(),
            icon: Icon::Sparkles,
            command: Command::FindRegisterMap,
        });
    }
    // In the Help menu on macOS, and here on every system.
    entries.push(Entry {
        title: "Report a problem or suggest something…".into(),
        detail: "Write to Voltrus support in your mail app".into(),
        icon: Icon::Send,
        command: Command::ReportProblem,
    });
    entries.extend(super::dnp3::palette_entries(model));
    // The focused serial connection's macros, so they are a ⌘K away.
    if let Some(connection) = model.focused_connection()
        && let Some(saved) = model.workspace.connection(connection)
        && let vt_protocol::SessionSpec::SerialMonitor(monitor) = &saved.spec
    {
        entries.extend(monitor.macros.iter().enumerate().map(|(index, item)| {
            Entry {
                title: format!("Send {}", item.name).into(),
                detail: format!(
                    "{} · {}",
                    saved.name,
                    if item.hex {
                        item.payload.clone()
                    } else {
                        format!("“{}”", item.payload)
                    }
                )
                .into(),
                icon: Icon::Send,
                command: Command::SerialMacro(connection, index),
            }
        }));
    }
    entries.extend(super::s7::palette_entries(model));
    entries.extend(super::cnc::palette_entries());
    entries.extend(super::secsgem::palette_entries());
    entries.extend(super::can::palette_entries());
    entries.extend(super::cfx::palette_entries(model));
    entries.extend(super::watch::palette_entries(model));
    entries.extend(super::tour::palette_entries(model));
    entries.extend(super::report::palette_entries(model));
    entries
}

/// What macOS keeps in the app menu (About, Voltrus Tools Pro…, Quit).
/// Windows and Linux show no menu bar, so the palette offers them there.
fn app_menu_entries() -> Vec<Entry> {
    if cfg!(target_os = "macos") {
        return Vec::new();
    }
    let mut entries = vec![Entry {
        title: "About Voltrus Tools".into(),
        detail: "Version, licence and the software licences".into(),
        icon: Icon::Info,
        command: Command::About,
    }];
    if vt_store::sells() {
        entries.push(Entry {
            title: "Voltrus Tools Pro…".into(),
            detail: "Start the trial, see the plans, sign in".into(),
            icon: Icon::LockOpen,
            command: Command::ShowPro,
        });
    }
    entries.push(Entry {
        title: "Quit Voltrus Tools".into(),
        detail: vt_ui::shortcut("⌘Q").into(),
        icon: Icon::X,
        command: Command::Quit,
    });
    entries
}

/// "Enter licence key…": in builds that take licence keys, until this copy is paid for.
fn licence_key_entry(uses_keys: bool, paid: bool) -> Option<Entry> {
    (uses_keys && !paid).then(|| Entry {
        title: "Enter licence key…".into(),
        detail: "Type or paste a Voltrus Tools licence key to activate Pro".into(),
        icon: Icon::Lock,
        command: Command::EnterLicenceKey,
    })
}

/// The Voltrus account by keyboard: what the account row offers, for the
/// copy's state. `has_account`: a sold copy with the account built in.
fn account_entries(has_account: bool, signed_in: bool, offer_browser: bool) -> Vec<Entry> {
    if !has_account {
        return Vec::new();
    }
    if signed_in {
        return vec![
            Entry {
                title: "Delete Voltrus account…".into(),
                detail:
                    "Opens console.voltrus.id to confirm deleting your account and its synced data"
                        .into(),
                icon: Icon::Trash,
                command: Command::DeleteAccount,
            },
            Entry {
                title: "Sign out of Voltrus".into(),
                detail: "This copy stops using your Voltrus account".into(),
                icon: Icon::Voltrus,
                command: Command::SignOut,
            },
        ];
    }
    let mut entries = vec![Entry {
        title: "Sign in to Voltrus…".into(),
        detail: "Your Voltrus account: sync, team sharing and the subscription it holds".into(),
        icon: Icon::Voltrus,
        command: Command::SignIn,
    }];
    if offer_browser {
        entries.push(Entry {
            title: "Continue signing in in your browser".into(),
            detail: "The sign-in window didn't open: finish in the default browser".into(),
            icon: Icon::Voltrus,
            command: Command::SignInInBrowser,
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_commands_follow_the_account_row() {
        let titles = |entries: Vec<Entry>| {
            entries
                .into_iter()
                .map(|entry| entry.command)
                .collect::<Vec<_>>()
        };
        assert!(account_entries(false, false, false).is_empty());
        assert!(account_entries(false, true, true).is_empty());
        assert_eq!(
            titles(account_entries(true, false, false)),
            vec![Command::SignIn]
        );
        assert_eq!(
            titles(account_entries(true, false, true)),
            vec![Command::SignIn, Command::SignInInBrowser]
        );
        assert_eq!(
            titles(account_entries(true, true, false)),
            vec![Command::DeleteAccount, Command::SignOut]
        );
        assert!(keywords(&Command::DeleteAccount).contains("delete"));
    }

    #[test]
    fn the_licence_key_command_is_there_until_the_copy_is_paid_for() {
        let entry = licence_key_entry(true, false).expect("a key build, not paid");
        assert_eq!(entry.command, Command::EnterLicenceKey);
        assert_eq!(entry.title.as_ref(), "Enter licence key…");
        assert!(keywords(&Command::EnterLicenceKey).contains("license"));
        assert!(licence_key_entry(true, true).is_none());
        assert!(licence_key_entry(false, false).is_none());
    }

    #[test]
    fn the_app_menu_is_in_the_palette_where_there_is_no_menu_bar() {
        let commands: Vec<Command> = app_menu_entries()
            .into_iter()
            .map(|entry| entry.command)
            .collect();
        if cfg!(target_os = "macos") {
            assert!(commands.is_empty(), "the menu bar has them");
        } else {
            assert!(commands.contains(&Command::About));
            assert!(commands.contains(&Command::Quit));
            assert_eq!(commands.contains(&Command::ShowPro), vt_store::sells());
        }
    }

    fn entry(command: Command) -> Entry {
        Entry {
            title: SharedString::default(),
            detail: SharedString::default(),
            icon: Icon::Plus,
            command,
        }
    }

    #[test]
    fn browsing_groups_entries_under_section_labels() {
        let entries = [
            entry(Command::Open(ConnectionId(1))),
            entry(Command::NatsRequest),
            entry(Command::NewMaster),
            entry(Command::CanDemo),
            entry(Command::SplitRight),
        ];
        let rows = rows(&entries, Mode::Commands, "");
        assert_eq!(
            rows,
            vec![
                Row::Header(Section::Connections),
                Row::Entry(0),
                Row::Header(Section::Actions),
                Row::Entry(1),
                Row::Header(Section::New),
                Row::Entry(2),
                Row::Entry(3),
                Row::Header(Section::View),
                Row::Entry(4),
            ]
        );
        assert_eq!(row_of(&rows, 3), 6);
        // Searching ranks entries without labels.
        assert_eq!(rows_len(&entries, "modbus"), entries.len());
    }

    #[test]
    fn the_new_tab_picker_lists_connections_to_open_and_new_ones() {
        assert!(opens_a_tab(&Command::Open(ConnectionId(1))));
        assert!(opens_a_tab(&Command::NewMaster));
        assert!(opens_a_tab(&Command::NewSlave));
        assert!(opens_a_tab(&Command::QuickStart));
        assert!(opens_a_tab(&Command::FindRegisterMap));
        assert!(!opens_a_tab(&Command::Toggle(ConnectionId(1))));
        assert!(!opens_a_tab(&Command::Edit(ConnectionId(1))));
        assert!(!opens_a_tab(&Command::SplitRight));
        assert!(!opens_a_tab(&Command::Settings));
        assert!(!opens_a_tab(&Command::NewTab));
        // Grouped under their labels while browsing, like the palette.
        let entries = [
            entry(Command::Open(ConnectionId(1))),
            entry(Command::NewMaster),
        ];
        assert_eq!(
            rows(&entries, Mode::Open, ""),
            vec![
                Row::Header(Section::Connections),
                Row::Entry(0),
                Row::Header(Section::New),
                Row::Entry(1),
            ]
        );
    }

    fn titled(title: &'static str, detail: &'static str, command: Command) -> Entry {
        Entry {
            title: title.into(),
            detail: detail.into(),
            icon: Icon::Plus,
            command,
        }
    }

    /// The palette's search over a few real entries: words, not scattered
    /// letters, and every word of the query.
    #[test]
    fn searching_finds_ai_by_its_words_and_lists_no_noise() {
        let all = vec![
            titled(
                "New BACnet device simulator…",
                "Play an air handler, chiller or VAV box on this computer",
                Command::NewBacnetDevice,
            ),
            titled(
                "Send NATS request",
                "The inspector's subject and payload, from the focused connection",
                Command::NatsRequest,
            ),
            titled(
                "Map registers with AI…",
                "Find a Modbus device's register map in its manual",
                Command::FindRegisterMap,
            ),
            titled(
                "New Modbus connection…",
                "Poll a device over TCP or RTU",
                Command::NewMaster,
            ),
            titled(
                "Split right",
                "Show another connection beside this one",
                Command::SplitRight,
            ),
            titled(
                "Choose theme…",
                "Colour schemes, previewed live",
                Command::ChooseTheme,
            ),
            titled(
                "New OPC UA connection…",
                "Sign in to a server, browse its address space, monitor and write",
                Command::NewOpcuaClient,
            ),
        ];
        let first = |query: &str| {
            ranked(&all, query)
                .first()
                .map(|entry| entry.command.clone())
        };
        assert_eq!(first("ai"), Some(Command::FindRegisterMap));
        assert_eq!(first("AI"), Some(Command::FindRegisterMap));
        assert_eq!(first("register"), Some(Command::FindRegisterMap));
        assert_eq!(first("datasheet"), Some(Command::FindRegisterMap));
        assert!(ranked(&all, "ai capa").is_empty(), "nothing unrelated");
        assert_eq!(first("modbus"), Some(Command::NewMaster));
        assert_eq!(first("split"), Some(Command::SplitRight));
        assert_eq!(first("theme"), Some(Command::ChooseTheme));
        assert_eq!(first("opc"), Some(Command::NewOpcuaClient));
        assert_eq!(first("nats req"), Some(Command::NatsRequest));
    }

    fn ranked<'a>(entries: &'a [Entry], query: &str) -> Vec<&'a Entry> {
        let mut scored: Vec<(i32, &Entry)> = entries
            .iter()
            .filter_map(|entry| score_entry(entry, query).map(|score| (score, entry)))
            .collect();
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        scored.into_iter().map(|(_, entry)| entry).collect()
    }

    fn rows_len(entries: &[Entry], query: &str) -> usize {
        rows(entries, Mode::Commands, query).len()
    }
}
