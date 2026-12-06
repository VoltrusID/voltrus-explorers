//! The CAN sheets of the connection editor: a client with its adapter
//! picker, bit rates and DBC, and the genset simulator.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, SharedString, div, px};
use vt_app_core::forms::CanAdapterKind;
use vt_protocol::{CAN_BITRATES, CAN_DATA_BITRATES, CanDbc, short_port};
use vt_ui::Icon;
use vt_ui::components::{
    Button, IconButton, Segment, checkbox, field, pill, section_label, segmented, truncated,
};
use vt_ui::theme::*;

use super::cnc::group;
use super::{on_edit, row};
use crate::model::AppModel;
use crate::model::can::CanPick;
use crate::model::editor::Editor;

fn hint(text: impl Into<SharedString>, cx: &Context<AppModel>) -> gpui::Div {
    div()
        .text_size(FONT_SMALL)
        .text_color(theme(cx).fg_dim)
        .child(text.into())
}

/// `500k`, `83.3k`, `1M`: a bit rate in a segment.
fn rate_label(bps: u32) -> String {
    if bps >= 1_000_000 && bps.is_multiple_of(1_000_000) {
        format!("{}M", bps / 1_000_000)
    } else if bps.is_multiple_of(1000) {
        format!("{}k", bps / 1000)
    } else {
        format!("{:.1}k", f64::from(bps) / 1000.0)
    }
}

/// One row of the adapter picker.
struct Choice {
    pick: CanPick,
    title: String,
    detail: String,
    tag: Option<&'static str>,
    icon: Icon,
}

