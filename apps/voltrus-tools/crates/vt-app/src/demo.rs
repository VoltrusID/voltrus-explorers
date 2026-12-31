//! `--demo <scenario>`: a fixed, in-memory setup per screen, for screenshots
//! and trying the app without hardware. Nothing is saved.

use std::time::Duration;

use gpui::{Context, Window};
use vt_app_core::{Appearance, ConnectionId, PaneId, PaneView};

use vt_protocol::Role;
use vt_store::Licence;

use crate::model::AppModel;
use crate::model::editor::EditorKind;
use crate::model::licence::Sheet;
use crate::model::palette::Mode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    Welcome,
    Points,
    /// A point from Voltrus Commissioning, halfway through its live check.
    LiveCheck,
    Trend,
    Traffic,
    Simulator,
    Editor,
    Palette,
    Light,
    /// Three tabs, the active one split in two: the folder tab and the
    /// plain tabs beside it.
    Tabs,
    /// The same in the light theme.
    TabsLight,
    MqttPoints,
    MqttTrend,
    MqttTraffic,
    MqttInspector,
    MqttEditor,
    BacnetPoints,
    BacnetTrend,
    BacnetTraffic,
    BacnetDiscover,
    BacnetCommand,
    OpcuaPoints,
    OpcuaTrend,
    OpcuaMethod,
    OpcuaInventoryExport,
    SimEditorS7,
    EnterLicenceKey,
    SimEditorDnp3,
    SimEditorMtconnect,
    SimEditorFocas,
    OpcuaInventoryProgress,
    OpcuaInventoryOffline,
    OpcuaNodeMenu,
    OpcuaAddByAddress,
    OpcuaEditor,
    Dnp3Points,
    Dnp3Trend,
    Dnp3Traffic,
    Dnp3Control,
    Dnp3Station,
    Dnp3Editor,
    EnipPoints,
    EnipTrend,
    EnipTraffic,
    EnipDiscover,
    EnipMessage,
    SerialTerminal,
    SerialHex,
    SerialTrend,
    SerialPoints,
    SerialEditor,
    SerialSimulator,
    S7Points,
    S7Trend,
    S7Traffic,
    S7Plc,
    S7Write,
    S7Editor,
    NatsPoints,
    NatsTrend,
    NatsTraffic,
    NatsInspector,
    NatsJetstream,
    NatsEditor,
    BlePoints,
    BleTrend,
    BleScan,
    BleInspector,
    MtconnectPoints,
    MtconnectEditor,
    FanucPoints,
    FanucEditor,
    SecsGemPoints,
    SecsGemEditor,
    CanPoints,
    CanTrend,
    CanTraffic,
    CanInspector,
    CanEditor,
    /// The IPC-CFX demo line: stations with state and OEE above the message stream.
    CfxLine,
    /// The CFX client alone with the inspector: GetEndpointInformation answered by the oven.
    CfxRequest,
    /// A broken message from the simulator, picked in the stream filtered to problems.
    CfxInvalid,
    CfxTrend,
    CfxEditor,
    /// The encrypted line: the simulator on AMQPS requiring client certificates, its client signed in with one.
    CfxTls,
    /// The simulator's editor at its Encryption settings (TLS from its own CA, client certificates required).
    CfxTlsEditor,
    /// The client's editor signing in with a client certificate.
    CfxCertEditor,
    /// Synced connections: the sidebar's Team group and a connection's menu
    /// with "Share with team".
    SyncTeam,
    /// A lapsed subscription: sync and sharing off with "Renew to use",
    /// team connections kept read-only.
    SyncLapsed,
    /// Settings ▸ Sync just turned off, asking about the account's copies.
    SettingsSyncOff,
    /// A synced connection's menu with "Don't sync (keep on this computer)",
    /// beside one kept on this computer.
    SyncDontSync,
    /// The chat's first read of live values, waiting for the consent card.
    AssistantChatConsent,
    /// Voltrus Remote: the sidebar's sites, one joined (a device behind it
    /// shows "via Remote"), and another site's card with its join steps.
    RemoteSites,
    /// A lapsed subscriber: Remote sites with "Renew to use".
    RemoteLapsed,
    /// AI register mapping in the Modbus editor, with a canned answer (no
    /// network): blocks with their sources, ready to add as points.
    RegisterMap,
    /// The Modbus editor of a lapsed subscriber: "Find register map…"
    /// with "Renew to use".
    RegisterMapLapsed,
    /// The register library in a new Modbus connection's editor: the
    /// search results for "schneider".
    Library,
    /// A map previewed: Eastron SDM630 with its source and checked badge.
    LibraryPreview,
    /// After "Add as connection": the editor filled in from the map.
    LibraryApplied,
    /// Community: the library browsable, adding locked with what Pro adds.
    LibraryCommunity,
    /// The demo plant's meter with a 32-bit point selected: the inspector's
    /// Decode in all orders.
    WordOrders,
    /// The demo historian: the tag picker beside the picked tags.
    HistorianPoints,
    /// A day of three tags in range mode, with the table below.
    HistorianTrend,
    /// The demo line's PLC (a Modbus simulator serving the signal the demo historian stores) on
    /// the historian's chart, with the Δ figures: they agree.
    HistorianCompare,
    HistorianEditor,
    /// Community's limit: a fourth tag asks for Pro.
    HistorianUpsell,
    /// The "New simulator" menu in the smallest window (960 × 600): it keeps
    /// inside the window and scrolls.
    NewSimulatorSmall,
    /// Community: the "New connection" menu with "Map registers with AI…"
    /// and its Pro badge.
    NewConnectionAi,
    /// The Settings sheet (⌘,).
    Settings,
    /// The About sheet, with the app's mark.
    About,
    /// The usage ping's first-launch notice over the welcome screen.
    PingNotice,
    /// The same at the smallest window, where the sentence wraps.
    PingNoticeSmall,
    /// The same in the light theme.
    PingNoticeLight,
    /// Community: a new Modbus connection's editor suggesting the AI
    /// register map, with the Pro badge.
    AiCommunity,
    /// A subscriber: "Find register map…" in a Modbus device's points.
    AiPro,
    /// Community: the palette searched for "ai".
    PaletteAi,
    /// A DBC (opendbc's Toyota Prius powertrain) dropped on the window:
    /// the review sheet with one point per signal.
    AssistantReviewDbc,
    /// An EtherNet/IP EDS dropped on the window: assembly members and
    /// parameters as points, and the device summary.
    AssistantReviewEds,
    /// A CSV register list: Modicon numbers, word orders, a UInt64 row
    /// Tools can't read and a row without a type.
    AssistantReviewCsv,
    /// The demo plant, and the assistant writing to its client through the
    /// inspector's write: the write waits as a card in the assistant panel.
    AssistantPending,
    /// The same write's confirmation sheet, opened from the card.
    AssistantConfirm,
    /// The assistant panel's empty state: what to drop, the sample.
    AssistantPanel,
    /// Community: the panel's one-line offer, structured imports still free.
    AssistantCommunity,
    /// "Try with a sample": the bundled meter register list in review, the
    /// sample meter simulator running.
    AssistantSample,
    /// The welcome screen's "Map a device from its manual" card.
    AssistantWelcome,
    /// A PDF dropped while signed out: what to do instead.
    AssistantPdf,
    /// Chat with the assistant (a recorded answer): it opens the demo
    /// plant's client, charts it and says what it did.
    AssistantChat,
    /// A dropped PDF waiting for the consent card's answer.
    AssistantPdfConsent,
    /// A PDF manual's rows from the assistant service in review: page
    /// citations, an unreadable type, a scanned row, the 0 / 1 choice.
    AssistantPdfReview,
    /// The watch list: the demo plant's meter (Modbus) and the MQTT demo's
    /// inverter side by side; the broker stops, so its rows go stale.
    Watch,
    /// "Try demo": the demo line and its watch list.
    TryDemo,
    /// "Try demo" a few seconds after its scripted fault fired: the MQTT
    /// gateway's row stale, the banner saying it is scripted.
    TryDemoFault,
    /// The smallest window (960 × 600) with the toast for a connection whose
    /// name is too long for it: the name shortened in the middle, the text
    /// wrapped inside the toast, and its Connect button.
    ToastLong,
    /// The network scan of this computer: an S7 PLC, an OPC UA server and
    /// an MQTT broker (simulators) found, with address, protocol and identity.
    NetworkScan,
    /// The hardware lab's QElectroTech drawing open: its PLC points.
    DrawingsPoints,
    /// The same drawing compared with an S7 client connected to a simulator.
    DrawingsCompare,
    /// The compare tab in Community: what Pro adds.
    DrawingsCommunity,
}

