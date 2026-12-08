//! The connection editor sheet.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, FontWeight, MouseButton, Window, div, hsla, px,
};
use vt_app_core::forms::Transport;
use vt_engine::templates;
use vt_protocol::{Area, DataType, Parity, WordOrder};
use vt_ui::Icon;
use vt_ui::components::{Button, IconButton, Segment, field, section_label, segmented, truncated};
use vt_ui::theme::*;

use crate::actions::EDITOR;
use crate::model::editor::{Editor, EditorKind};
use crate::model::{AppModel, Overlay};

mod bacnet;
mod ble;
mod can;
mod cfx;
mod cnc;
mod dnp3;
mod enip;
mod historian;
mod mqtt;
mod nats;
mod opcua;
mod s7;
mod secsgem;
mod serial;

/// A click handler that changes the open editor.
pub(super) fn on_edit(
    cx: &Context<AppModel>,
    change: impl Fn(&mut Editor) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |model, _: &ClickEvent, _, cx| {
        if let Some(editor) = model.editor_mut() {
            change(editor);
            editor.error = None;
            cx.notify();
        }
    })
}

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Overlay::Editor(editor) = &model.overlay else {
        return div().into_any_element();
    };
    let editing = editor.editing;
    let title = match (editor.kind, editing.is_some()) {
        (EditorKind::Master, false) => "New Modbus connection",
        (EditorKind::Master, true) => "Edit Modbus connection",
        (EditorKind::Slave, false) => "New Modbus simulator",
        (EditorKind::Slave, true) => "Edit Modbus simulator",
        (EditorKind::BacnetClient, false) => "New BACnet connection",
        (EditorKind::BacnetClient, true) => "Edit BACnet connection",
        (EditorKind::BacnetDevice, false) => "New BACnet device simulator",
        (EditorKind::BacnetDevice, true) => "Edit BACnet device simulator",
        (EditorKind::MqttClient, false) => "New MQTT connection",
        (EditorKind::MqttClient, true) => "Edit MQTT connection",
        (EditorKind::MqttBroker, false) => "New MQTT broker simulator",
        (EditorKind::MqttBroker, true) => "Edit MQTT broker simulator",
        (EditorKind::OpcuaClient, false) => "New OPC UA connection",
        (EditorKind::OpcuaClient, true) => "Edit OPC UA connection",
        (EditorKind::OpcuaServer, false) => "New OPC UA server simulator",
        (EditorKind::OpcuaServer, true) => "Edit OPC UA server simulator",
        (EditorKind::Dnp3Master, false) => "New DNP3 connection",
        (EditorKind::Dnp3Master, true) => "Edit DNP3 connection",
        (EditorKind::Dnp3Outstation, false) => "New DNP3 outstation simulator",
        (EditorKind::Dnp3Outstation, true) => "Edit DNP3 outstation simulator",
        (EditorKind::EnipClient, false) => "New EtherNet/IP connection",
        (EditorKind::EnipClient, true) => "Edit EtherNet/IP connection",
        (EditorKind::EnipAdapter, false) => "New EtherNet/IP adapter simulator",
        (EditorKind::EnipAdapter, true) => "Edit EtherNet/IP adapter simulator",
        (EditorKind::SerialMonitor, false) => "New serial connection",
        (EditorKind::SerialMonitor, true) => "Edit serial connection",
        (EditorKind::SerialDevice, false) => "New serial device simulator",
        (EditorKind::SerialDevice, true) => "Edit serial device simulator",
        (EditorKind::S7Client, false) => "New Siemens S7 connection",
        (EditorKind::S7Client, true) => "Edit Siemens S7 connection",
        (EditorKind::S7Server, false) => "New S7 PLC simulator",
        (EditorKind::S7Server, true) => "Edit S7 PLC simulator",
        (EditorKind::NatsClient, false) => "New NATS connection",
        (EditorKind::NatsClient, true) => "Edit NATS connection",
        (EditorKind::NatsServer, false) => "New NATS server simulator",
        (EditorKind::NatsServer, true) => "Edit NATS server simulator",
        (EditorKind::BleClient, false) => "New Bluetooth LE connection",
        (EditorKind::BleClient, true) => "Edit Bluetooth LE connection",
        (EditorKind::MtconnectClient, false) => "New MTConnect connection",
        (EditorKind::MtconnectClient, true) => "Edit MTConnect connection",
        (EditorKind::MtconnectAgent, false) => "New MTConnect agent simulator",
        (EditorKind::MtconnectAgent, true) => "Edit MTConnect agent simulator",
        (EditorKind::FocasClient, false) => "New FANUC CNC connection",
        (EditorKind::FocasClient, true) => "Edit FANUC CNC connection",
        (EditorKind::FocasSimulator, false) => "New FANUC CNC simulator",
        (EditorKind::FocasSimulator, true) => "Edit FANUC CNC simulator",
        (EditorKind::SecsGemClient, false) => "New SECS/GEM connection",
        (EditorKind::SecsGemClient, true) => "Edit SECS/GEM connection",
        (EditorKind::SecsGemSimulator, false) => "New SECS/GEM equipment simulator",
        (EditorKind::SecsGemSimulator, true) => "Edit SECS/GEM equipment simulator",
        (EditorKind::CanClient, false) => "New CAN connection",
        (EditorKind::CanClient, true) => "Edit CAN connection",
        (EditorKind::CanSimulator, false) => "New CAN bus simulator",
        (EditorKind::CanSimulator, true) => "Edit CAN bus simulator",
        (EditorKind::CfxClient, false) => "New IPC-CFX connection",
        (EditorKind::CfxClient, true) => "Edit IPC-CFX connection",
        (EditorKind::CfxSimulator, false) => "New IPC-CFX line simulator",
        (EditorKind::CfxSimulator, true) => "Edit IPC-CFX line simulator",
        (EditorKind::HistorianClient, false) => "New historian connection",
        (EditorKind::HistorianClient, true) => "Edit historian connection",
    };
    let subtitle = match editor.kind {
        EditorKind::Master => "Poll a device over Modbus TCP or RTU.",
        EditorKind::Slave => "Serve a device's registers on this computer for masters to poll.",
        EditorKind::BacnetClient => {
            "Find a device with Who-Is, read its objects, subscribe to changes and command them."
        }
        EditorKind::BacnetDevice => {
            "Play a BACnet/IP device on this computer for clients to read and command."
        }
        EditorKind::MqttClient => {
            "Subscribe to a broker's topics: numbers, JSON fields and Sparkplug B metrics become points."
        }
        EditorKind::MqttBroker => {
            "Run a broker on this computer that publishes a simulated device for any MQTT client."
        }
        EditorKind::OpcuaClient => {
            "Sign in to a server, browse its address space, monitor variables, write them and call methods."
        }
        EditorKind::OpcuaServer => {
            "Serve a process plant's address space on this computer for any OPC UA client."
        }
        EditorKind::Dnp3Master => {
            "Poll an outstation over TCP: integrity and event polls, flags, controls and time sync."
        }
        EditorKind::Dnp3Outstation => {
            "Play a DNP3 outstation on this computer: a plant's points, events and outputs for any master."
        }
        EditorKind::EnipClient => {
            "Find a device with ListIdentity, read and write its Logix tags and CIP attributes."
        }
        EditorKind::EnipAdapter => {
            "Play an EtherNet/IP adapter on this computer for any client to browse, read and write."
        }
        EditorKind::SerialMonitor => {
            "Open a port to watch and talk to it; lines with values become points to trend."
        }
        EditorKind::SerialDevice => {
            "Play an instrument on a virtual serial port that prints its values and takes commands."
        }
        EditorKind::S7Client => {
            "Poll a CPU's DB, I, Q, M, timer and counter tags over ISO-on-TCP, write them, and read its diagnostics."
        }
        EditorKind::S7Server => {
            "Play an S7 CPU on this computer for any S7 client to read, write and diagnose."
        }
        EditorKind::NatsClient => {
            "Subscribe to a server's subjects, publish, request and browse JetStream."
        }
        EditorKind::NatsServer => {
            "Run a NATS server with JetStream on this computer that publishes a simulated device."
        }
        EditorKind::BleClient => {
            "Scan for a peripheral, then browse its GATT services: read, write and subscribe to every characteristic."
        }
        EditorKind::MtconnectClient => {
            "Probe an agent: every data item of its devices becomes a point, kept current by the live stream."
        }
        EditorKind::MtconnectAgent => {
            "Play a machine on this computer behind an MTConnect agent, for any MTConnect client."
        }
        EditorKind::FocasClient => {
            "Poll a FANUC controller over FOCAS/Ethernet: status, axes, spindle, program, alarms and macro variables."
        }
        EditorKind::FocasSimulator => {
            "Play a FANUC controller on this computer for any FOCAS/Ethernet client."
        }
        EditorKind::SecsGemClient => {
            "Host a piece of equipment over HSMS: status variables, equipment constants, events and alarms, with the SML of every message."
        }
        EditorKind::SecsGemSimulator => {
            "Play a wafer processing chamber on this computer for any GEM host."
        }
        EditorKind::CanClient => {
            "Watch a CAN bus through an SLCAN or gs_usb adapter: every frame in the trace, signals decoded with a DBC, frames sent from the inspector."
        }
        EditorKind::CanSimulator => {
            "Play a diesel genset's ECUs on a virtual CAN bus in this app, for its CAN clients."
        }
        EditorKind::CfxClient => {
            "Watch an electronics line's CFX messages on an AMQP 1.0 broker or endpoint: every message decoded and checked field by field, stations with state and OEE, and requests to endpoints."
        }
        EditorKind::CfxSimulator => {
            "Play an SMT line (placer, reflow oven, AOI) as CFX endpoints on this computer, for any CFX client."
        }
        EditorKind::HistorianClient => {
            "Read stored tag history from an Ignition SQL historian, or TimescaleDB / PostgreSQL tables you map. Nothing is ever written."
        }
    };
    let map = editor
        .register_map
        .as_deref()
        .filter(|_| editor.kind == EditorKind::Master);
    let library = editor
        .library
        .as_deref()
        .filter(|_| editor.kind == EditorKind::Master);
    let (title, subtitle) = if map.is_some() {
        (super::register_map::TITLE, super::register_map::SUBTITLE)
    } else if library.is_some() {
        (super::library::TITLE, super::library::SUBTITLE)
    } else {
        (title, subtitle)
    };
    let body = if let Some(panel) = library {
        super::library::body(model, panel, cx)
    } else if let Some(panel) = map {
        super::register_map::body(panel, cx)
    } else {
        match editor.kind {
            EditorKind::Master => master(editor, model.ai_access(), cx),
            EditorKind::Slave => slave(editor, cx),
            EditorKind::MqttClient => mqtt::client(editor, cx),
            EditorKind::MqttBroker => mqtt::broker(editor, cx),
            EditorKind::BacnetClient => bacnet::client(editor, cx),
            EditorKind::BacnetDevice => bacnet::device(editor, cx),
            EditorKind::OpcuaClient => opcua::client(editor, cx),
            EditorKind::OpcuaServer => opcua::server(editor, cx),
            EditorKind::Dnp3Master => dnp3::master(editor, cx),
            EditorKind::Dnp3Outstation => dnp3::outstation(editor, cx),
            EditorKind::EnipClient => enip::client(editor, cx),
            EditorKind::EnipAdapter => enip::adapter(editor, cx),
            EditorKind::SerialMonitor => serial::monitor(editor, cx),
            EditorKind::SerialDevice => serial::device(editor, cx),
            EditorKind::S7Client => s7::client(editor, cx),
            EditorKind::S7Server => s7::server(editor, cx),
            EditorKind::NatsClient => nats::client(editor, cx),
            EditorKind::NatsServer => nats::server(editor, cx),
            EditorKind::BleClient => ble::client(editor, cx),
            EditorKind::MtconnectClient => cnc::mtconnect_client(editor, cx),
            EditorKind::MtconnectAgent => cnc::mtconnect_agent(editor, cx),
            EditorKind::FocasClient => cnc::focas_client(editor, cx),
            EditorKind::FocasSimulator => cnc::focas_simulator(editor, cx),
            EditorKind::SecsGemClient => secsgem::client(editor, cx),
            EditorKind::SecsGemSimulator => secsgem::simulator(editor, cx),
            EditorKind::CanClient => can::client(editor, cx),
            EditorKind::CanSimulator => can::simulator(editor, cx),
            EditorKind::CfxClient => cfx::client(editor, &model.cfx_tls_simulators(), cx),
            EditorKind::CfxSimulator => cfx::simulator(editor, cx),
            EditorKind::HistorianClient => historian::client(editor, cx),
        }
    };
    let save_label = match (editor.kind, editing.is_some()) {
        (_, true) if editor.locked => "Save secret here",
        (_, true) => "Save",
        (EditorKind::Master | EditorKind::MqttClient | EditorKind::BacnetClient, false) => {
            "Save and connect"
        }
        (EditorKind::Slave | EditorKind::MqttBroker | EditorKind::BacnetDevice, false) => {
            "Start simulator"
        }
        (EditorKind::OpcuaClient, false) => "Save and connect",
        (EditorKind::OpcuaServer, false) => "Start simulator",
        (EditorKind::Dnp3Master, false) => "Save and connect",
        (EditorKind::Dnp3Outstation, false) => "Start simulator",
        (EditorKind::EnipClient, false) => "Save and connect",
        (EditorKind::EnipAdapter, false) => "Start simulator",
        (EditorKind::SerialMonitor, false) => "Save and connect",
        (EditorKind::SerialDevice, false) => "Start simulator",
        (EditorKind::S7Client, false) => "Save and connect",
        (EditorKind::S7Server, false) => "Start simulator",
        (EditorKind::NatsClient, false) => "Save and connect",
        (EditorKind::NatsServer, false) => "Start simulator",
        (EditorKind::BleClient, false) => "Save and connect",
        (EditorKind::MtconnectClient, false) => "Save and connect",
        (EditorKind::MtconnectAgent, false) => "Start simulator",
        (EditorKind::FocasClient, false) => "Save and connect",
        (EditorKind::FocasSimulator, false) => "Start simulator",
        (EditorKind::SecsGemClient, false) => "Save and connect",
        (EditorKind::SecsGemSimulator, false) => "Start simulator",
        (EditorKind::CanClient, false) => "Save and connect",
        (EditorKind::CanSimulator, false) => "Start simulator",
        (EditorKind::CfxClient, false) => "Save and connect",
        (EditorKind::CfxSimulator, false) => "Start simulator",
        (EditorKind::HistorianClient, false) => "Save and connect",
    };
    let confirm_delete = editor.confirm_delete;
    let editing = editing.filter(|_| !editor.locked);

    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        // Keeps the sheet off the window's edges; with max_h_full below, a tall
        // form scrolls its body and keeps the title and the buttons in view.
        .p(SPACE_10)
        .bg(hsla(0.0, 0.0, 0.0, if theme.dark { 0.5 } else { 0.25 }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, _, window, cx| model.close_overlay(window, cx)),
        )
        .child(
            div()
                .id("editor")
                // Its own context keeps pane shortcuts from acting behind it.
                .key_context(EDITOR)
                .flex()
                .flex_col()
                .w(px(680.0))
                .max_w_full()
                .max_h_full()
                .rounded(RADIUS_XL)
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow(theme.shadow(Elevation::Modal))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_start()
                        .gap(SPACE_5)
                        .p(SPACE_8)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(SPACE_2)
                                .child(
                                    div()
                                        .text_size(FONT_TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_muted)
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            IconButton::new("editor-close", Icon::X)
                                .tooltip("Close  esc")
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.close_overlay(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .id("editor-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(SPACE_8)
                        .child(body),
                )
                .when_some(
                    editor.commissioning.as_deref().filter(|_| map.is_none()),
                    |this, link| this.child(commissioning(link, &theme, cx)),
                )
                .when_some(editor.notice.clone().filter(|_| map.is_none()), |this, notice| {
                    this.child(
                        div()
                            .id("editor-notice")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(SPACE_4)
                            .mx(SPACE_8)
                            .mb(SPACE_4)
                            .px(SPACE_6)
                            .py(SPACE_4)
                            .rounded(RADIUS_MD)
                            .bg(theme.accent.alpha(0.1))
                            .border_1()
                            .border_color(theme.accent.alpha(0.3))
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg)
                            .child(vt_ui::icon(Icon::Lock, ICON_MD, theme.accent))
                            .child(div().flex_1().min_w_0().child(notice)),
                    )
                })
                .when_some(editor.error.as_ref().filter(|_| map.is_none()), |this, error| {
                    this.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(SPACE_4)
                            .mx(SPACE_8)
                            .mb(SPACE_4)
                            .px(SPACE_6)
                            .py(SPACE_4)
                            .rounded(RADIUS_MD)
                            .bg(theme.danger.alpha(0.1))
                            .border_1()
                            .border_color(theme.danger.alpha(0.3))
                            .text_size(FONT_SMALL)
                            .text_color(theme.danger)
                            .child(vt_ui::icon(Icon::CircleAlert, ICON_MD, theme.danger))
                            // A bare text child has no width to wrap at; this lets a long
                            // error wrap inside the sheet.
                            .child(div().flex_1().min_w_0().child(error.message.clone())),
                    )
                })
                .when_some(library, |this, panel| {
                    this.child(super::library::footer(model, panel, cx))
                })
                .when_some(map.filter(|_| library.is_none()), |this, panel| {
                    this.child(super::register_map::footer(panel, cx))
                })
                .when(map.is_none() && library.is_none(), |this| this.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_4)
                        .px(SPACE_8)
                        .py(SPACE_6)
                        .border_t_1()
                        .border_color(theme.border)
                        .when_some(editing, |this, id| {
                            this.child(
                                Button::new(
                                    "editor-delete",
                                    if confirm_delete {
                                        "Click again to delete"
                                    } else {
                                        "Delete"
                                    },
                                )
                                .icon(Icon::Trash)
                                .danger()
                                .on_click(cx.listener(
                                    move |model, _, window, cx| {
                                        let armed = model.editor_mut().is_some_and(|editor| {
                                            let armed = editor.confirm_delete;
                                            editor.confirm_delete = true;
                                            armed
                                        });
                                        if armed {
                                            model.delete_connection(id, window, cx);
                                        } else {
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                        })
                        .child(div().flex_1())
                        .child(Button::new("editor-cancel", "Cancel").ghost().on_click(
                            cx.listener(|model, _, window, cx| {
                                model.close_overlay(window, cx);
                            }),
                        ))
                        .child(
                            Button::new("editor-save", save_label)
                                .primary()
                                .icon(Icon::Check)
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.save_editor(window, cx);
                                })),
                        ),
                )),
        )
        .into_any_element()
}