/// What this computer offers for the chosen kind of adapter, refreshed
/// every few seconds while the editor is open; a click fills the fields.
fn adapter_picker(editor: &Editor, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let fields = &editor.can;
    let kind = fields.kind;
    let current = match kind {
        CanAdapterKind::Slcan => fields.port.read(cx).value().trim().to_owned(),
        CanAdapterKind::GsUsb => fields.device.read(cx).value().trim().to_owned(),
        CanAdapterKind::Socketcan => fields.ifname.read(cx).value().trim().to_owned(),
        CanAdapterKind::Virtual => fields.bus.read(cx).value().trim().to_owned(),
    };
    let choices: Vec<Choice> = match &fields.adapters {
        Some(Ok(found)) => match kind {
            CanAdapterKind::Slcan => found
                .ports
                .iter()
                .map(|port| Choice {
                    pick: CanPick::Port(port.path.clone()),
                    title: short_port(&port.path).to_owned(),
                    detail: port.description.clone(),
                    tag: port.likely.then_some("CAN"),
                    icon: Icon::Cable,
                })
                .collect(),
            CanAdapterKind::GsUsb => found
                .gs_usb
                .iter()
                .map(|device| Choice {
                    pick: CanPick::Device(device.id.clone()),
                    title: device.id.clone(),
                    detail: device.description.clone(),
                    tag: Some("USB"),
                    icon: Icon::Cable,
                })
                .collect(),
            CanAdapterKind::Socketcan => found
                .socketcan
                .iter()
                .map(|name| Choice {
                    pick: CanPick::Interface(name.clone()),
                    title: name.clone(),
                    detail: String::new(),
                    tag: None,
                    icon: Icon::Cpu,
                })
                .collect(),
            CanAdapterKind::Virtual => found
                .virtual_buses
                .iter()
                .map(|bus| Choice {
                    pick: CanPick::Bus(bus.clone()),
                    title: bus.clone(),
                    detail: "In use in this app".into(),
                    tag: Some("Simulator"),
                    icon: Icon::Server,
                })
                .collect(),
        },
        _ => Vec::new(),
    };
    let (label, nothing): (&'static str, &'static str) = match kind {
        CanAdapterKind::Slcan => (
            "Serial ports",
            "No ports yet: plug in a CANable or another SLCAN adapter and it appears here",
        ),
        CanAdapterKind::GsUsb => (
            "gs_usb adapters",
            "None found: plug in a candleLight adapter (or leave the serial number empty to take the first one)",
        ),
        CanAdapterKind::Socketcan => (
            "SocketCAN interfaces",
            "None up: bring one up first, e.g. sudo ip link set can0 up type can bitrate 500000",
        ),
        CanAdapterKind::Virtual => (
            "Virtual buses",
            "No simulator is running: start a CAN simulator, or type the bus it will play on",
        ),
    };
    let status: SharedString = match &fields.adapters {
        None => "Looking…".into(),
        Some(Err(error)) => error.clone().into(),
        Some(Ok(_)) if choices.is_empty() => nothing.into(),
        Some(Ok(_)) => "Updates as adapters come and go".into(),
    };
    let problems = match &fields.adapters {
        Some(Ok(found)) if kind == CanAdapterKind::GsUsb => found.problems.clone(),
        _ => Vec::new(),
    };
    let mut list = div().flex().flex_col().gap(SPACE_2);
    for (index, choice) in choices.into_iter().enumerate() {
        let value = match &choice.pick {
            CanPick::Port(value)
            | CanPick::Device(value)
            | CanPick::Interface(value)
            | CanPick::Bus(value) => value.clone(),
        };
        let picked = current == value;
        let pick = choice.pick.clone();
        list = list.child(
            div()
                .id(ElementId::NamedInteger("can-adapter".into(), index as u64))
                .flex()
                .items_center()
                .gap(SPACE_5)
                .px(SPACE_6)
                .h(px(40.0))
                .rounded(RADIUS_MD)
                .border_1()
                .border_color(if picked { theme.accent } else { theme.border })
                .bg(if picked {
                    theme.accent_soft
                } else {
                    theme.surface
                })
                .cursor_pointer()
                .when(!picked, |this| this.hover(|style| style.bg(theme.hover)))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.pick_can_adapter(&pick, cx);
                }))
                .child(vt_ui::icon(
                    choice.icon,
                    ICON_LG,
                    if picked { theme.accent } else { theme.fg_muted },
                ))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_baseline()
                        .gap(SPACE_4)
                        .child(
                            div()
                                .flex_none()
                                .font_family(MONO)
                                .font_weight(FontWeight::MEDIUM)
                                .child(choice.title),
                        )
                        .when(!choice.detail.is_empty(), |this| {
                            this.child(
                                div()
                                    .overflow_hidden()
                                    .text_size(FONT_SMALL)
                                    .text_color(theme.fg_muted)
                                    .child(truncated(choice.detail)),
                            )
                        }),
                )
                .when_some(choice.tag, |this, tag| {
                    this.child(pill(tag, theme.fg_muted))
                })
                .when(picked, |this| {
                    this.child(vt_ui::icon(Icon::Check, ICON_MD, theme.accent))
                }),
        );
    }
    let refreshing = fields.request.is_some();
    div()
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACE_6)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_1)
                        .min_w_0()
                        .child(section_label(label, cx))
                        .child(
                            div()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_dim)
                                .child(status),
                        ),
                )
                .child(
                    IconButton::new("can-refresh", Icon::RefreshCw)
                        .size(CONTROL_MD)
                        .disabled(refreshing)
                        .tooltip("Look again")
                        .on_click(cx.listener(|model, _, _, cx| model.list_can_adapters(cx))),
                ),
        )
        .child(list)
        .children(problems.into_iter().map(|problem| hint(problem, cx)))
        .into_any_element()
}

/// The chosen kind of adapter's own fields: port, serial number and
/// channel, interface or bus.
fn adapter_settings(
    editor: &Editor,
    kind: CanAdapterKind,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let fields = &editor.can;
    match kind {
        CanAdapterKind::Slcan => div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(
                row()
                    .child(div().flex_1().child(field("Port", fields.port.clone(), cx)))
                    .child(div().w(px(130.0)).child(field(
                        "Serial speed",
                        fields.serial_baud.clone(),
                        cx,
                    ))),
            )
            .child(hint(
                "CANable, CANUSB, USBtin and other Lawicel-style adapters. USB adapters ignore the serial speed.",
                cx,
            ))
            .into_any_element(),
        CanAdapterKind::GsUsb => div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(
                row()
                    .child(div().flex_1().child(field(
                        "Serial number",
                        fields.device.clone(),
                        cx,
                    )))
                    .child(
                        div()
                            .w(px(100.0))
                            .child(field("Channel", fields.channel.clone(), cx)),
                    ),
            )
            .child(hint(
                if cfg!(windows) {
                    "candleLight firmware (CANable in gs_usb mode, CANtact, Geschwister Schneider) over WinUSB, \
                     which Windows installs by itself for candleLight. A clone that shows no adapter needs WinUSB \
                     from Zadig: see the Windows notes. SLCAN needs no driver at all."
                } else {
                    "candleLight firmware (CANable in gs_usb mode, CANtact, Geschwister Schneider), driven over USB without a driver."
                },
                cx,
            ))
            .into_any_element(),
        CanAdapterKind::Socketcan => div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(field("Interface", fields.ifname.clone(), cx))
            .child(hint(
                "Linux only. The interface's bit rate is set when it is brought up, outside the app.",
                cx,
            ))
            .into_any_element(),
        CanAdapterKind::Virtual => div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(field("Bus", fields.bus.clone(), cx))
            .child(hint(
                "A bus inside this app: a CAN simulator on the same bus name plays the genset on it.",
                cx,
            ))
            .into_any_element(),
    }
}