impl Scenario {
    pub const NAMES: &'static [&'static str] = &[
        "welcome",
        "points",
        "trend",
        "traffic",
        "simulator",
        "editor",
        "palette",
        "light",
        "tabs",
        "tabs-light",
        "mqtt-points",
        "mqtt-trend",
        "mqtt-traffic",
        "mqtt-inspector",
        "mqtt-editor",
        "bacnet-points",
        "bacnet-trend",
        "bacnet-traffic",
        "bacnet-discover",
        "bacnet-command",
        "opcua-points",
        "opcua-trend",
        "opcua-method",
        "opcua-inventory-export",
        "sim-editor-s7",
        "enter-licence-key",
        "sim-editor-dnp3",
        "sim-editor-mtconnect",
        "sim-editor-fanuc",
        "opcua-inventory-progress",
        "opcua-inventory-offline",
        "opcua-node-menu",
        "opcua-add-by-address",
        "opcua-editor",
        "dnp3-points",
        "dnp3-trend",
        "dnp3-traffic",
        "dnp3-control",
        "dnp3-station",
        "dnp3-editor",
        "enip-points",
        "enip-trend",
        "enip-traffic",
        "enip-discover",
        "enip-message",
        "serial-terminal",
        "serial-hex",
        "serial-trend",
        "serial-points",
        "serial-editor",
        "serial-simulator",
        "s7-points",
        "s7-trend",
        "s7-traffic",
        "s7-plc",
        "s7-write",
        "s7-editor",
        "nats-points",
        "nats-trend",
        "nats-traffic",
        "nats-inspector",
        "nats-jetstream",
        "nats-editor",
        "ble-points",
        "ble-trend",
        "ble-scan",
        "ble-inspector",
        "mtconnect-points",
        "mtconnect-editor",
        "fanuc-points",
        "fanuc-editor",
        "secsgem-points",
        "secsgem-editor",
        "can-points",
        "can-trend",
        "can-traffic",
        "can-inspector",
        "can-editor",
        "cfx-line",
        "cfx-request",
        "cfx-invalid",
        "cfx-trend",
        "cfx-editor",
        "cfx-tls",
        "cfx-tls-editor",
        "cfx-cert-editor",
        "sync-team",
        "remote-sites",
        "remote-lapsed",
        "sync-lapsed",
        "register-map",
        "register-map-lapsed",
        "library",
        "library-preview",
        "library-applied",
        "library-community",
        "word-orders",
        "historian-points",
        "historian-trend",
        "historian-compare",
        "historian-editor",
        "historian-upsell",
        "new-simulator-small",
        "new-connection-ai",
        "settings",
        "about",
        "ping-notice",
        "ping-notice-small",
        "ping-notice-light",
        "ai-community",
        "ai-pro",
        "palette-ai",
        "assistant-review-dbc",
        "assistant-review-eds",
        "assistant-review-csv",
        "assistant-pending",
        "assistant-confirm",
        "assistant-panel",
        "assistant-community",
        "assistant-sample",
        "assistant-welcome",
        "assistant-pdf",
        "assistant-chat",
        "assistant-pdf-consent",
        "assistant-pdf-review",
        "assistant-chat-consent",
        "settings-sync-off",
        "sync-dont-sync",
        "toast-long",
        "watch",
        "live-check",
        "try-demo",
        "network-scan",
        "drawings-points",
        "drawings-compare",
        "drawings-community",
        "try-demo-fault",
    ];

    /// The window size the scenario is captured at, when not the usual
    /// 1440 × 900.
    pub fn window_size(self) -> Option<(f32, f32)> {
        matches!(
            self,
            Self::NewSimulatorSmall | Self::ToastLong | Self::PingNoticeSmall
        )
        .then_some((960.0, 600.0))
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "welcome" => Self::Welcome,
            "points" => Self::Points,
            "watch" => Self::Watch,
            "live-check" => Self::LiveCheck,
            "try-demo" => Self::TryDemo,
            "try-demo-fault" => Self::TryDemoFault,
            "trend" => Self::Trend,
            "traffic" => Self::Traffic,
            "simulator" => Self::Simulator,
            "editor" => Self::Editor,
            "palette" => Self::Palette,
            "light" => Self::Light,
            "tabs" => Self::Tabs,
            "tabs-light" => Self::TabsLight,
            "mqtt-points" => Self::MqttPoints,
            "mqtt-trend" => Self::MqttTrend,
            "mqtt-traffic" => Self::MqttTraffic,
            "mqtt-inspector" => Self::MqttInspector,
            "mqtt-editor" => Self::MqttEditor,
            "bacnet-points" => Self::BacnetPoints,
            "bacnet-trend" => Self::BacnetTrend,
            "bacnet-traffic" => Self::BacnetTraffic,
            "bacnet-discover" => Self::BacnetDiscover,
            "bacnet-command" => Self::BacnetCommand,
            "opcua-points" => Self::OpcuaPoints,
            "opcua-trend" => Self::OpcuaTrend,
            "opcua-method" => Self::OpcuaMethod,
            "opcua-inventory-export" => Self::OpcuaInventoryExport,
            "sim-editor-s7" => Self::SimEditorS7,
            "enter-licence-key" => Self::EnterLicenceKey,
            "sim-editor-dnp3" => Self::SimEditorDnp3,
            "sim-editor-mtconnect" => Self::SimEditorMtconnect,
            "sim-editor-fanuc" => Self::SimEditorFocas,
            "opcua-inventory-progress" => Self::OpcuaInventoryProgress,
            "opcua-inventory-offline" => Self::OpcuaInventoryOffline,
            "opcua-node-menu" => Self::OpcuaNodeMenu,
            "opcua-add-by-address" => Self::OpcuaAddByAddress,
            "opcua-editor" => Self::OpcuaEditor,
            "dnp3-points" => Self::Dnp3Points,
            "dnp3-trend" => Self::Dnp3Trend,
            "dnp3-traffic" => Self::Dnp3Traffic,
            "dnp3-control" => Self::Dnp3Control,
            "dnp3-station" => Self::Dnp3Station,
            "dnp3-editor" => Self::Dnp3Editor,
            "enip-points" => Self::EnipPoints,
            "enip-trend" => Self::EnipTrend,
            "enip-traffic" => Self::EnipTraffic,
            "enip-discover" => Self::EnipDiscover,
            "enip-message" => Self::EnipMessage,
            "serial-terminal" => Self::SerialTerminal,
            "serial-hex" => Self::SerialHex,
            "serial-trend" => Self::SerialTrend,
            "serial-points" => Self::SerialPoints,
            "serial-editor" => Self::SerialEditor,
            "serial-simulator" => Self::SerialSimulator,
            "s7-points" => Self::S7Points,
            "s7-trend" => Self::S7Trend,
            "s7-traffic" => Self::S7Traffic,
            "s7-plc" => Self::S7Plc,
            "s7-write" => Self::S7Write,
            "s7-editor" => Self::S7Editor,
            "nats-points" => Self::NatsPoints,
            "nats-trend" => Self::NatsTrend,
            "nats-traffic" => Self::NatsTraffic,
            "nats-inspector" => Self::NatsInspector,
            "nats-jetstream" => Self::NatsJetstream,
            "nats-editor" => Self::NatsEditor,
            "ble-points" => Self::BlePoints,
            "ble-trend" => Self::BleTrend,
            "ble-scan" => Self::BleScan,
            "ble-inspector" => Self::BleInspector,
            "mtconnect-points" => Self::MtconnectPoints,
            "mtconnect-editor" => Self::MtconnectEditor,
            "fanuc-points" => Self::FanucPoints,
            "fanuc-editor" => Self::FanucEditor,
            "secsgem-points" => Self::SecsGemPoints,
            "secsgem-editor" => Self::SecsGemEditor,
            "can-points" => Self::CanPoints,
            "can-trend" => Self::CanTrend,
            "can-traffic" => Self::CanTraffic,
            "can-inspector" => Self::CanInspector,
            "can-editor" => Self::CanEditor,
            "cfx-line" => Self::CfxLine,
            "cfx-request" => Self::CfxRequest,
            "cfx-invalid" => Self::CfxInvalid,
            "cfx-trend" => Self::CfxTrend,
            "cfx-editor" => Self::CfxEditor,
            "cfx-tls" => Self::CfxTls,
            "cfx-tls-editor" => Self::CfxTlsEditor,
            "cfx-cert-editor" => Self::CfxCertEditor,
            "sync-team" => Self::SyncTeam,
            "remote-sites" => Self::RemoteSites,
            "remote-lapsed" => Self::RemoteLapsed,
            "sync-lapsed" => Self::SyncLapsed,
            "settings-sync-off" => Self::SettingsSyncOff,
            "sync-dont-sync" => Self::SyncDontSync,
            "assistant-chat-consent" => Self::AssistantChatConsent,
            "register-map" => Self::RegisterMap,
            "register-map-lapsed" => Self::RegisterMapLapsed,
            "library" => Self::Library,
            "library-preview" => Self::LibraryPreview,
            "library-applied" => Self::LibraryApplied,
            "library-community" => Self::LibraryCommunity,
            "word-orders" => Self::WordOrders,
            "historian-points" => Self::HistorianPoints,
            "historian-trend" => Self::HistorianTrend,
            "historian-compare" => Self::HistorianCompare,
            "historian-editor" => Self::HistorianEditor,
            "historian-upsell" => Self::HistorianUpsell,
            "new-simulator-small" => Self::NewSimulatorSmall,
            "new-connection-ai" => Self::NewConnectionAi,
            "settings" => Self::Settings,
            "about" => Self::About,
            "ping-notice" => Self::PingNotice,
            "ping-notice-small" => Self::PingNoticeSmall,
            "ping-notice-light" => Self::PingNoticeLight,
            "ai-community" => Self::AiCommunity,
            "ai-pro" => Self::AiPro,
            "palette-ai" => Self::PaletteAi,
            "assistant-review-dbc" => Self::AssistantReviewDbc,
            "assistant-review-eds" => Self::AssistantReviewEds,
            "assistant-review-csv" => Self::AssistantReviewCsv,
            "assistant-pending" => Self::AssistantPending,
            "assistant-confirm" => Self::AssistantConfirm,
            "assistant-panel" => Self::AssistantPanel,
            "assistant-community" => Self::AssistantCommunity,
            "assistant-sample" => Self::AssistantSample,
            "assistant-welcome" => Self::AssistantWelcome,
            "assistant-pdf" => Self::AssistantPdf,
            "assistant-chat" => Self::AssistantChat,
            "assistant-pdf-consent" => Self::AssistantPdfConsent,
            "assistant-pdf-review" => Self::AssistantPdfReview,
            "toast-long" => Self::ToastLong,
            "network-scan" => Self::NetworkScan,
            "drawings-points" => Self::DrawingsPoints,
            "drawings-compare" => Self::DrawingsCompare,
            "drawings-community" => Self::DrawingsCommunity,
            _ => return None,
        })
    }
}

/// Points of the SMA inverter template worth looking at: DC power, AC power,
/// grid frequency and heatsink temperature.
const INTERESTING: [u32; 4] = [4, 11, 12, 15];

/// Window of the trend scenario: the screenshot script waits a little longer
/// than this so the lines span the whole chart.
const TREND_WINDOW_MS: f64 = 30_000.0;

/// Points of the AHU plant to trend: supply, return and outdoor air
/// temperatures and the supply temperature setpoint.
const BACNET_TREND: [u32; 4] = [0, 1, 2, 9];
/// The AHU's supply temperature setpoint, a commandable analog value.
const BACNET_SETPOINT: u32 = 9;