pub(super) fn row() -> gpui::Div {
    div().flex().gap(SPACE_6).items_end()
}

fn master(
    editor: &Editor,
    access: crate::model::register_map::AiAccess,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let tcp = editor.transport == Transport::Tcp;

    let transport = segmented(
        "transport",
        vec![
            Segment::new(
                "TCP",
                tcp,
                on_edit(cx, |editor| editor.transport = Transport::Tcp),
            )
            .icon(Icon::Network),
            Segment::new(
                "RTU (serial)",
                !tcp,
                on_edit(cx, |editor| editor.transport = Transport::Rtu),
            )
            .icon(Icon::Cable),
        ],
        cx,
    );

    let link: AnyElement = if tcp {
        row()
            .child(div().flex_1().child(field("Host", editor.host.clone(), cx)))
            .child(
                div()
                    .w(px(110.0))
                    .child(field("Port", editor.port.clone(), cx)),
            )
            .into_any_element()
    } else {
        serial_link(editor, true, cx)
    };

    let word_order = editor.word_order;
    let blocks = editor
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let area = block.area;
            let data_type = block.data_type;
            // From a register map or a point list: the scale, offset and
            // unit the engine applies.
            let scale_unit =
                vt_app_core::forms::scale_label(area, block.scale, block.offset, &block.unit);
            div()
                .flex()
                .flex_col()
                .gap(SPACE_5)
                .p(SPACE_6)
                .rounded(RADIUS_LG)
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(
                    row()
                        .child(div().flex_1().child(field("Name", block.name.clone(), cx)))
                        .child(
                            div()
                                .w(px(96.0))
                                .child(field("Start", block.start.clone(), cx)),
                        )
                        .child(
                            div()
                                .w(px(84.0))
                                .child(field("Count", block.count.clone(), cx)),
                        )
                        .child(div().when(!scale_unit.is_empty(), |this| {
                            this.pb(SPACE_3)
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .whitespace_nowrap()
                                .child(scale_unit)
                        }))
                        .child(
                            IconButton::new(
                                ElementId::NamedInteger("remove-block".into(), index as u64),
                                Icon::Trash,
                            )
                            .size(CONTROL_MD)
                            .tooltip("Remove block")
                            .on_click(on_edit(cx, move |editor| {
                                if index < editor.blocks.len() {
                                    editor.blocks.remove(index);
                                }
                            })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(SPACE_6)
                        .child(segmented(
                            ElementId::NamedInteger("area".into(), index as u64),
                            Area::ALL
                                .into_iter()
                                .map(|option| {
                                    Segment::new(
                                        option.short(),
                                        area == option,
                                        on_edit(cx, move |editor| {
                                            if let Some(block) = editor.blocks.get_mut(index) {
                                                block.area = option;
                                            }
                                        }),
                                    )
                                })
                                .collect(),
                            cx,
                        ))
                        .when(!area.is_bit(), |this| {
                            this.child(segmented(
                                ElementId::NamedInteger("type".into(), index as u64),
                                DataType::ALL
                                    .into_iter()
                                    .map(|option| {
                                        Segment::new(
                                            option.code(),
                                            data_type == option,
                                            on_edit(cx, move |editor| {
                                                if let Some(block) = editor.blocks.get_mut(index) {
                                                    block.data_type = option;
                                                }
                                            }),
                                        )
                                    })
                                    .collect(),
                                cx,
                            ))
                        }),
                )
        })
        .collect::<Vec<_>>();

    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(field("Name", editor.name.clone(), cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_5)
                .child(section_label("Link", cx))
                .child(transport)
                .child(link),
        )
        .child(
            row()
                .child(
                    div()
                        .w(px(110.0))
                        .child(field("Unit ID", editor.unit.clone(), cx)),
                )
                .child(
                    div()
                        .w(px(130.0))
                        .child(field("Poll (ms)", editor.poll.clone(), cx)),
                )
                .child(
                    div()
                        .w(px(130.0))
                        .child(field("Timeout (ms)", editor.timeout.clone(), cx)),
                )
                .child(field(
                    "Word order",
                    segmented(
                        "word-order",
                        WordOrder::ALL
                            .into_iter()
                            .map(|option| {
                                Segment::new(
                                    option.name(),
                                    word_order == option,
                                    on_edit(cx, move |editor| editor.word_order = option),
                                )
                            })
                            .collect(),
                        cx,
                    ),
                    cx,
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_5)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(section_label("Blocks to read", cx))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_4)
                                .when_some(
                                    (!editor.locked)
                                        .then(|| {
                                            super::register_map::button(
                                                "find-register-map",
                                                access,
                                                |model, window, cx| {
                                                    model.open_register_map(window, cx);
                                                },
                                                cx,
                                            )
                                        })
                                        .flatten(),
                                    |this, button| this.child(button),
                                )
                                .when(!editor.locked, |this| {
                                    this.child(
                                        Button::new("load-from-library", "Load from library…")
                                            .icon(Icon::Table)
                                            .ghost()
                                            .compact()
                                            .tooltip("A checked register map from voltrus.id")
                                            .on_click(cx.listener(|model, _, window, cx| {
                                                model.open_library_in_editor(window, cx);
                                            })),
                                    )
                                    .child(
                                        IconButton::new("import-point-list", Icon::Download)
                                            .size(CONTROL_SM)
                                            .tooltip("Import point list (modbus-point-list.csv)…")
                                            .on_click(cx.listener(|model, _, window, cx| {
                                                model.import_point_list(window, cx);
                                            })),
                                    )
                                })
                                .child(
                                    IconButton::new("export-point-list", Icon::Upload)
                                        .size(CONTROL_SM)
                                        .tooltip("Export point list (modbus-point-list.csv)…")
                                        .on_click(cx.listener(|model, _, _, cx| {
                                            model.export_point_list(cx);
                                        })),
                                )
                                .child(
                                    Button::new("add-block", "Add block")
                                        .icon(Icon::Plus)
                                        .compact()
                                        .on_click(cx.listener(|model, _, window, cx| {
                                            if let Some(editor) = model.editor_mut() {
                                                editor.add_block(window, cx);
                                                cx.notify();
                                            }
                                        })),
                                ),
                        ),
                )
                .when(
                    !editor.locked && access.suggest_in_editor(&editor.master_form(cx).blocks),
                    |this| this.child(map_hint(access, cx)),
                )
                .children(blocks),
        )
        .into_any_element()
}