/// The nominal bit rate and the CAN FD data rate, for SLCAN and gs_usb.
fn rates(editor: &Editor, cx: &mut Context<AppModel>) -> gpui::Div {
    let theme = theme(cx).clone();
    let (bitrate, data_bitrate) = (editor.can.bitrate, editor.can.data_bitrate);
    group("Bit rate", cx)
            .child(segmented(
                "can-bitrate",
                CAN_BITRATES
                    .into_iter()
                    .map(|rate| {
                        Segment::new(
                            rate_label(rate),
                            bitrate == rate,
                            on_edit(cx, move |editor| editor.can.bitrate = rate),
                        )
                    })
                    .collect(),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child("CAN FD data rate"),
                    )
                    .child(segmented(
                        "can-data-bitrate",
                        std::iter::once(None)
                            .chain(CAN_DATA_BITRATES.into_iter().map(Some))
                            .map(|rate| {
                                Segment::new(
                                    rate.map_or_else(|| "Classic CAN".to_owned(), rate_label),
                                    data_bitrate == rate,
                                    on_edit(cx, move |editor| editor.can.data_bitrate = rate),
                                )
                            })
                            .collect(),
                        cx,
                    )),
            )
            .child(hint(
                "Use the bus's rate: a wrong one fills the log with errors and can disturb the bus. SLCAN firmware takes fixed rates (83.3k and 750k only on CANable).",
                cx,
            ))
}

pub fn client(editor: &Editor, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let fields = &editor.can;
    let kind = fields.kind;
    let listen_only = fields.listen_only;
    let dbc = fields.dbc.clone();
    let summary = fields.dbc_summary.clone();

    let kinds = segmented(
        "can-kind",
        CanAdapterKind::available()
            .into_iter()
            .map(|option| {
                Segment::new(
                    option.name(),
                    kind == option,
                    cx.listener(move |model, _, _, cx| model.set_can_adapter_kind(option, cx)),
                )
            })
            .collect(),
        cx,
    );

    let settings = adapter_settings(editor, kind, cx);
    let rates = kind.has_bitrate().then(|| rates(editor, cx));

    let dbc_choice = |label: &'static str, selected: bool, choice: CanDbc| {
        Segment::new(
            label,
            selected,
            cx.listener(move |model, _, _, cx| model.set_can_dbc(choice.clone(), cx)),
        )
    };
    let file_name = match &dbc {
        CanDbc::File { name, .. } => Some(name.clone()),
        _ => None,
    };
    let decoding = group("Decoding", cx)
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_5)
                .child(segmented(
                    "can-dbc",
                    vec![
                        dbc_choice("No DBC", dbc == CanDbc::None, CanDbc::None),
                        dbc_choice(
                            "Simulator's DBC",
                            dbc == CanDbc::Simulator,
                            CanDbc::Simulator,
                        ),
                    ],
                    cx,
                ))
                .child(
                    Button::new("can-dbc-file", "Choose a DBC file…")
                        .icon(Icon::Folder)
                        .compact()
                        .on_click(cx.listener(|model, _, _, cx| model.choose_can_dbc(cx))),
                ),
        )
        .when_some(file_name, |this, name| {
            this.child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_3)
                    .child(vt_ui::icon(Icon::File, ICON_MD, theme.accent))
                    .child(div().font_family(MONO).text_size(FONT_SMALL).child(name)),
            )
        })
        .when_some(summary, |this, summary| this.child(hint(summary, cx)))
        .child(hint(
            if dbc == CanDbc::None {
                "Without a DBC each identifier is a point: how many frames a second it comes, with its last data in the inspector."
            } else {
                "Each signal is a point as its message arrives; writing one encodes its message and sends it."
            },
            cx,
        ));

    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(field("Name", editor.name.clone(), cx))
        .child(
            group("Adapter", cx)
                .child(kinds)
                // SocketCAN is a Linux kernel interface: not offered here.
                .when(!cfg!(target_os = "linux"), |this| {
                    this.child(hint(
                        "SocketCAN is Linux only. Here, use SLCAN (no driver needed) or gs_usb.",
                        cx,
                    ))
                })
                .child(settings),
        )
        .child(adapter_picker(editor, cx))
        .children(rates)
        .child(checkbox(
            "can-listen-only",
            listen_only,
            "Listen only: never acknowledge or send (safe on a running machine)",
            on_edit(cx, |editor| {
                editor.can.listen_only = !editor.can.listen_only
            }),
            cx,
        ))
        .child(decoding)
        .into_any_element()
}