pub fn apply(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    // Screenshots must not depend on the machine's appearance setting.
    model.workspace.ui.appearance = if matches!(
        scenario,
        Scenario::Light | Scenario::TabsLight | Scenario::PingNoticeLight
    ) {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    model.apply_theme(window, cx);

    match scenario {
        Scenario::Welcome => {}
        Scenario::Tabs | Scenario::TabsLight => {
            model.start_demo_plant(cx);
            let plant = model.workspace.active_tab;
            model.start_mqtt_demo(cx);
            model.start_demo(vt_protocol::Protocol::S7, cx);
            model.workspace.ui.inspector_open = false;
            if let Some(tab) = plant {
                model.select_tab(tab, cx);
            }
        }
        Scenario::Editor => model.open_editor(EditorKind::Master, None, window, cx),
        // A new simulator's dialog, for its address fields.
        Scenario::SimEditorS7 => model.open_editor(EditorKind::S7Server, None, window, cx),
        // "Enter licence key…" from the command palette, as the keyboard runs it.
        Scenario::EnterLicenceKey => {
            model.run(crate::model::palette::Command::EnterLicenceKey, window, cx);
        }
        Scenario::SimEditorDnp3 => model.open_editor(EditorKind::Dnp3Outstation, None, window, cx),
        Scenario::SimEditorMtconnect => {
            model.open_editor(EditorKind::MtconnectAgent, None, window, cx);
        }
        Scenario::SimEditorFocas => model.open_editor(EditorKind::FocasSimulator, None, window, cx),
        Scenario::MqttEditor => model.open_editor(EditorKind::MqttClient, None, window, cx),
        Scenario::MqttPoints
        | Scenario::MqttTrend
        | Scenario::MqttTraffic
        | Scenario::MqttInspector => mqtt(model, scenario, cx),
        Scenario::BacnetPoints
        | Scenario::BacnetTrend
        | Scenario::BacnetTraffic
        | Scenario::BacnetDiscover
        | Scenario::BacnetCommand => bacnet(model, scenario, window, cx),
        Scenario::OpcuaPoints
        | Scenario::OpcuaTrend
        | Scenario::OpcuaMethod
        | Scenario::OpcuaInventoryExport
        | Scenario::OpcuaInventoryProgress
        | Scenario::OpcuaInventoryOffline
        | Scenario::OpcuaNodeMenu
        | Scenario::OpcuaAddByAddress
        | Scenario::OpcuaEditor => opcua(model, scenario, window, cx),
        Scenario::Dnp3Points
        | Scenario::Dnp3Trend
        | Scenario::Dnp3Traffic
        | Scenario::Dnp3Control
        | Scenario::Dnp3Station
        | Scenario::Dnp3Editor => dnp3(model, scenario, window, cx),
        Scenario::EnipPoints
        | Scenario::EnipTrend
        | Scenario::EnipTraffic
        | Scenario::EnipDiscover
        | Scenario::EnipMessage => enip(model, scenario, window, cx),
        Scenario::SerialTerminal
        | Scenario::SerialHex
        | Scenario::SerialTrend
        | Scenario::SerialPoints
        | Scenario::SerialEditor
        | Scenario::SerialSimulator => serial(model, scenario, window, cx),
        Scenario::S7Points
        | Scenario::S7Trend
        | Scenario::S7Traffic
        | Scenario::S7Plc
        | Scenario::S7Write
        | Scenario::S7Editor => s7(model, scenario, window, cx),
        Scenario::NatsEditor => model.open_editor(EditorKind::NatsClient, None, window, cx),
        Scenario::NatsPoints
        | Scenario::NatsTrend
        | Scenario::NatsTraffic
        | Scenario::NatsInspector
        | Scenario::NatsJetstream => nats(model, scenario, cx),
        Scenario::BlePoints | Scenario::BleTrend | Scenario::BleScan | Scenario::BleInspector => {
            ble(model, scenario, window, cx)
        }
        // A simulated machine side by side with the client reading it.
        Scenario::MtconnectPoints | Scenario::MtconnectEditor => {
            let demo = model.start_mtconnect_demo(cx);
            machine(
                model,
                demo,
                scenario,
                EditorKind::MtconnectClient,
                window,
                cx,
            );
        }
        Scenario::FanucPoints | Scenario::FanucEditor => {
            let demo = model.start_focas_demo(cx);
            machine(model, demo, scenario, EditorKind::FocasClient, window, cx);
        }
        Scenario::SecsGemPoints | Scenario::SecsGemEditor => {
            let demo = model.start_secsgem_demo(cx);
            machine(model, demo, scenario, EditorKind::SecsGemClient, window, cx);
        }
        Scenario::CanPoints
        | Scenario::CanTrend
        | Scenario::CanTraffic
        | Scenario::CanInspector
        | Scenario::CanEditor => can(model, scenario, window, cx),
        Scenario::CfxLine
        | Scenario::CfxRequest
        | Scenario::CfxInvalid
        | Scenario::CfxTrend
        | Scenario::CfxEditor
        | Scenario::CfxTls
        | Scenario::CfxTlsEditor
        | Scenario::CfxCertEditor => cfx(model, scenario, window, cx),
        Scenario::SyncTeam | Scenario::SyncLapsed | Scenario::SyncDontSync => {
            synced(model, scenario, cx);
        }
        Scenario::SettingsSyncOff => {
            synced(model, scenario, cx);
            model.apply_licence(
                Licence::Pro {
                    expires_at: None,
                    source: vt_store::ProSource::Console,
                    grace: false,
                },
                cx,
            );
            // As the switch leaves it, without saving: demo runs keep the
            // workspace in memory.
            model.workspace.sync_off = true;
            model.sync.ask_remove = true;
            model.open_licence_sheet(Sheet::Settings, cx);
        }
        Scenario::AssistantChatConsent => assistant_chat_consent(model, window, cx),
        Scenario::RemoteSites | Scenario::RemoteLapsed => remote_sites(model, scenario, cx),
        Scenario::RegisterMap | Scenario::RegisterMapLapsed => {
            register_map(model, scenario, window, cx);
        }
        Scenario::Library
        | Scenario::LibraryPreview
        | Scenario::LibraryApplied
        | Scenario::LibraryCommunity => library(model, scenario, window, cx),
        Scenario::WordOrders => {
            let Some((client, simulator)) = model.start_demo_plant(cx) else {
                return;
            };
            model.workspace.ui.inspector_open = true;
            if let Some(live) = model.live.get_mut(&client) {
                live.selected = Some(INTERESTING[1]);
            }
            let pane_of = |model: &AppModel, connection: ConnectionId| {
                model
                    .workspace
                    .panes
                    .iter()
                    .find(|pane| pane.connection == connection)
                    .map(|pane| pane.id)
            };
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
        }
        Scenario::HistorianPoints
        | Scenario::HistorianTrend
        | Scenario::HistorianCompare
        | Scenario::HistorianEditor
        | Scenario::HistorianUpsell => historian(model, scenario, window, cx),
        Scenario::NewSimulatorSmall => {
            model.start_demo_plant(cx);
            model.workspace.ui.inspector_open = false;
            model.open_new_menu(Role::Simulator, model.new_menu_anchor(), cx);
        }
        Scenario::NewConnectionAi => {
            model.licensing.preview_community();
            model.apply_licence(Licence::Expired, cx);
            model.close_licence_sheet(window, cx);
            model.open_new_menu(Role::Client, model.new_menu_anchor(), cx);
        }
        Scenario::PingNotice | Scenario::PingNoticeSmall | Scenario::PingNoticeLight => {
            // A preview: "Turn off" and "Got it" only hide it, nothing is saved.
            model.licensing.preview_community();
            model.apply_licence(Licence::Expired, cx);
            model.close_licence_sheet(window, cx);
            model.licensing.ping_notice = true;
        }
        Scenario::Settings => {
            model.licensing.preview_cloud(preview_user(), true);
            model.apply_licence(
                Licence::Pro {
                    expires_at: None,
                    source: vt_store::ProSource::Console,
                    grace: false,
                },
                cx,
            );
            model.open_licence_sheet(Sheet::Settings, cx);
        }
        Scenario::About => model.open_licence_sheet(Sheet::About, cx),
        Scenario::AiCommunity => {
            model.licensing.preview_community();
            model.apply_licence(Licence::Expired, cx);
            model.close_licence_sheet(window, cx);
            model.open_editor(EditorKind::Master, None, window, cx);
        }
        Scenario::AiPro => {
            model.licensing.preview_cloud(preview_user(), true);
            model.workspace.ai_consent = vt_store::ai::CONSENT_VERSION;
            model.start_demo_plant(cx);
            model.workspace.ui.inspector_open = false;
        }
        Scenario::AssistantReviewDbc => {
            model.import_document(
                "toyota_prius_2010_pt.dbc",
                include_bytes!("../../vt-assist/tests/golden/toyota_prius_2010_pt.dbc"),
                window,
                cx,
            );
        }
        Scenario::AssistantReviewEds => {
            model.import_document(
                "acme_vfd.eds",
                include_bytes!("../../vt-assist/tests/golden/acme_vfd.eds"),
                window,
                cx,
            );
            type_review_address(model, "192.168.1.40", cx);
        }
        Scenario::AssistantReviewCsv => {
            model.import_document(
                "power-meter-registers.csv",
                include_bytes!("../../vt-assist/tests/golden/power-meter-registers.csv"),
                window,
                cx,
            );
            type_review_address(model, "192.168.1.41", cx);
        }
        Scenario::AssistantPending => assistant_write(model, false, window, cx),
        Scenario::AssistantConfirm => assistant_write(model, true, window, cx),
        Scenario::AssistantPanel => {
            model.start_demo_plant(cx);
            model.workspace.ui.inspector_open = false;
            model.open_assistant(window, cx);
        }
        Scenario::AssistantCommunity => {
            model.licensing.preview_community();
            model.apply_licence(Licence::Expired, cx);
            model.close_licence_sheet(window, cx);
            model.open_assistant(window, cx);
            let input = model.assistant.input.clone();
            if let Some(input) = input {
                input.update(cx, |input, cx| {
                    input.set_text("Chart the inverter's AC power", cx)
                });
            }
            model.submit_chat(window, cx);
        }
        Scenario::AssistantSample => model.try_sample(window, cx),
        Scenario::AssistantWelcome => {}
        Scenario::AssistantPdfConsent => {
            model.open_assistant(window, cx);
            model.show_pdf_consent("PM-300_user_manual.pdf", b"%PDF-1.7\n", cx);
        }
        Scenario::ToastLong => toast_long(model, cx),
        Scenario::NetworkScan => network_scan(model, window, cx),
        Scenario::DrawingsPoints | Scenario::DrawingsCompare | Scenario::DrawingsCommunity => {
            drawings(model, scenario, window, cx);
        }
        Scenario::AssistantPdfReview => {
            model.open_assistant(window, cx);
            let answer = include_str!("../../vt-assist/tests/golden/assist-extract-sample.json");
            model.show_extract_answer("PM-300_user_manual.pdf", answer, window, cx);
            type_review_address(model, "192.168.1.42", cx);
        }
        Scenario::AssistantChat => assistant_chat(model, window, cx),
        Scenario::AssistantPdf => {
            model.open_assistant(window, cx);
            model.import_document("PM5560_registers.pdf", b"%PDF-1.7\n", window, cx);
        }
        Scenario::PaletteAi => {
            // The plant first: Community refuses to start it.
            model.start_demo_plant(cx);
            model.workspace.ui.inspector_open = false;
            model.licensing.preview_community();
            model.apply_licence(Licence::Expired, cx);
            model.close_licence_sheet(window, cx);
            model.open_palette(Mode::Commands, window, cx);
            let input = model.palette_mut().map(|palette| palette.input.clone());
            if let Some(input) = input {
                input.update(cx, |input, cx| input.set_text("ai", cx));
            }
        }
        Scenario::Watch => watch(model, cx),
        Scenario::LiveCheck => live_check(model, cx),
        Scenario::TryDemo => {
            model.workspace.ui.inspector_open = false;
            model.workspace.ui.watch_height = 300.0;
            model.try_demo(None, cx);
        }
        Scenario::TryDemoFault => {
            model.workspace.ui.inspector_open = false;
            model.workspace.ui.watch_height = 330.0;
            model.workspace.watch.stale_after_s = 10;
            model.workspace.demo_no_fault = false;
            model.demo_fault.after_ms = 3_000;
            model.try_demo(None, cx);
        }
        Scenario::Palette => {
            model.start_demo_plant(cx);
            model.workspace.ui.inspector_open = false;
            model.open_palette(Mode::Commands, window, cx);
        }
        Scenario::Points
        | Scenario::Trend
        | Scenario::Traffic
        | Scenario::Simulator
        | Scenario::Light => {
            let Some((client, simulator)) = model.start_demo_plant(cx) else {
                return;
            };
            if let Some(live) = model.live.get_mut(&client) {
                live.selected = Some(INTERESTING[1]);
                live.trend = INTERESTING.into_iter().collect();
                live.trend_window_ms = TREND_WINDOW_MS;
            }
            let pane_of = |model: &AppModel, connection: ConnectionId| {
                model
                    .workspace
                    .panes
                    .iter()
                    .find(|pane| pane.connection == connection)
                    .map(|pane| pane.id)
            };
            match scenario {
                // The plant side by side: both panes get the full width.
                Scenario::Points => model.workspace.ui.inspector_open = false,
                Scenario::Trend => {
                    model.workspace.ui.inspector_open = false;
                    model.set_view(PaneView::Trend, cx);
                }
                Scenario::Traffic => {
                    model.workspace.ui.inspector_open = false;
                    model.set_view(PaneView::Traffic, cx);
                }
                // One connection with the inspector beside it.
                Scenario::Simulator => {
                    if let Some(pane) = pane_of(model, client) {
                        model.workspace.close_pane(pane);
                    }
                    if let Some(pane) = pane_of(model, simulator) {
                        model.focus_pane(pane, cx);
                    }
                    if let Some(live) = model.live.get_mut(&simulator) {
                        live.selected = Some(INTERESTING[3]);
                    }
                }
                Scenario::Light => {
                    if let Some(pane) = pane_of(model, simulator) {
                        model.workspace.close_pane(pane);
                    }
                    if let Some(pane) = pane_of(model, client) {
                        model.focus_pane(pane, cx);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The watch list with rows from two protocols. The MQTT broker stops once
/// they are pinned, and its rows turn "stale since" after 10 s.
fn watch(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let Some((meter, _)) = model.start_demo_plant(cx) else {
        return;
    };
    let Some((mqtt, broker)) = model.start_mqtt_demo(cx) else {
        return;
    };
    model.workspace.ui.inspector_open = false;
    model.workspace.ui.watch_height = 260.0;
    model.workspace.watch.stale_after_s = 10;
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(MQTT_SETTLE).await;
        let _ = this.update(cx, |model, cx| {
            for point in [INTERESTING[0], INTERESTING[1]] {
                model.watch_add(meter, point, cx);
            }
            let topics: Vec<u32> = model.live.get(&mqtt).map_or_else(Vec::new, |live| {
                live.points
                    .iter()
                    .filter(|point| {
                        MQTT_TREND[..2]
                            .iter()
                            .any(|name| point.name.ends_with(name))
                    })
                    .map(|point| point.id)
                    .collect()
            });
            for point in topics {
                model.watch_add(mqtt, point, cx);
            }
            model.disconnect(broker, cx);
        });
    })
    .detach();
}

/// The live check card with one value recorded, one waiting to be sent and
/// one still to come. Nothing is signed or sent.
fn live_check(model: &mut AppModel, cx: &mut Context<AppModel>) {
    use vt_app_core::live_check::{Phase, Sent, Taken};

    let Some((client, _)) = model.start_demo_plant(cx) else {
        return;
    };
    let link = "voltrus-tools://open?v=1&project=demo&point=demo&tag=JT-1101&type=AI&eu=W\
        &lo=0&hi=60000&report=https%3A%2F%2Fapp.commissioning.voltrus.id%2Fapi%2Fv1%2Flive%2Freadings";
    let Ok(link) = vt_app_core::commissioning::parse(link) else {
        return;
    };
    model.workspace.ui.inspector_open = true;
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(MQTT_SETTLE).await;
        let _ = this.update(cx, |model, cx| {
            model.select_point(client, INTERESTING[0], cx);
            let live = model.live.get(&client);
            let name = live
                .and_then(|live| live.point(INTERESTING[0]))
                .map(|(info, _)| info.name.clone());
            model.add_live_check(&link, client, name, cx);
            if let Some(Ok(check)) = model.checks.entries.last_mut().map(|e| &mut e.check) {
                check.phase = Phase::Running;
                for (step, value, sent) in [(0, 12.0, Sent::Received), (1, 30_040.0, Sent::Waiting)]
                {
                    check.steps[step].taken = Some(Taken { value, sent });
                }
            }
            cx.notify();
        });
    })
    .detach();
}

/// What the MQTT demo trends: the Sparkplug metrics of the inverter, which
/// carry their units.
const MQTT_TREND: [&str; 4] = [
    "› DC Power",
    "› AC Power",
    "› AC Frequency",
    "› Temperature",
];
/// The point the MQTT inspector scenario shows.
const MQTT_SELECTED: &str = "› AC Power";
/// Topics are points once their first messages arrive (Sparkplug metrics
/// after the client asks the node for its births): pick by name then.
const MQTT_SETTLE: Duration = Duration::from_secs(3);

fn mqtt(model: &mut AppModel, scenario: Scenario, cx: &mut Context<AppModel>) {
    let Some((client, simulator)) = model.start_mqtt_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    match scenario {
        Scenario::MqttTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::MqttTraffic => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Traffic, cx);
        }
        // One client with the inspector: the selected metric's message and
        // the publish form.
        Scenario::MqttInspector => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            model.publish.topic.update(cx, |input, cx| {
                input.set_text("plant/inverter/temperature/set", cx)
            });
            model
                .publish
                .payload
                .update(cx, |input, cx| input.set_text("48.5", cx));
        }
        _ => model.workspace.ui.inspector_open = false,
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(MQTT_SETTLE).await;
        let _ = this.update(cx, |model, cx| {
            let Some(live) = model.live.get(&client) else {
                return;
            };
            let find = |suffix: &str| {
                live.points
                    .iter()
                    .position(|point| point.name.ends_with(suffix))
                    .and_then(|index| u32::try_from(index).ok())
            };
            let trend = MQTT_TREND
                .iter()
                .filter_map(|suffix| find(suffix))
                .collect();
            let selected = find(MQTT_SELECTED);
            if let Some(live) = model.live.get_mut(&client) {
                live.trend = trend;
            }
            if scenario == Scenario::MqttInspector
                && let Some(point) = selected
            {
                model.select_point(client, point, cx);
            }
            cx.notify();
        });
    })
    .detach();
}