/// A serial line's settings: the port picker, port and baud, data bits
/// (when `data_bits`; Modbus RTU slaves are always 8), parity and stop bits.
fn serial_link(editor: &Editor, data_bits_choice: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let parity = editor.parity;
    let data_bits = editor.data_bits;
    let stop_bits = editor.stop_bits;
    div()
        .flex()
        .flex_col()
        .gap(SPACE_6)
        // The port picker the serial monitor uses, listing ports as they come and go.
        .child(serial::port_picker(
            editor,
            editor.serial_port.read(cx).value().to_owned(),
            cx,
        ))
        .child(
            row()
                .child(div().flex_1().child(field(
                    "Serial port",
                    editor.serial_port.clone(),
                    cx,
                )))
                .child(
                    div()
                        .w(px(120.0))
                        .child(field("Baud", editor.baud.clone(), cx)),
                ),
        )
        .child(
            row()
                .when(data_bits_choice, |row| {
                    row.child(field(
                    "Data bits",
                    segmented(
                        "data-bits",
                        [7u8, 8]
                            .into_iter()
                            .map(|bits| {
                                Segment::new(
                                    bits.to_string(),
                                    data_bits == bits,
                                    on_edit(cx, move |editor| editor.data_bits = bits),
                                )
                            })
                            .collect(),
                        cx,
                    ),
                    cx,
                ))
                })
                .child(field(
                    "Parity",
                    segmented(
                        "parity",
                        Parity::ALL
                            .into_iter()
                            .map(|option| {
                                Segment::new(
                                    match option {
                                        Parity::None => "None",
                                        Parity::Even => "Even",
                                        Parity::Odd => "Odd",
                                    },
                                    parity == option,
                                    on_edit(cx, move |editor| editor.parity = option),
                                )
                            })
                            .collect(),
                        cx,
                    ),
                    cx,
                ))
                .child(field(
                    "Stop bits",
                    segmented(
                        "stop-bits",
                        [1u8, 2]
                            .into_iter()
                            .map(|bits| {
                                Segment::new(
                                    bits.to_string(),
                                    stop_bits == bits,
                                    on_edit(cx, move |editor| editor.stop_bits = bits),
                                )
                            })
                            .collect(),
                        cx,
                    ),
                    cx,
                )),
        )
        .into_any_element()
}