pub fn simulator(editor: &Editor, cx: &mut Context<AppModel>) -> AnyElement {
    let fields = &editor.can;
    let new = editor.editing.is_none();
    let add_client = editor.add_client;
    let fd = fields.fd;
    let kind = fields.kind;
    let virtual_bus = kind == CanAdapterKind::Virtual;
    // Only a virtual bus or a SocketCAN interface can be shared with a client
    // in this app; an SLCAN or gs_usb adapter opens once.
    let shared = matches!(kind, CanAdapterKind::Virtual | CanAdapterKind::Socketcan);
    let kinds = segmented(
        "can-sim-kind",
        CanAdapterKind::available()
            .into_iter()
            .map(|option| {
                Segment::new(
                    option.name(),
                    kind == option,
                    cx.listener(move |model, _, _, cx| model.set_can_adapter_kind(option, cx)),
                )
            })
            .collect(),
        cx,
    );
    let place = if virtual_bus {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(field("Virtual bus", fields.sim_bus.clone(), cx))
            .child(hint(
                "A bus inside this app. CAN clients choose it as their adapter by this name.",
                cx,
            ))
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_7)
            .child(adapter_settings(editor, kind, cx))
            .child(adapter_picker(editor, cx))
            .children(kind.has_bitrate().then(|| rates(editor, cx)))
            .child(hint(
                "On a real bus the genset is a node like any ECU: it acknowledges every frame and sends its own, so it never opens the adapter listen-only. Use the bus's bit rate, and a terminated bus with at least one other node.",
                cx,
            ))
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(field("Name", editor.name.clone(), cx))
        .child(
            group("Plays on", cx)
                .child(kinds)
                .when(!cfg!(target_os = "linux"), |this| {
                    this.child(hint(
                        "SocketCAN is Linux only. Here, use SLCAN (no driver needed) or gs_usb.",
                        cx,
                    ))
                })
                .child(place),
        )
        .child(
            group("Genset", cx).child(hint(
                "A diesel genset: J1939 engine ECU (EEC1, ET1, engine hours, DM1), generator controller, cooling pump drive, CANopen I/O node 0x11 with heartbeat and SDO, and OBD-II answers on 7E8. ThrottleCommand (511) and PumpCommand (510) from a client or a real node move it.",
                cx,
            )),
        )
        .child(checkbox(
            "can-sim-fd",
            fd,
            if virtual_bus {
                "Send the CAN FD battery pack frame (4A0, 64 bytes, bit rate switch)"
            } else {
                "Send the CAN FD battery pack frame (4A0, 64 bytes) when the bus runs CAN FD"
            },
            on_edit(cx, |editor| editor.can.fd = !editor.can.fd),
            cx,
        ))
        .when(new && shared, |this| {
            this.child(checkbox(
                "can-add-client",
                add_client,
                "Also add a client that decodes it with its DBC, side by side",
                on_edit(cx, |editor| editor.add_client = !editor.add_client),
                cx,
            ))
        })
        .into_any_element()
}