/// The demo historian's clock for screenshots: 2026-12-01 12:00 UTC, so every capture shows the
/// same stored history.
const HISTORIAN_END_MS: i64 = 1_796_126_400_000;
/// Waits for the line PLC's client to report its points before comparing one.
const COMPARE_SETTLE: Duration = Duration::from_secs(3);
/// The line PLC's pump pressure, compared with the stored Line1/Pump1/Pressure.
const COMPARE_POINT: u32 = 0;
/// The compare chart's span: the live line covers half of it by the time of the screenshot.
const COMPARE_SPAN_MS: i64 = 2 * 60_000;
/// The historian stores the pressure every 30 s and the PLC moves every second, so the two differ
/// by what changed meanwhile: under 0.2 bar.
const COMPARE_TOLERANCE: f64 = 0.2;

fn historian(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    model.workspace.ui.inspector_open = false;
    if scenario == Scenario::HistorianEditor {
        model.open_editor(EditorKind::HistorianClient, None, window, cx);
        if let Some(editor) = model.editor_mut() {
            let fields = &editor.historian;
            for (input, text) in [
                (fields.host.clone(), "10.0.4.20"),
                (fields.user.clone(), "historian_ro"),
                (fields.password.clone(), "historian-pw"),
                (fields.provider.clone(), "default"),
            ] {
                input.update(cx, |input, cx| input.set_text(text, cx));
            }
            editor
                .name
                .update(cx, |input, cx| input.set_text("Plant historian", cx));
        }
        return;
    }
    let live = scenario == Scenario::HistorianCompare;
    if live {
        // Compare needs a running clock; it starts at the fixed demo time, so the capture shows
        // the same signals whatever the time of day.
        vt_engine::set_demo_clock(HISTORIAN_END_MS);
    }
    let Some(connection) = model.start_historian_demo_at((!live).then_some(HISTORIAN_END_MS), cx)
    else {
        return;
    };
    if let Some(state) = model.historian.states.get_mut(&connection) {
        state.expanded.insert("Line1".to_owned());
        state.expanded.insert("Line1/Pump1".to_owned());
        state.expanded.insert("Line1/Tank1".to_owned());
    }
    match scenario {
        Scenario::HistorianTrend => {
            model.set_view(PaneView::Trend, cx);
            model.historian_preset(connection, crate::model::historian::Preset::Hours24, cx);
        }
        Scenario::HistorianUpsell => {
            model.open_licence_sheet(
                Sheet::Upsell(crate::model::licence::Upsell::Historian(
                    crate::model::historian::HistorianLimit::Tags,
                )),
                cx,
            );
        }
        Scenario::HistorianCompare => {
            let Some((client, simulator)) = model.start_historian_line(cx) else {
                return;
            };
            // The historian alone in the window; the line PLC runs on behind it.
            for other in [client, simulator] {
                if let Some(pane) = pane_of(model, other) {
                    model.workspace.close_pane(pane);
                }
            }
            if let Some(pane) = pane_of(model, connection) {
                model.focus_pane(pane, cx);
            }
            model.set_view(PaneView::Trend, cx);
            #[allow(clippy::cast_possible_truncation)]
            let now = crate::views::now_ms() as i64;
            model.historian_set_range(connection, now - COMPARE_SPAN_MS, now, None, true, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(COMPARE_SETTLE).await;
                let _ = this.update(cx, |model, cx| {
                    model.historian_compare(connection, client, COMPARE_POINT, 0, cx);
                    if let Some(compare) = model
                        .historian
                        .states
                        .get_mut(&connection)
                        .and_then(|state| state.compare.as_mut())
                    {
                        compare.tolerance = COMPARE_TOLERANCE;
                    }
                    model.historian_show_compare(connection, cx);
                });
            })
            .detach();
        }
        _ => {}
    }
}

fn pane_of(model: &AppModel, connection: ConnectionId) -> Option<PaneId> {
    model
        .workspace
        .panes
        .iter()
        .find(|pane| pane.connection == connection)
        .map(|pane| pane.id)
}

/// The MTConnect, FANUC and SECS/GEM demos: a simulated machine side by side
/// with the client reading it, or the client's editor over them.
fn machine(
    model: &mut AppModel,
    demo: Option<(ConnectionId, ConnectionId)>,
    scenario: Scenario,
    editor: EditorKind,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    let Some((client, _simulator)) = demo else {
        return;
    };
    model.workspace.ui.inspector_open = false;
    if matches!(
        scenario,
        Scenario::MtconnectEditor | Scenario::FanucEditor | Scenario::SecsGemEditor
    ) {
        model.open_editor(editor, Some(client), window, cx);
    }
}

/// The BACnet demo: a simulated air handler and a client subscribed to it.
fn bacnet(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    let Some((client, simulator)) = model.start_bacnet_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend = BACNET_TREND.into_iter().collect();
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    match scenario {
        Scenario::BacnetPoints => {
            model.workspace.ui.inspector_open = false;
            if let Some(live) = model.live.get_mut(&client) {
                live.selected = Some(BACNET_SETPOINT);
            }
        }
        Scenario::BacnetTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::BacnetTraffic => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Traffic, cx);
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.set_view(pane, PaneView::Traffic);
            }
        }
        // The device picker, with the simulator answering its Who-Is. The
        // editor asks as it opens, maybe before the simulator listens: ask
        // again once it does.
        Scenario::BacnetDiscover => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::BacnetClient, None, window, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = this.update(cx, |model, cx| model.discover_bacnet(cx));
            })
            .detach();
        }
        // One client with a commandable point in the inspector.
        Scenario::BacnetCommand => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            if let Some(live) = model.live.get_mut(&client) {
                live.selected = Some(BACNET_SETPOINT);
            }
        }
        _ => {}
    }
}

