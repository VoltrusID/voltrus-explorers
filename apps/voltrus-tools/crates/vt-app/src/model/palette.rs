//! The command palette (⌘K) and the theme picker, which is the palette
//! listing themes.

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
}

/// What a command needs from the licence, for its Pro badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// A new connection of this protocol in this role.
    Session(vt_protocol::Protocol, Role),
    /// A demo plant.
    Demo,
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
            | Self::NatsDemo
            | Self::BleDemo => Needs::Demo,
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
        .filter_map(|entry| {
            let haystack = format!("{} {}", entry.title, entry.detail);
            search::score(query, &haystack).map(|score| (score, entry))
        })
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().map(|(_, entry)| entry).collect()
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
        Dnp3(..) | SerialMacro(..) | ReadS7Plc(_) | NatsRequest | NatsJetStream => Section::Actions,
        SplitRight | SplitDown | ClosePane | ToggleSidebar | ToggleInspector | View(_)
        | ChooseTheme | About | ReportProblem | ShowPro | Quit => Section::View,
        Theme(_) => Section::Themes,
        NewMaster | NewSlave | QuickStart | NewMqttClient | NewMqttBroker | MqttDemo
        | NewBacnetClient | NewBacnetDevice | BacnetDemo | NewOpcuaClient | NewOpcuaServer
        | OpcuaDemo | NewDnp3Master | NewDnp3Outstation | Dnp3Demo | NewEnipClient
        | NewEnipAdapter | EnipDemo | NewSerialMonitor | NewSerialDevice | SerialDemo
        | NewS7Client | NewS7Server | S7Demo | NewMtconnectClient | NewMtconnectAgent
        | MtconnectDemo | NewFocasClient | NewFocasSimulator | FocasDemo | NewSecsGemClient
        | NewSecsGemSimulator | SecsGemDemo | NewCanClient | NewCanSimulator | CanDemo
        | NewNatsClient | NewNatsServer | NatsDemo | NewBleClient | BleDemo
        | NewHistorianClient | HistorianDemo => Section::New,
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
    let grouped = mode == Mode::Commands && query.trim().is_empty();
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
    if super::historian::enabled() {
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

#[cfg(test)]
mod tests {
    use super::*;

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

    fn rows_len(entries: &[Entry], query: &str) -> usize {
        rows(entries, Mode::Commands, query).len()
    }
}