/// Above a Modbus connection's blocks while it has none of its own: the AI
/// register map, with what it needs (Pro, a sign-in, a renewal).
fn map_hint(
    access: crate::model::register_map::AiAccess,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let unavailable = access == crate::model::register_map::AiAccess::Unavailable;
    div()
        .id("register-map-hint")
        .flex()
        .items_center()
        .gap(SPACE_4)
        .px(SPACE_6)
        .py(SPACE_4)
        .rounded(RADIUS_MD)
        .bg(theme.accent.alpha(0.08))
        .border_1()
        .border_color(theme.accent.alpha(0.25))
        .text_size(FONT_SMALL)
        .when(!unavailable, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(theme.accent.alpha(0.14)))
                .on_click(cx.listener(|model, _, window, cx| model.open_register_map(window, cx)))
        })
        .child(vt_ui::icon(Icon::Sparkles, ICON_MD, theme.accent))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.0))
                .flex_1()
                .min_w_0()
                .text_color(theme.fg_muted)
                .child("Don't know the registers?")
                .child(
                    div()
                        .text_color(theme.fg)
                        .font_weight(FontWeight::MEDIUM)
                        .child("Find the register map with AI"),
                ),
        )
        .children(super::register_map::access_note(
            "register-map-hint-note",
            access,
            cx,
        ))
        .into_any_element()
}