/// The OPC UA demo: the plant server and a client browsing and monitoring it.
fn opcua(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    let Some((client, simulator)) = model.start_opcua_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend = (0..4).collect();
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    let plant = |key: &str| format!("ns={};s={key}", crate::model::opcua::PLANT_NAMESPACE_INDEX);
    match scenario {
        // The client alone: the browser open on the reactor with a variable picked, beside its
        // points.
        Scenario::OpcuaPoints => {
            model.workspace.ui.inspector_open = false;
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            let (parent, node) = (plant("Plant.Reactor"), plant("Plant.Reactor.AgitatorSpeed"));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |model, cx| model.select_node(client, parent, node, cx));
            })
            .detach();
        }
        Scenario::OpcuaTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        // The inventory export sheet: opened, then exporting to a temporary file.
        Scenario::OpcuaInventoryExport => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update_in(cx, |model, window, cx| {
                    model.open_inventory_export(client, "", window, cx);
                });
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let path = std::env::temp_dir().join("voltrus-demo-inventory.csv");
                let _ = this.update(cx, |model, cx| model.export_inventory_to(&path, cx));
            })
            .detach();
        }
        // The export sheet mid-walk, as a large server shows it (the demo plant is done in a
        // blink): the progress is set, not walked.
        Scenario::OpcuaInventoryProgress => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update_in(cx, |model, window, cx| {
                    model.open_inventory_export(client, "", window, cx);
                    if let Some(export) = model.inventory.export.as_mut() {
                        export.running = Some(vt_protocol::SessionId(u64::MAX));
                        export.progress = (18_342, 6, 4_115);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        // An exported inventory open offline: the reactor open, its temperature picked.
        Scenario::OpcuaInventoryOffline => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update_in(cx, |model, window, cx| {
                    model.open_inventory_export(client, "", window, cx);
                    model.set_inventory_format(
                        vt_engine::opcua::inventory::InventoryFormat::Json,
                        cx,
                    );
                    let path = std::env::temp_dir().join("Plant inventory.json");
                    model.export_inventory_to(&path, cx);
                });
                for _ in 0..40 {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    let written = this
                        .update(cx, |model, _| {
                            model
                                .inventory
                                .export
                                .as_ref()
                                .and_then(|export| export.outcome.clone())
                        })
                        .ok()
                        .flatten();
                    if let Some(Ok(written)) = written {
                        let _ = this.update(cx, |model, cx| {
                            model.open_inventory_file(std::path::Path::new(&written.path), cx);
                            let find = |model: &AppModel, id: &str| {
                                model.inventory.offline.as_ref().and_then(|offline| {
                                    offline
                                        .inventory
                                        .nodes
                                        .iter()
                                        .position(|node| node.node_id == id)
                                })
                            };
                            if let Some(node) = find(model, &plant("Plant.Reactor.Temperature")) {
                                model.select_offline_node(node, cx);
                            }
                        });
                        break;
                    }
                }
            })
            .detach();
        }
        // The tree's node menu on the reactor's temperature.
        Scenario::OpcuaNodeMenu => {
            model.workspace.ui.inspector_open = false;
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            let (reactor, temperature) =
                (plant("Plant.Reactor"), plant("Plant.Reactor.Temperature"));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |model, cx| {
                    let expanded = model
                        .opcua
                        .browsers
                        .get(&client)
                        .is_some_and(|browser| browser.expanded.contains(&reactor));
                    if !expanded {
                        model.toggle_node(client, &reactor, cx);
                    }
                });
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |model, cx| {
                    model.open_node_menu(
                        client,
                        reactor,
                        temperature,
                        gpui::point(gpui::px(250.0), gpui::px(290.0)),
                        cx,
                    );
                });
            })
            .detach();
        }
        // Variables added by nsu= id and by browse path, resolved by the server.
        Scenario::OpcuaAddByAddress => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                for address in [
                    "nsu=urn:voltrus:plant;s=Plant.Boiler.DrumLevel",
                    "/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Boiler/{urn:voltrus:plant}FeedwaterFlow",
                ] {
                    let _ = this.update(cx, |model, cx| {
                        model
                            .opcua
                            .address_input
                            .update(cx, |input, cx| input.set_text(address, cx));
                        model.add_by_address(client, cx);
                    });
                    cx.background_executor().timer(Duration::from_millis(800)).await;
                }
                // The next one typed, waiting in the field.
                let _ = this.update(cx, |model, cx| {
                    model.opcua.address_input.update(cx, |input, cx| {
                        input.set_text("/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Boiler/", cx);
                    });
                });
            })
            .detach();
        }
        // One client, the StartBatch method in the inspector, called once.
        Scenario::OpcuaMethod => {
            // The inspector beside the browser and points: the sidebar makes room.
            model.workspace.ui.sidebar_open = false;
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            let (parent, node) = (plant("Plant.Reactor"), plant("Plant.Reactor.StartBatch"));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |model, cx| {
                    model.select_node(client, parent, node, cx);
                    for (input, text) in model.opcua.arguments.iter().zip(["Pale ale", "500"]) {
                        input.update(cx, |input, cx| input.set_text(text, cx));
                    }
                });
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |model, cx| model.call_selected_method(cx));
            })
            .detach();
        }
        // A new client asking the server for its endpoints.
        Scenario::OpcuaEditor => {
            model.workspace.ui.inspector_open = false;
            let (host, port) = match model
                .workspace
                .connection(simulator)
                .map(|saved| &saved.spec)
            {
                Some(vt_protocol::SessionSpec::OpcuaServer(server)) => (server.host(), server.port),
                _ => (
                    vt_protocol::OpcuaServerSpec::default().host(),
                    vt_protocol::OPCUA_PORT,
                ),
            };
            model.open_editor(EditorKind::OpcuaClient, None, window, cx);
            if let Some(endpoint) = model
                .editor_mut()
                .map(|editor| editor.opcua.endpoint.clone())
            {
                let url = format!("opc.tcp://{host}:{port}");
                endpoint.update(cx, |input, cx| input.set_text(url, cx));
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = this.update(cx, |model, cx| model.discover_opcua(cx));
            })
            .detach();
        }
        _ => {}
    }
}

/// A point of the feeder plant the DNP3 demo plays, by key.
fn feeder_point(key: &str) -> Option<u32> {
    vt_engine::templates::find_dnp3("feeder")?
        .points
        .iter()
        .position(|point| point.key == key)
        .and_then(|index| u32::try_from(index).ok())
}

/// What the DNP3 demo trends: the three phase currents and active power.
const DNP3_TREND: [&str; 4] = ["i_a", "i_b", "i_c", "mw"];
/// Long enough for both sessions to run before the demo acts on them.
const DNP3_SETTLE: Duration = Duration::from_secs(2);

/// The DNP3 demo: a simulated distribution feeder and a master polling it.
fn dnp3(model: &mut AppModel, scenario: Scenario, window: &mut Window, cx: &mut Context<AppModel>) {
    let Some((client, simulator)) = model.start_dnp3_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend = DNP3_TREND
            .iter()
            .filter_map(|key| feeder_point(key))
            .collect();
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    let single = |model: &mut AppModel, cx: &mut Context<AppModel>| {
        if let Some(pane) = pane_of(model, simulator) {
            model.workspace.close_pane(pane);
        }
        if let Some(pane) = pane_of(model, client) {
            model.focus_pane(pane, cx);
        }
    };
    // What the demo does once the master is polling.
    let mut later: Option<vt_protocol::Dnp3Action> = None;
    match scenario {
        // Side by side, with a phase current the simulator takes offline:
        // the master reads it bad and the inspector shows its flags.
        Scenario::Dnp3Points => {
            if let Some(point) = feeder_point("i_b") {
                if let Some(live) = model.live.get_mut(&client) {
                    live.selected = Some(point);
                }
                later = Some(vt_protocol::Dnp3Action::SetOnline {
                    point,
                    online: false,
                });
            }
        }
        Scenario::Dnp3Trend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::Dnp3Traffic => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Traffic, cx);
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.set_view(pane, PaneView::Traffic);
            }
        }
        // The breaker's control in the inspector, tripped by select-before-operate.
        Scenario::Dnp3Control => {
            single(model, cx);
            if let Some(point) = feeder_point("breaker_cmd") {
                if let Some(live) = model.live.get_mut(&client) {
                    live.selected = Some(point);
                }
                later = Some(vt_protocol::Dnp3Action::Operate {
                    point,
                    operation: vt_protocol::Dnp3Operation::Crob(vt_protocol::Dnp3Crob::new(
                        vt_protocol::Dnp3CrobCode::Trip,
                    )),
                    mode: vt_protocol::Dnp3ControlMode::SelectBeforeOperate,
                });
            }
        }
        // The station card: indications, commands and a time sync's answer.
        Scenario::Dnp3Station => {
            single(model, cx);
            later = Some(vt_protocol::Dnp3Action::TimeSync);
        }
        Scenario::Dnp3Editor => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::Dnp3Master, Some(client), window, cx);
        }
        _ => {}
    }
    if let Some(action) = later {
        let target = if matches!(action, vt_protocol::Dnp3Action::SetOnline { .. }) {
            simulator
        } else {
            client
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DNP3_SETTLE).await;
            let _ = this.update(cx, |model, cx| model.dnp3_action(target, action, cx));
        })
        .detach();
    }
}

/// Points of the drive to trend: current, torque, temperature and frequency.
const ENIP_TREND: [u32; 4] = [2, 3, 6, 1];
/// The drive's speed reference, a setpoint the speed follows.
const ENIP_SETPOINT: u32 = 11;

/// The EtherNet/IP demo: a simulated motor drive and a client reading it.
fn enip(model: &mut AppModel, scenario: Scenario, window: &mut Window, cx: &mut Context<AppModel>) {
    let Some((client, simulator)) = model.start_enip_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend = ENIP_TREND.into_iter().collect();
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    match scenario {
        Scenario::EnipPoints => {
            model.workspace.ui.inspector_open = false;
            if let Some(live) = model.live.get_mut(&client) {
                live.selected = Some(ENIP_SETPOINT);
            }
        }
        Scenario::EnipTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::EnipTraffic => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Traffic, cx);
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.set_view(pane, PaneView::Traffic);
            }
        }
        // The device picker, with the adapter answering ListIdentity. The
        // editor asks as it opens, maybe before the adapter listens: ask
        // again once it does.
        Scenario::EnipDiscover => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::EnipClient, None, window, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = this.update(cx, |model, cx| model.discover_enip(cx));
            })
            .detach();
        }
        // One client with an explicit message answered in the inspector:
        // the adapter's input assembly, every tag's value as bytes.
        Scenario::EnipMessage => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            let request = [
                (model.cip.service.clone(), "0x0E"),
                (model.cip.class.clone(), "0x04"),
                (model.cip.instance.clone(), "100"),
                (model.cip.attribute.clone(), "3"),
            ];
            for (input, text) in request {
                input.update(cx, |input, cx| input.set_text(text, cx));
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = this.update(cx, |model, cx| model.dispatch_cip_request(cx));
            })
            .detach();
        }
        _ => {}
    }
}
/// What the serial demo trends: the analyser's temperature, dissolved
/// oxygen, pH and turbidity, named as its lines name them.
const SERIAL_TREND: [&str; 4] = ["Temperature", "Dissolved_Oxygen", "pH", "Turbidity"];
/// Lines become points as the device prints them: pick by name then.
const SERIAL_SETTLE: Duration = Duration::from_millis(2500);

/// The serial demo: an ABB water analyser printing on a virtual port and a
/// monitor reading it, with commands typed at the device.
fn serial(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    let Some((client, simulator)) = model.start_serial_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    match scenario {
        Scenario::SerialTerminal | Scenario::SerialHex => {
            model.workspace.ui.inspector_open = false;
            if let Some(live) = model.live.get_mut(&client) {
                live.terminal.hex = scenario == Scenario::SerialHex;
            }
        }
        Scenario::SerialTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        // The monitor's points with its line settings and macros beside.
        Scenario::SerialPoints => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            model.set_view(PaneView::Points, cx);
        }
        // The port picker, listing the analyser's virtual port.
        Scenario::SerialEditor => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::SerialMonitor, None, window, cx);
        }
        // The device's side: what it printed and the commands it took.
        Scenario::SerialSimulator => {
            if let Some(pane) = pane_of(model, client) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, simulator) {
                model.focus_pane(pane, cx);
            }
            model.set_view(PaneView::Traffic, cx);
        }
        _ => {}
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(SERIAL_SETTLE).await;
        let _ = this.update(cx, |model, cx| {
            // Help, then hold the temperature: the device answers both.
            model.run_serial_macro(client, 1, cx);
            model.run_serial_macro(client, 2, cx);
            if let Some(console) = model.serial_consoles.get(&client) {
                console
                    .input
                    .update(cx, |input, cx| input.set_text("RATE 250", cx));
            }
            if let Some(live) = model.live.get_mut(&client) {
                live.trend = SERIAL_TREND
                    .iter()
                    .filter_map(|name| {
                        live.points
                            .iter()
                            .position(|point| point.name == *name)
                            .and_then(|index| u32::try_from(index).ok())
                    })
                    .collect();
            }
            cx.notify();
        });
    })
    .detach();
}

/// What the CAN demo trends: engine speed, coolant temperature, generator
/// power and the battery's state of charge, by their DBC names.
const CAN_TREND: [&str; 4] = ["EngineSpeed", "CoolantTemp", "ActivePower", "SOC"];
/// The signal the CAN inspector scenario shows.
const CAN_SELECTED: &str = "EngineSpeed";
/// Signals are points once their messages arrive: pick by name then.
const CAN_SETTLE: Duration = Duration::from_millis(2500);

/// The CAN demo: a simulated genset on a virtual bus and a client decoding
/// it with the simulator's DBC.
fn can(model: &mut AppModel, scenario: Scenario, window: &mut Window, cx: &mut Context<AppModel>) {
    let Some((client, simulator)) = model.start_can_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    let alone = |model: &mut AppModel, cx: &mut Context<AppModel>| {
        if let Some(pane) = pane_of(model, simulator) {
            model.workspace.close_pane(pane);
        }
        if let Some(pane) = pane_of(model, client) {
            model.focus_pane(pane, cx);
        }
    };
    match scenario {
        Scenario::CanPoints => model.workspace.ui.inspector_open = false,
        Scenario::CanTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::CanTraffic => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Traffic, cx);
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.set_view(pane, PaneView::Traffic);
            }
        }
        // One client with a signal in the inspector and a DBC command typed
        // into the send card.
        Scenario::CanInspector => {
            alone(model, cx);
            model.fill_can_message("ThrottleCommand".into(), "Throttle=60".into(), cx);
        }
        // The client's editor: the virtual bus the simulator plays on, the
        // bit rates and the DBC.
        Scenario::CanEditor => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::CanClient, Some(client), window, cx);
        }
        _ => {}
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(CAN_SETTLE).await;
        let _ = this.update(cx, |model, cx| {
            let find = |model: &AppModel, name: &str| {
                model.live.get(&client).and_then(|live| {
                    live.points
                        .iter()
                        .position(|point| point.name == name)
                        .and_then(|index| u32::try_from(index).ok())
                })
            };
            let trend: Vec<u32> = CAN_TREND
                .iter()
                .filter_map(|name| find(model, name))
                .collect();
            let selected = find(model, CAN_SELECTED);
            if let Some(live) = model.live.get_mut(&client) {
                live.trend = trend.into_iter().collect();
            }
            if scenario == Scenario::CanInspector
                && let Some(point) = selected
            {
                model.select_point(client, point, cx);
            }
            cx.notify();
        });
    })
    .detach();
}

/// How long the CFX demo line runs before a scenario acts: boards through every station.
const CFX_SETTLE: Duration = Duration::from_millis(12_000);
/// The simulator's "Send a broken message" control.
const CFX_BROKEN: u32 = 7;

/// The IPC-CFX demo: a simulated SMT line and a client on its line view.
fn cfx(model: &mut AppModel, scenario: Scenario, window: &mut Window, cx: &mut Context<AppModel>) {
    let encrypted = matches!(
        scenario,
        Scenario::CfxTls | Scenario::CfxTlsEditor | Scenario::CfxCertEditor
    );
    let Some((client, simulator)) = model.start_cfx_demo(encrypted, cx) else {
        return;
    };
    let alone = |model: &mut AppModel, cx: &mut Context<AppModel>| {
        if let Some(pane) = pane_of(model, simulator) {
            model.workspace.close_pane(pane);
        }
        if let Some(pane) = pane_of(model, client) {
            model.focus_pane(pane, cx);
        }
    };
    match scenario {
        Scenario::CfxLine => model.workspace.ui.inspector_open = false,
        Scenario::CfxRequest => {
            alone(model, cx);
            model.workspace.ui.inspector_open = true;
        }
        Scenario::CfxInvalid => {
            alone(model, cx);
            model.workspace.ui.inspector_open = false;
        }
        Scenario::CfxTrend => {
            alone(model, cx);
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::CfxEditor | Scenario::CfxCertEditor => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::CfxClient, Some(client), window, cx);
        }
        Scenario::CfxTls => model.workspace.ui.inspector_open = false,
        Scenario::CfxTlsEditor => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::CfxSimulator, Some(simulator), window, cx);
        }
        _ => {}
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(CFX_SETTLE).await;
        let _ = this.update(cx, |model, cx| match scenario {
            Scenario::CfxRequest => {
                model
                    .cfx
                    .target
                    .update(cx, |input, cx| input.set_text("LINE1.SMT.REFLOW01", cx));
                model.cfx_request(
                    client,
                    vt_protocol::CfxRequestKind::GetEndpointInformation,
                    cx,
                );
            }
            Scenario::CfxInvalid => {
                model.cfx_send_broken(simulator, CFX_BROKEN, cx);
                model.cfx_filter(client, crate::model::cfx::Filter::Problems, cx);
            }
            Scenario::CfxTrend => {
                if let Some(live) = model.live.get_mut(&client) {
                    // Each station's OEE and cycle.
                    live.trend = live
                        .points
                        .iter()
                        .filter(|point| {
                            point.name.ends_with("› OEE") || point.name.ends_with("› Cycle")
                        })
                        .map(|point| point.id)
                        .collect();
                }
                cx.notify();
            }
            _ => {}
        });
    })
    .detach();
}

/// Tags of the motor drive to trend: speed, current, winding temperature
/// and power.
const S7_TREND: [u32; 4] = [0, 1, 2, 4];
/// The motor drive's speed setpoint, a writable Real in DB1.
const S7_SETPOINT: u32 = 9;

/// The S7 demo: a simulated S7-1500 motor drive and a client reading it.
fn s7(model: &mut AppModel, scenario: Scenario, window: &mut Window, cx: &mut Context<AppModel>) {
    let Some((client, simulator)) = model.start_s7_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend = S7_TREND.into_iter().collect();
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    let alone = |model: &mut AppModel, cx: &mut Context<AppModel>| {
        if let Some(pane) = pane_of(model, simulator) {
            model.workspace.close_pane(pane);
        }
        if let Some(pane) = pane_of(model, client) {
            model.focus_pane(pane, cx);
        }
    };
    match scenario {
        Scenario::S7Points => model.workspace.ui.inspector_open = false,
        Scenario::S7Trend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::S7Traffic => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Traffic, cx);
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.set_view(pane, PaneView::Traffic);
            }
        }
        // The CPU's identity, mode, diagnostic buffer and blocks, full width.
        Scenario::S7Plc => {
            model.workspace.ui.inspector_open = false;
            alone(model, cx);
            model.set_view(PaneView::Device, cx);
        }
        // One client with its setpoint in the inspector, a value typed in.
        Scenario::S7Write => {
            alone(model, cx);
            model.select_point(client, S7_SETPOINT, cx);
            model
                .write_input
                .update(cx, |input, cx| input.set_text("1480", cx));
        }
        Scenario::S7Editor => {
            model.workspace.ui.inspector_open = false;
            model.open_editor(EditorKind::S7Client, Some(client), window, cx);
        }
        _ => {}
    }
}

/// What the NATS demo trends: subjects of the inverter, which carry their
/// units in a header.
const NATS_TREND: [&str; 4] = [
    "plant.inverter.dc_power",
    "plant.inverter.ac_power",
    "plant.inverter.ac_frequency",
    "plant.inverter.temperature",
];
/// The point the NATS inspector scenario shows.
const NATS_SELECTED: &str = "plant.inverter.ac_power";
/// Subjects are points once their first messages arrive; the client's
/// JetStream streams come right after it connects.
const NATS_SETTLE: Duration = Duration::from_secs(2);

/// The NATS demo: an inverter on a simulated NATS server with JetStream and
/// a client subscribed to it.
fn nats(model: &mut AppModel, scenario: Scenario, cx: &mut Context<AppModel>) {
    let Some((client, simulator)) = model.start_nats_demo(cx) else {
        return;
    };
    if let Some(live) = model.live.get_mut(&client) {
        live.trend_window_ms = TREND_WINDOW_MS;
    }
    match scenario {
        Scenario::NatsTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
        }
        Scenario::NatsTraffic => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Traffic, cx);
        }
        // One client with the inspector: a request and its reply, or the
        // JetStream browser.
        Scenario::NatsInspector | Scenario::NatsJetstream => {
            if let Some(pane) = pane_of(model, simulator) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, client) {
                model.focus_pane(pane, cx);
            }
            model.workspace.ui.inspector_open = true;
        }
        _ => model.workspace.ui.inspector_open = false,
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(NATS_SETTLE).await;
        let _ = this.update(cx, |model, cx| {
            let Some(live) = model.live.get(&client) else {
                return;
            };
            let find = |name: &str| {
                live.points
                    .iter()
                    .position(|point| point.name == name)
                    .and_then(|index| u32::try_from(index).ok())
            };
            let trend = NATS_TREND.iter().filter_map(|name| find(name)).collect();
            let selected = find(NATS_SELECTED);
            if let Some(live) = model.live.get_mut(&client) {
                live.trend = trend;
            }
            match scenario {
                Scenario::NatsInspector => {
                    if let Some(point) = selected {
                        model.select_point(client, point, cx);
                    }
                    model
                        .nats
                        .subject
                        .update(cx, |input, cx| input.set_text("plant.inverter.get", cx));
                    model.send_nats_request(cx);
                }
                Scenario::NatsJetstream => {
                    let stream = vt_protocol::NatsServerSpec::default().stream_name();
                    model.nats_toggle_stream(client, stream.clone(), cx);
                    model.nats_fetch(
                        client,
                        stream,
                        vt_protocol::NatsServerSpec::CONSUMER.to_owned(),
                        cx,
                    );
                }
                _ => {}
            }
            cx.notify();
        });
    })
    .detach();
}

/// What the BLE demo trends and selects, by point name.
const BLE_MONITOR_TREND: [&str; 2] = ["Heart Rate Measurement", "Battery Level"];
const BLE_SENSOR_TREND: [&str; 2] = ["Temperature", "Humidity"];
const BLE_SELECTED: &str = "Setpoint";
/// Points exist once the simulated peripherals are connected and browsed.
const BLE_SETTLE: Duration = Duration::from_secs(2);