fn slave(editor: &Editor, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let selected = editor.template.clone();
    let new = editor.editing.is_none();
    let add_client = editor.add_client;

    let mut options = vec![(
        None,
        "Plain register image".to_owned(),
        "Holding registers you set by hand".to_owned(),
    )];
    options.extend(templates::modbus().iter().map(|profile| {
        (
            Some(profile.id.clone()),
            format!("{} {}", profile.manufacturer, profile.model),
            format!(
                "{} · {} values",
                profile.description,
                profile.registers.len()
            ),
        )
    }));
    let cards = options
        .into_iter()
        .enumerate()
        .map(|(index, (id, title, detail))| {
            let active = selected == id;
            let choose = id.clone();
            div()
                .id(("template", index))
                .flex()
                .items_center()
                .gap(SPACE_5)
                .p(SPACE_5)
                .rounded(RADIUS_MD)
                .border_1()
                .border_color(if active { theme.accent } else { theme.border })
                .bg(if active {
                    theme.accent_soft
                } else {
                    theme.surface
                })
                .cursor_pointer()
                .on_click(on_edit(cx, move |editor| editor.template = choose.clone()))
                .child(vt_ui::icon(
                    if id.is_some() {
                        Icon::Factory
                    } else {
                        Icon::Database
                    },
                    ICON_LG,
                    if active { theme.accent } else { theme.fg_muted },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .overflow_hidden()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child(truncated(detail)),
                        ),
                )
        })
        .collect::<Vec<_>>();

    let tcp = editor.transport == Transport::Tcp;
    let transport = segmented(
        "slave-transport",
        vec![
            Segment::new(
                "TCP",
                tcp,
                on_edit(cx, |editor| editor.transport = Transport::Tcp),
            )
            .icon(Icon::Network),
            Segment::new(
                "RTU (serial)",
                !tcp,
                on_edit(cx, |editor| editor.transport = Transport::Rtu),
            )
            .icon(Icon::Cable),
        ],
        cx,
    );
    let unit = div()
        .w(px(110.0))
        .child(field("Unit ID", editor.unit.clone(), cx));
    let link: AnyElement = if tcp {
        row()
            .child(
                div()
                    .flex_1()
                    .child(field("Listen on", editor.bind.clone(), cx)),
            )
            .child(
                div()
                    .w(px(110.0))
                    .child(field("Port", editor.port.clone(), cx)),
            )
            .child(unit)
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_6)
            .child(serial_link(editor, false, cx))
            .child(row().child(unit))
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .child(
                        "Answers as a Modbus RTU slave (8 data bits) on a real serial port, e.g. a USB-RS485 adapter on the bus a PLC or HMI polls. Only this unit ID is answered; broadcast writes are applied.",
                    ),
            )
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(field("Name", editor.name.clone(), cx))
        .child(transport)
        .child(link)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(section_label("Device", cx))
                .children(cards),
        )
        .when(selected.is_none(), |this| {
            this.child(
                div()
                    .w(px(160.0))
                    .child(field("Registers", editor.registers.clone(), cx)),
            )
        })
        // A client in this app can't share the serial port the simulator holds.
        .when(new && tcp && selected.is_some(), |this| {
            this.child(
                div()
                    .id("add-client")
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .cursor_pointer()
                    .on_click(on_edit(cx, |editor| editor.add_client = !editor.add_client))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(16.0))
                            .rounded(RADIUS_SM)
                            .border_1()
                            .border_color(if add_client {
                                theme.accent
                            } else {
                                theme.border_strong
                            })
                            .bg(if add_client { theme.accent } else { theme.bg })
                            .when(add_client, |this| {
                                this.child(vt_ui::icon(Icon::Check, ICON_SM, theme.accent_fg))
                            }),
                    )
                    .child(
                        div()
                            .text_size(FONT_BODY)
                            .child("Also add a client that polls it, side by side"),
                    ),
            )
        })
        .into_any_element()
}