/// The BLE demo: a simulated heart rate monitor and environment sensor, or
/// the editor scanning the simulated adapter.
fn ble(model: &mut AppModel, scenario: Scenario, window: &mut Window, cx: &mut Context<AppModel>) {
    if scenario == Scenario::BleScan {
        model.workspace.ui.inspector_open = false;
        model.ble.adapter = vt_protocol::BleAdapter::Simulated;
        model.open_editor(EditorKind::BleClient, None, window, cx);
        return;
    }
    let Some((monitor, sensor)) = model.start_ble_demo(cx) else {
        return;
    };
    for connection in [monitor, sensor] {
        if let Some(live) = model.live.get_mut(&connection) {
            live.trend_window_ms = TREND_WINDOW_MS;
        }
    }
    match scenario {
        Scenario::BleTrend => {
            model.workspace.ui.inspector_open = false;
            model.set_view(PaneView::Trend, cx);
            if let Some(pane) = pane_of(model, sensor) {
                model.workspace.set_view(pane, PaneView::Trend);
            }
        }
        // The sensor alone, its setpoint in the inspector.
        Scenario::BleInspector => {
            if let Some(pane) = pane_of(model, monitor) {
                model.workspace.close_pane(pane);
            }
            if let Some(pane) = pane_of(model, sensor) {
                model.focus_pane(pane, cx);
            }
        }
        _ => model.workspace.ui.inspector_open = false,
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(BLE_SETTLE).await;
        let _ = this.update(cx, |model, cx| {
            let find = |model: &AppModel, connection: ConnectionId, name: &str| {
                model.live.get(&connection).and_then(|live| {
                    live.points
                        .iter()
                        .position(|point| point.name == name)
                        .and_then(|index| u32::try_from(index).ok())
                })
            };
            let monitor_trend = BLE_MONITOR_TREND
                .into_iter()
                .filter_map(|name| find(model, monitor, name))
                .collect();
            let sensor_trend = BLE_SENSOR_TREND
                .into_iter()
                .filter_map(|name| find(model, sensor, name))
                .collect();
            let heart_rate = find(model, monitor, BLE_MONITOR_TREND[0]);
            let setpoint = find(model, sensor, BLE_SELECTED);
            if let Some(live) = model.live.get_mut(&monitor) {
                live.trend = monitor_trend;
                live.selected = heart_rate;
            }
            if let Some(live) = model.live.get_mut(&sensor) {
                live.trend = sensor_trend;
            }
            if scenario == Scenario::BleInspector
                && let Some(point) = setpoint
            {
                model.select_point(sensor, point, cx);
                model
                    .write_input
                    .update(cx, |input, cx| input.set_text("23.5", cx));
                model
                    .ble
                    .data
                    .update(cx, |input, cx| input.set_text("00 00 BC 41", cx));
            }
            cx.notify();
        });
    })
    .detach();
}

/// A subscriber's synced connections: two private ones, two a teammate
/// shares (one still needing its password here) and one shared by this
/// account. Nothing is sent: the account is a preview.
fn synced(model: &mut AppModel, scenario: Scenario, cx: &mut Context<AppModel>) {
    use vt_app_core::cloud::CloudLink;
    use vt_protocol::{
        ModbusMasterSpec, MqttClientSpec, OpcuaClientSpec, S7ClientSpec, SessionSpec,
    };
    use vt_store::account::{AccountState, Team};

    const TEAM: &str = "8d6f0c1e-team-plant-crew";
    let lapsed = scenario == Scenario::SyncLapsed;
    let user = AccountState {
        email: "you@example.com".to_owned(),
        user_id: "u1".to_owned(),
        teams: vec![
            Team {
                id: TEAM.to_owned(),
                name: "Plant crew".to_owned(),
                role: "member".to_owned(),
            },
            Team {
                id: "2b7e-team-commissioning".to_owned(),
                name: "Commissioning".to_owned(),
                role: "owner".to_owned(),
            },
        ],
        ..AccountState::default()
    };
    model.licensing.preview_cloud(user, !lapsed);
    let workspace = &mut model.workspace;
    let link = |id: &str, owner: bool| CloudLink {
        id: id.to_owned(),
        version: 3,
        synced: 0,
        owner,
        can_edit: owner,
        listed: true,
    };
    let mut add = |name: &str, spec: SessionSpec, team: bool, owner: bool, secret: bool| {
        let id = workspace.add_connection(name, spec);
        if let Some(saved) = workspace.connections.iter_mut().find(|c| c.id == id) {
            saved.cloud = Some(link(&format!("profile-{}", id.0), owner));
            saved.team = team.then(|| TEAM.to_owned());
            saved.needs_secret = secret;
        }
        // Synced as they are now: nothing to upload.
        let out = workspace.outgoing();
        if let Some(out) = out.iter().find(|out| out.connection == id)
            && let Some(saved) = workspace.connections.iter_mut().find(|c| c.id == id)
            && let Some(link) = saved.cloud.as_mut()
        {
            link.synced = out.fingerprint;
        }
        id
    };
    let boiler = add(
        "Boiler room PLC",
        SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        false,
        true,
        false,
    );
    add(
        "Packaging line S7",
        SessionSpec::S7Client(S7ClientSpec::default()),
        false,
        true,
        false,
    );
    add(
        "Reactor OPC UA",
        SessionSpec::OpcuaClient(OpcuaClientSpec::default()),
        true,
        false,
        false,
    );
    add(
        "Site broker",
        SessionSpec::MqttClient(MqttClientSpec {
            host: "broker.plant.local".into(),
            username: "line3".into(),
            ..MqttClientSpec::default()
        }),
        true,
        false,
        true,
    );
    add(
        "Chiller plant",
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            poll_ms: 2000,
            ..ModbusMasterSpec::default()
        }),
        true,
        true,
        false,
    );
    model.workspace.open(boiler);
    model.workspace.ui.inspector_open = false;
    if lapsed {
        return;
    }
    model.sync.synced_at = Some(1);
    if scenario == Scenario::SettingsSyncOff {
        return;
    }
    if scenario == Scenario::SyncDontSync {
        // One already kept on this computer, and the menu of a private one.
        let bench = model.workspace.add_connection(
            "Test bench (laptop only)",
            SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        );
        model.workspace.keep_local(bench, true);
    }
    // The menu of a connection this account made: share it with a team, or
    // keep it on this computer.
    model.open_connection_menu(boiler, gpui::point(gpui::px(150.0), gpui::px(160.0)), cx);
}

/// Voltrus Remote sites of a subscriber and a team, one joined here, with
/// a Modbus device behind it. Nothing is sent: the account is a preview and
/// the join steps are the console's, canned.
fn remote_sites(model: &mut AppModel, scenario: Scenario, cx: &mut Context<AppModel>) {
    use vt_app_core::remote::{JoinSteps, JoinedSite, Site};
    use vt_protocol::{ModbusMasterSpec, SessionSpec};
    use vt_store::account::{AccountState, Team};

    const TEAM: &str = "8d6f0c1e-team-plant-crew";
    let lapsed = scenario == Scenario::RemoteLapsed;
    let user = AccountState {
        teams: vec![Team {
            id: TEAM.to_owned(),
            name: "Plant crew".to_owned(),
            role: "member".to_owned(),
        }],
        ..preview_user()
    };
    model.licensing.preview_cloud(user, !lapsed);
    let site = |id: &str, name: &str, team: bool, subnets: &[&str], server: &str| Site {
        id: id.to_owned(),
        name: name.to_owned(),
        team_id: team.then(|| TEAM.to_owned()),
        login_server: format!("https://{server}"),
        dashboard_url: Some(format!("https://{}", server.replacen("hs.", "remote.", 1))),
        subnets: subnets.iter().map(|s| (*s).to_owned()).collect(),
        notes: None,
    };
    let plant_a = site(
        "site-plant-a",
        "Plant A gateway",
        false,
        &["192.168.10.0/24"],
        "hs.plant-a.example.com",
    );
    model.workspace.remote_joined = vec![JoinedSite {
        id: plant_a.id.clone(),
        name: plant_a.name.clone(),
        subnets: plant_a.subnets.clone(),
    }];
    let device = model.workspace.add_connection(
        "Filler line PLC",
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: vt_protocol::ModbusLink::Tcp {
                host: "192.168.10.21".into(),
                port: 502,
            },
            ..ModbusMasterSpec::default()
        }),
    );
    model.workspace.add_connection(
        "Bench meter",
        SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
    );
    model.workspace.open(device);
    model.workspace.ui.inspector_open = false;
    if lapsed {
        return;
    }
    let line_3 = site(
        "site-line-3",
        "Line 3 cabinet",
        true,
        &["10.20.30.0/24"],
        "hs.line3.example.com",
    );
    model.remote.listed(vec![
        plant_a,
        line_3.clone(),
        site(
            "site-warehouse",
            "Warehouse cold store",
            true,
            &["172.16.4.0/24"],
            "hs.coldstore.example.com",
        ),
    ]);
    model.remote.begin_join(&line_3.id);
    let server = line_3.login_server.clone();
    model.remote.fetched(
        &line_3.id,
        Ok(JoinSteps {
            command: format!(
                "tailscale up --login-server={server} --authkey=<ENROLMENT_KEY> --accept-routes"
            ),
            steps: vec![
                "Install the Tailscale client on this computer.".into(),
                "Ask an admin of this Voltrus Remote install for an engineer-laptop enrolment key \
                 (Remote dashboard: Add engineer laptop)."
                    .into(),
                "Run the command with the key in place of <ENROLMENT_KEY>.".into(),
            ],
            limits: vec![
                "Voltrus cannot issue this key: only an admin of the install holds the \
                 control-api token."
                    .into(),
                "Enrolment keys are single-use and expire (30 minutes by default).".into(),
            ],
            needs_key: true,
        }),
    );
    model.open_remote_site(line_3.id, gpui::point(gpui::px(150.0), gpui::px(330.0)), cx);
}

/// The signed-in account the previews show; nothing is sent.
fn preview_user() -> vt_store::account::AccountState {
    vt_store::account::AccountState {
        email: "you@example.com".to_owned(),
        user_id: "u1".to_owned(),
        ..vt_store::account::AccountState::default()
    }
}

/// The register library in a new Modbus connection's editor, from the
/// snapshot built in (no network in a demo).
fn library(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    if scenario == Scenario::LibraryCommunity {
        model.licensing.preview_community();
        model.apply_licence(Licence::Expired, cx);
        model.close_licence_sheet(window, cx);
    }
    model.workspace.ui.inspector_open = false;
    model.open_register_library(window, cx);
    let query = match scenario {
        Scenario::Library => "schneider",
        _ => "eastron",
    };
    let search = model.library_panel_mut().map(|panel| panel.search.clone());
    if let Some(search) = search {
        search.update(cx, |input, cx| input.set_text(query, cx));
    }
    if matches!(
        scenario,
        Scenario::LibraryPreview | Scenario::LibraryApplied | Scenario::LibraryCommunity
    ) {
        model.library_select("eastron/sdm630", cx);
    }
    if scenario == Scenario::LibraryApplied {
        model.add_library_as_connection(window, cx);
    }
}

/// A power meter's Modbus editor on the AI register map, answered from the
/// canned console reply the tests use. Nothing is sent: the account is a
/// preview.
fn register_map(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    use vt_protocol::{ModbusLink, ModbusMasterSpec, SessionSpec};
    use vt_store::account::AccountState;
    use vt_store::ai::RegisterMapAnswer;

    use crate::model::register_map::RegisterMapPanel;

    let subscribed = scenario == Scenario::RegisterMap;
    let user = AccountState {
        email: "you@example.com".to_owned(),
        user_id: "u1".to_owned(),
        ..AccountState::default()
    };
    model.licensing.preview_cloud(user, subscribed);
    model.workspace.ai_consent = vt_store::ai::CONSENT_VERSION;
    let meter = model.workspace.add_connection(
        "Main incomer meter",
        SessionSpec::ModbusMaster(ModbusMasterSpec {
            link: ModbusLink::Tcp {
                host: "10.20.1.31".into(),
                port: 502,
            },
            ..ModbusMasterSpec::default()
        }),
    );
    model.workspace.open(meter);
    model.workspace.ui.inspector_open = false;
    model.open_editor(EditorKind::Master, Some(meter), window, cx);
    if !subscribed {
        return;
    }
    let reply =
        RegisterMapAnswer::parse(include_str!("../../vt-store/fixtures/ai-register-map.json"))
            .unwrap_or_default();
    let mut panel = RegisterMapPanel::preview("Schneider Electric", "PM5560", reply, window, cx);
    panel.manual = "Address  Name            Type     Unit\n\
                    3028     Voltage L1-N    Float32  V\n\
                    3030     Voltage L2-N    Float32  V\n\
                    3032     Voltage L3-N    Float32  V\n\
                    3110     Frequency       UInt16   x0.01 Hz\n\
                    2700     Active energy   Int32    kWh"
        .to_owned();
    if let Some(editor) = model.editor_mut() {
        editor.register_map = Some(Box::new(panel));
    }
}