/// "From Voltrus Commissioning": the point a link opened this editor for,
/// what to check, and the project's page. The connection is not saved
/// until the user presses Save and connect.
fn commissioning(
    link: &vt_app_core::commissioning::CommissioningLink,
    theme: &Theme,
    cx: &Context<AppModel>,
) -> AnyElement {
    let details = link.details();
    let point = if details.is_empty() {
        link.label().to_owned()
    } else {
        format!("{} · {details}", link.label())
    };
    let mut lines: Vec<String> = Vec::new();
    if !link.io_address.is_empty() {
        lines.push(format!(
            "Address in the I/O list: {} (read as {})",
            link.io_address, link.address
        ));
    } else if !link.address.is_empty() {
        lines.push(format!("Address in the I/O list: {}", link.address));
    }
    lines.extend(link.notes.iter().cloned());
    lines.push(
        "Check the address, then press Save and connect. Posting readings back to \
         Commissioning (live verify) comes in a later version."
            .to_owned(),
    );
    div()
        // Interaction tests find the panel by this (a no-op outside them).
        .debug_selector(|| "editor-commissioning".to_owned())
        .id("editor-commissioning")
        .flex()
        .flex_none()
        .items_start()
        .gap(SPACE_4)
        .mx(SPACE_8)
        .mb(SPACE_4)
        .px(SPACE_6)
        .py(SPACE_4)
        .rounded(RADIUS_MD)
        .bg(theme.accent.alpha(0.1))
        .border_1()
        .border_color(theme.accent.alpha(0.3))
        .text_size(FONT_SMALL)
        .text_color(theme.fg)
        .child(vt_ui::icon(Icon::Info, ICON_MD, theme.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(SPACE_2)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("From Voltrus Commissioning: {point}")),
                )
                .children(
                    lines
                        .into_iter()
                        .map(|line| div().text_color(theme.fg_muted).child(line)),
                ),
        )
        .when(link.project_url.is_some(), |this| {
            this.child(
                Button::new("editor-commissioning-project", "Open project")
                    .compact()
                    .ghost()
                    .tooltip("Open the project in Voltrus Commissioning")
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.open_commissioning_project(cx);
                    })),
            )
        })
        .into_any_element()
}