/// Type `address` into the review sheet's first address field.
fn type_review_address(model: &mut AppModel, address: &str, cx: &mut Context<AppModel>) {
    let input = model
        .assistant
        .review
        .as_ref()
        .and_then(|review| review.addresses.first())
        .map(|(_, input)| input.clone());
    if let Some(input) = input {
        input.update(cx, |input, cx| input.set_text(address.to_owned(), cx));
    }
}

/// The demo plant's client, and the assistant asking to write 4.5 kW to its
/// first writable point once the points are in: the write runs through the
/// inspector's own path and waits in the confirmation sheet.
fn assistant_write(
    model: &mut AppModel,
    sheet: bool,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    let Some((client, _)) = model.start_demo_plant(cx) else {
        return;
    };
    model.workspace.ui.inspector_open = false;
    cx.spawn_in(window, async move |this, cx| {
        for _ in 0..40 {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let done = this
                .update_in(cx, |model, window, cx| {
                    let Some(point) = model
                        .live
                        .get(&client)
                        .and_then(|live| live.points.iter().find(|info| info.writable))
                        .map(|info| info.id)
                    else {
                        return false;
                    };
                    model.workspace.open(client);
                    model.select_point(client, point, cx);
                    model
                        .write_input
                        .update(cx, |input, cx| input.set_text("4.5", cx));
                    model.act_for_assistant(
                        "write_point",
                        |model, window, cx| model.write_selected(window, cx),
                        window,
                        cx,
                    );
                    if sheet && let Some(first) = model.assistant.gate.pending().first() {
                        model.open_confirm(first.id, cx);
                    }
                    true
                })
                .unwrap_or(true);
            if done {
                break;
            }
        }
    })
    .detach();
}

/// Recorded chat turns for the chat screenshot: no network.
struct RecordedTurns(std::sync::Mutex<Vec<String>>);

impl vt_assist::chat::TurnService for RecordedTurns {
    fn turn(&self, _request: &serde_json::Value) -> Result<String, String> {
        let mut answers = self.0.lock().map_err(|_| "poisoned".to_owned())?;
        if answers.is_empty() {
            return Err("no more recorded answers".into());
        }
        Ok(answers.remove(0))
    }
}

fn assistant_chat(model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>) {
    let Some((client, _)) = model.start_demo_plant(cx) else {
        return;
    };
    model.workspace.ui.inspector_open = false;
    let id = format!("conn-{}", client.0);
    let event = |name: &str, data: serde_json::Value| format!("event: {name}\ndata: {data}\n\n");
    let answers = vec![
        [
            event("start", serde_json::json!({})),
            event("text", serde_json::json!({ "delta": "Opening the inverter and its trend." })),
            event("tool_call", serde_json::json!({ "id": "t1", "name": "open_connection", "arguments": { "id": id } })),
            event("tool_call", serde_json::json!({ "id": "t2", "name": "show_view", "arguments": { "id": id, "view": "trend" } })),
            event("done", serde_json::json!({ "stop_reason": "tool_use" })),
        ]
        .concat(),
        [
            event("text", serde_json::json!({ "delta": "The inverter's trend is open. AC power follows DC power with the usual conversion loss; the grid frequency holds at 50 Hz." })),
            event("done", serde_json::json!({ "stop_reason": "end_turn" })),
        ]
        .concat(),
    ];
    model.set_turn_service(std::sync::Arc::new(RecordedTurns(std::sync::Mutex::new(
        answers,
    ))));
    model.open_assistant(window, cx);
    let input = model.assistant.input.clone();
    if let Some(input) = input {
        input.update(cx, |input, cx| {
            input.set_text("Chart the inverter's power", cx)
        });
    }
    model.submit_chat(window, cx);
}

/// The demo plant and a question whose answer reads its points: the chat
/// waits for the consent card before anything is read.
fn assistant_chat_consent(model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>) {
    let Some((client, _)) = model.start_demo_plant(cx) else {
        return;
    };
    model.workspace.ui.inspector_open = false;
    model.workspace.ai_chat_consent = 0;
    let id = format!("conn-{}", client.0);
    let event = |name: &str, data: serde_json::Value| format!("event: {name}\ndata: {data}\n\n");
    let answers = vec![
        [
            event("start", serde_json::json!({})),
            event(
                "text",
                serde_json::json!({ "delta": "Let me read the inverter's values." }),
            ),
            event(
                "tool_call",
                serde_json::json!({ "id": "t1", "name": "read_points", "arguments": { "id": id } }),
            ),
            event("done", serde_json::json!({ "stop_reason": "tool_use" })),
        ]
        .concat(),
    ];
    model.set_turn_service(std::sync::Arc::new(RecordedTurns(std::sync::Mutex::new(
        answers,
    ))));
    model.open_assistant(window, cx);
    let input = model.assistant.input.clone();
    if let Some(input) = input {
        input.update(cx, |input, cx| {
            input.set_text("Why is the inverter's AC power low?", cx)
        });
    }
    model.submit_chat(window, cx);
}

/// The demo plant, and a second client of its simulator with a long name,
/// added but not connected: its toast stays up for the screenshot.
fn toast_long(model: &mut AppModel, cx: &mut Context<AppModel>) {
    model.workspace.ui.inspector_open = false;
    let Some((client, _)) = model.start_demo_plant(cx) else {
        return;
    };
    let Some(spec) = model
        .workspace
        .connection(client)
        .map(|saved| saved.spec.clone())
    else {
        return;
    };
    let id = model.workspace.add_connection(TOAST_LONG_NAME, spec);
    model.open_connection(id, cx);
    model.show_toast_for(
        format!("Added “{TOAST_LONG_NAME}” with 14 points."),
        false,
        Some(crate::model::ToastAction::Connect(id)),
        Duration::from_secs(3600),
        cx,
    );
}

/// A connection name longer than any toast is wide.
pub const TOAST_LONG_NAME: &str =
    "eastron-sdm630-three-phase-energy-meter-holding-registers (line 4, panel MCC-2)";

/// Three simulators on this computer, as in the launch film's scan: the line 3 PLC, the plant's
/// OPC UA server and the gateway's broker; then the scan sheet scanning 127.0.0.1.
fn network_scan(model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>) {
    use vt_protocol::{MqttBrokerSpec, OpcuaServerSpec, S7ServerSpec, SessionSpec};

    // S7's own port needs privileges on Linux; macOS and Windows give it.
    let s7_port = vt_protocol::S7_SIM_PORT;
    let simulators = [
        (
            "Line 3 PLC",
            SessionSpec::S7Server(S7ServerSpec {
                port: s7_port,
                ..S7ServerSpec::default()
            }),
        ),
        (
            "Plant OPC UA server",
            SessionSpec::OpcuaServer(OpcuaServerSpec::default()),
        ),
        (
            "Gateway broker",
            SessionSpec::MqttBroker(MqttBrokerSpec::default()),
        ),
    ];
    for (name, spec) in simulators {
        let id = model.workspace.add_connection(name, spec);
        model.connect(id, cx);
    }
    model.workspace.ui.inspector_open = false;
    model.open_scan(window, cx);
    if let Some(field) = model.scan.range.clone() {
        field.update(cx, |field, cx| field.set_text("127.0.0.1", cx));
    }
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(Duration::from_secs(2)).await;
        let _ = this.update(cx, |model, cx| model.start_scan(cx));
    })
    .detach();
}

/// The hardware lab's drawing (QElectroTech): S1–S3 and the E-stop on I0.0–I0.3, lamps H1–H3
/// on Q0.0–Q0.2.
const LAB_DRAWING: &[u8] =
    include_bytes!("../../../../../crates/mt-drawings/tests/fixtures/voltrus-lab.qet");

/// The drawing sheet on the lab drawing; compared with a PLC whose tags have drifted: one input
/// renamed, the E-stop moved to I0.4, lamp H3 never added, a spare lamp and a level input the
/// drawing doesn't show, and a marker word that isn't I/O.
fn drawings(
    model: &mut AppModel,
    scenario: Scenario,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    use vt_protocol::{S7Address, S7ClientSpec, S7TagSpec, S7Type, SessionSpec};

    let path = std::env::temp_dir().join("voltrus-lab.qet");
    if std::fs::write(&path, LAB_DRAWING).is_err() {
        return;
    }
    model.workspace.ui.inspector_open = false;
    let tag = |name: &str, address: &str, data_type: S7Type| {
        address.parse::<S7Address>().ok().map(|address| S7TagSpec {
            name: name.into(),
            address,
            data_type,
            unit: String::new(),
        })
    };
    let lab_tags: Vec<S7TagSpec> = [
        tag("S1", "I0.0", S7Type::Bool),
        tag("S2", "I0.1", S7Type::Bool),
        tag("AUTO_MAN", "I0.2", S7Type::Bool),
        tag("S0", "I0.4", S7Type::Bool),
        tag("H1", "Q0.0", S7Type::Bool),
        tag("H2", "Q0.1", S7Type::Bool),
        tag("SPARE_LAMP", "Q0.5", S7Type::Bool),
        tag("TANK_LEVEL", "IW64", S7Type::Int),
        tag("CYCLES", "MW10", S7Type::Int),
    ]
    .into_iter()
    .flatten()
    .collect();
    let client = match scenario {
        Scenario::DrawingsCompare => {
            let Some((client, simulator)) = model.start_s7_demo(cx) else {
                return;
            };
            if let Some(saved) = model.workspace.connection(client)
                && let SessionSpec::S7Client(spec) = saved.spec.clone()
            {
                model.workspace.update_connection(
                    client,
                    "Lab PLC (S7-1200)".into(),
                    SessionSpec::S7Client(S7ClientSpec {
                        tags: lab_tags,
                        ..spec
                    }),
                );
                model.connect(client, cx);
            }
            if let Some(pane) = model
                .workspace
                .panes
                .iter()
                .find(|pane| pane.connection == simulator)
                .map(|pane| pane.id)
            {
                model.workspace.close_pane(pane);
            }
            Some(client)
        }
        _ => {
            let client = model.workspace.add_connection(
                "Lab PLC (S7-1200)",
                SessionSpec::S7Client(S7ClientSpec {
                    host: "192.168.50.30".into(),
                    tags: lab_tags,
                    ..S7ClientSpec::default()
                }),
            );
            model.workspace.open(client);
            Some(client)
        }
    };
    if scenario == Scenario::DrawingsCommunity {
        model.licensing.preview_community();
        model.apply_licence(Licence::Expired, cx);
        model.close_licence_sheet(window, cx);
    }
    model.open_drawing_files(vec![path], cx);
    match scenario {
        Scenario::DrawingsCompare => {
            // Compare once the client lists its points, for live values.
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |model, cx| {
                    if let Some(client) = client {
                        model.compare_drawing_with(client, cx);
                    }
                });
            })
            .detach();
        }
        Scenario::DrawingsCommunity => {
            model.set_drawing_tab(crate::model::drawings::Tab::Compare, cx);
        }
        _ => {}
    }
}
