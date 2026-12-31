//! One pane: a connection's header and the view it shows.

use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, ElementId, FontWeight, HighlightStyle, MouseButton,
    StyledText, Window, anchored, canvas, div, point, px,
};
use vt_app_core::{Connection, Layout, PaneId, PaneView};
use vt_protocol::{Role, SessionSpec, SessionState};
use vt_ui::Icon;
use vt_ui::components::{
    Button, IconButton, Segment, empty_state, segmented, status_dot, truncated_with_tooltip,
};
use vt_ui::theme::*;

use super::{log, points, state_color, terminal, traffic, trend};
use crate::model::live::Live;
use crate::model::register_map::AiAccess;
use crate::model::{AppModel, Overlay};

/// Header chrome around the name column: padding (16 each side), protocol
/// badge (28) and the gap after it (10).
const HEADER_CHROME: f32 = 70.0;
/// An icon-only view switcher of `views` segments (26 px each, 2 px apart,
/// in a 6 px frame), the session icon (22) and the gaps before them (10 each).
fn toolbar_width(views: usize) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let views = views as f32;
    let switcher = views * 26.0 + (views - 1.0) * 2.0 + 6.0;
    10.0 + switcher + 10.0 + 22.0
}
/// The overflow button that stands in for the toolbar, and its gap.
const OVERFLOW_WIDTH: f32 = 32.0;
/// The name keeps at least this much before the toolbar folds into a menu.
const TITLE_MIN: f32 = 140.0;
/// Assumed before the first layout measured the pane.
const UNMEASURED: f32 = 1200.0;

/// How the header shares a pane `width` wide: whether the toolbar folds into
/// the overflow menu, and the width left for the name and state.
fn header_layout(width: f32, views: usize) -> (bool, f32) {
    let full = width - HEADER_CHROME - toolbar_width(views);
    if full >= TITLE_MIN {
        (false, full)
    } else {
        (true, (width - HEADER_CHROME - OVERFLOW_WIDTH).max(40.0))
    }
}

/// A lone pane at least this wide gets the page header: a large name, one
/// line about the session, its actions, and the views as tabs.
pub(crate) const PAGE: f32 = 600.0;

/// The views a connection's pane offers, in switcher order.
fn views_of(spec: &SessionSpec) -> Vec<PaneView> {
    PaneView::ALL
        .into_iter()
        .chain(super::device::available(spec).then_some(PaneView::Device))
        .collect()
}

/// A view's name and icon in this connection's switcher.
fn view_label(option: PaneView, spec: &SessionSpec) -> (&'static str, Icon) {
    // Serial sessions show their bytes in a terminal where others show traffic.
    let serial = spec.protocol() == vt_protocol::Protocol::Serial;
    match option {
        PaneView::Points => (option.name(), Icon::Table),
        PaneView::Trend => (option.name(), Icon::ChartLine),
        PaneView::Traffic if serial => ("Terminal", Icon::Terminal),
        PaneView::Traffic => (option.name(), Icon::ArrowUpDown),
        PaneView::Log => (option.name(), Icon::ScrollText),
        PaneView::Device => (super::device::label(spec), Icon::Cpu),
    }
}

/// What the session button does now, and its icon.
fn session_action(running: bool, simulator: bool) -> (&'static str, Icon) {
    match (running, simulator) {
        (true, true) => ("Stop", Icon::Unplug),
        (true, false) => ("Disconnect", Icon::Unplug),
        (false, true) => ("Start", Icon::Play),
        (false, false) => ("Connect", Icon::Play),
    }
}

/// In a split tab, the panes without focus are dimmed. A lone pane never is.
pub(crate) fn dimmed(model: &AppModel, pane_id: PaneId) -> bool {
    model
        .workspace
        .tab_of(pane_id)
        .is_some_and(|tab| tab.focused != pane_id && !matches!(tab.layout, Layout::Leaf(_)))
}

pub fn render(model: &AppModel, pane_id: PaneId, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let dimmed = dimmed(model, pane_id);
    let scroll = model.pane_scroll(pane_id);
    let width = model
        .pane_widths
        .borrow()
        .get(&pane_id)
        .map_or(UNMEASURED, |width| f32::from(*width));
    let Some(pane) = model.workspace.pane(pane_id) else {
        return div().into_any_element();
    };
    let Some(connection) = model.workspace.connection(pane.connection) else {
        return div().into_any_element();
    };
    let connection_id = connection.id;
    let view = pane.view;
    let live = model.live.get(&connection_id);
    let running = live.is_some_and(|live| live.session.is_some());
    let simulator = connection.spec.role() == Role::Simulator;
    let state = live.map_or(SessionState::Closed { error: None }, |live| {
        live.state.clone()
    });
    let color = state_color(&state, &theme);
    let help = crate::help_links::session_help(
        &connection.spec,
        &state,
        crate::help_links::Platform::current(),
    );

    let detail = match &state {
        SessionState::Reconnecting {
            retry_in_ms,
            reason,
            ..
        } => Some(format!(
            "{reason} · retrying in {:.1} s",
            *retry_in_ms as f64 / 1000.0
        )),
        SessionState::Closed { error: Some(error) } => Some(error.clone()),
        _ => None,
    };
    // Serial lines arrive when the device prints them: no round trip.
    // Nor do CAN frames: a bus is listened to, not polled.
    let latency = live
        .filter(|live| live.state == SessionState::Connected && live.stats.last_latency_us > 0)
        .filter(|_| {
            !matches!(
                connection.spec.protocol(),
                vt_protocol::Protocol::Serial | vt_protocol::Protocol::Can
            )
        })
        .map(|live| {
            format!(
                "answers in {:.1} ms",
                f64::from(live.stats.last_latency_us) / 1000.0
            )
        });
    let (session_label, session_icon) = session_action(running, simulator);
    let views = views_of(&connection.spec);
    let (folded, text_width) = header_layout(width, views.len());
    // Serial sessions show their bytes in a terminal where others show traffic.
    let serial = connection.spec.protocol() == vt_protocol::Protocol::Serial;

    // Under the name: the state (or the failure) in its colour, then quieter
    // facts that truncate first: the round trip and the endpoint.
    let (status, quiet) = match detail {
        Some(detail) => (detail, String::new()),
        None => {
            let mut quiet = String::new();
            // A device behind a joined Voltrus Remote site says so.
            let via_remote = model
                .remote_site_for(&connection.spec.address())
                .map(|site| format!("via Remote: {}", site.name));
            // A stopped session says how old its values are.
            let last_read = live
                .filter(|live| !live.state.is_live() && live.last_frame_ms > 0)
                .map(|live| format!("last read {}", super::clock(live.last_frame_ms)));
            let points = live
                .map(|live| live.points.len())
                .filter(|count| *count > 0)
                .map(|count| match count {
                    1 => "1 point".to_owned(),
                    count => format!("{count} points"),
                });
            for part in latency
                .into_iter()
                .chain(points)
                .chain(last_read)
                .chain([connection.spec.endpoint()])
                .chain(via_remote)
            {
                quiet.push_str(" · ");
                quiet.push_str(&part);
            }
            (state.label().to_string(), quiet)
        }
    };
    let status_text = format!("{status}{quiet}");
    let status_len = status.len();
    let quiet_len = quiet.len();
    let status_line = StyledText::new(format!("{status}{quiet}")).with_highlights(
        [
            (0..status_len, color),
            (status_len..status_len + quiet_len, theme.fg_dim),
        ]
        .into_iter()
        .filter(|(range, _)| !range.is_empty())
        .map(|(range, color)| {
            (
                range,
                HighlightStyle {
                    color: Some(color),
                    ..HighlightStyle::default()
                },
            )
        }),
    );

    let page = width >= PAGE
        && model
            .workspace
            .tab_of(pane_id)
            .is_some_and(|tab| matches!(tab.layout, Layout::Leaf(_)));
    // A Modbus device's points offer the AI register map: in the page header, else over the table.
    let map = (view == PaneView::Points
        && matches!(connection.spec, SessionSpec::ModbusMaster(_))
        && !model.connection_locked(connection))
    .then(|| model.ai_access());

    let toolbar = if folded {
        IconButton::new(
            ElementId::NamedInteger("pane-menu".into(), pane_id.0),
            Icon::Ellipsis,
        )
        .tooltip("Views and session")
        .on_click(cx.listener(move |model, event: &ClickEvent, _, cx| {
            model.open_pane_menu(pane_id, event.position(), cx);
        }))
        .into_any_element()
    } else {
        let segments = views
            .iter()
            .map(|&option| {
                let (label, icon) = view_label(option, &connection.spec);
                Segment::new(
                    label,
                    option == view,
                    cx.listener(move |model, _, _, cx| model.set_pane_view(pane_id, option, cx)),
                )
                .icon(icon)
                .icon_only(true)
            })
            .collect();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_5)
            .child(segmented(
                ElementId::NamedInteger("views".into(), pane_id.0),
                segments,
                cx,
            ))
            .child(
                IconButton::new(
                    ElementId::NamedInteger("session".into(), pane_id.0),
                    session_icon,
                )
                .color(if running {
                    theme.fg_muted
                } else {
                    theme.accent
                })
                .tooltip(session_label)
                .on_click(
                    cx.listener(move |model, _, _, cx| model.toggle_session(connection_id, cx)),
                ),
            )
            .into_any_element()
    };

    // Text only truncates inside a known width, so the name and the state get
    // what the header leaves after its chrome and toolbar.
    let compact = || {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_5)
            .h(px(48.0))
            .px(SPACE_7)
            .border_b_1()
            .border_color(theme.border)
            .debug_selector(move || format!("pane-header-{}", pane_id.0))
            .child(super::tile(
                super::protocol_icon(connection.spec.protocol()),
                running,
                px(28.0),
                &theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(text_width))
                    .child(
                        div()
                            .w(px(text_width))
                            .truncate()
                            .text_size(FONT_EMPHASIS)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(connection.name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACE_3)
                            .child(status_dot(color))
                            .child(
                                div()
                                    .w(px((text_width - 14.0).max(24.0)))
                                    .truncate()
                                    .text_size(FONT_CAPTION)
                                    .child(status_line),
                            ),
                    ),
            )
            .child(toolbar)
    };
    let header = if page {
        page_header(
            pane_id,
            connection,
            live,
            view,
            (status_dot(color).into_any_element(), status_text),
            map,
            cx,
        )
    } else {
        compact().into_any_element()
    };

    // Only template simulators hold values; a plain register image has
    // nothing that drifts.
    let holds = match &connection.spec {
        SessionSpec::ModbusSlave(spec) => spec.template.is_some(),
        SessionSpec::MqttBroker(spec) => spec.template.is_some(),
        SessionSpec::BacnetDevice(_) => true,
        SessionSpec::OpcuaServer(_) => true,
        SessionSpec::Dnp3Outstation(_) => true,
        SessionSpec::EnipAdapter(_) => true,
        SessionSpec::SerialDevice(_) => true,
        SessionSpec::S7Server(_) => true,
        SessionSpec::MtconnectAgent(_) => true,
        SessionSpec::NatsServer(spec) => spec.template.is_some(),
        _ => false,
    };
    let (protocol, role) = (connection.spec.protocol(), connection.spec.role());
    let body: AnyElement = match live {
        // Community: a saved connection of a Pro protocol (or a simulator)
        // shows what Pro adds instead of the tool.
        _ if !running && model.licensing.locked(protocol, role) => super::licence::upsell_panel(
            model,
            crate::model::licence::Upsell::Protocol(protocol, role),
            cx,
        ),
        Some(live) if !live.points.is_empty() || running || !live.terminal.rows().is_empty() => {
            match view {
                // OPC UA clients browse the address space beside their points.
                PaneView::Points if matches!(connection.spec, SessionSpec::OpcuaClient(_)) => {
                    super::opcua::points(model, pane_id, connection_id, live, width, scroll.points, cx)
                }
                // A historian picks its tags beside them, and charts a time range.
                PaneView::Points if matches!(connection.spec, SessionSpec::HistorianClient(_)) => {
                    super::historian::points(model, pane_id, connection_id, live, width, scroll.points, cx)
                }
                PaneView::Trend if matches!(connection.spec, SessionSpec::HistorianClient(_)) => {
                    super::historian::trend(model, pane_id, connection_id, width, cx)
                }
                PaneView::Points => {
                    let map = map.filter(|_| !page);
                    points::render(pane_id, connection_id, live, holds, width, scroll.points, map, cx)
                }
                PaneView::Trend => trend::render(connection_id, live, width, cx),
                PaneView::Traffic if serial => terminal::render(
                    connection_id,
                    &connection.spec,
                    live,
                    model.serial_consoles.get(&connection_id),
                    width,
                    scroll.traffic,
                    cx,
                ),
                PaneView::Traffic => {
                    traffic::render(connection_id, live, width, scroll.traffic, cx)
                }
                PaneView::Log => log::render(connection_id, live, width, scroll.log, cx),
                PaneView::Device => {
                    super::device::render(model, connection_id, &connection.spec, live, width, cx)
                }
            }
        }
        _ => empty_state(
            if simulator { Icon::Server } else { Icon::Plug },
            if simulator { "Simulator stopped" } else { "Not connected" },
            match (&connection.spec, simulator) {
                (SessionSpec::MqttBroker(_), _) => {
                    "Start it to run a broker on this computer. Any MQTT client can connect, including this app."
                }
                (SessionSpec::MqttClient(_), _) => {
                    "Connect to subscribe. Topics become points as their messages arrive."
                }
                (SessionSpec::BacnetDevice(_), _) => {
                    "Start it to play the device on this computer. Any BACnet/IP client can read and command it, including this app."
                }
                (SessionSpec::BacnetClient(_), _) => {
                    "Connect to read the device's objects. Values arrive as changes (COV) or polls."
                }
                (SessionSpec::OpcuaServer(_), _) => {
                    "Start it to serve the plant on this computer. Any OPC UA client can browse, subscribe, write and call methods, including this app."
                }
                (SessionSpec::OpcuaClient(_), _) => {
                    "Connect to browse the server's address space and monitor its variables."
                }
                (SessionSpec::Dnp3Outstation(_), _) => {
                    "Start it to play the outstation on this computer. Any DNP3 master can poll and command it, including this app."
                }
                (SessionSpec::Dnp3Master(_), _) => {
                    "Connect to poll the outstation. Every point it reports appears here, with its flags and events."
                }
                (SessionSpec::EnipAdapter(_), _) => {
                    "Start it to play the adapter on this computer. Any EtherNet/IP client can browse, read and write its tags, including this app."
                }
                (SessionSpec::EnipClient(_), _) => {
                    "Connect to read the controller's tags and attributes. The inspector sends explicit messages."
                }
                (SessionSpec::SerialDevice(_), _) => {
                    "Start it to print an instrument's values on a virtual serial port. Any serial monitor can open it, including this app."
                }
                (SessionSpec::SerialMonitor(_), _) => {
                    "Connect to open the port. Its bytes appear in the terminal; lines with values become points to trend."
                }
                (SessionSpec::S7Server(_), _) => {
                    "Start it to play the CPU on this computer. Any S7 client can read, write and diagnose it, including this app."
                }
                (SessionSpec::S7Client(_), _) => {
                    "Connect to poll the CPU's tags and read its identity, mode, diagnostic buffer and blocks."
                }
                (SessionSpec::NatsServer(_), _) => {
                    "Start it to run a NATS server with JetStream on this computer. Any NATS client can connect, including this app."
                }
                (SessionSpec::NatsClient(_), _) => {
                    "Connect to subscribe. Subjects become points as their messages arrive; publish, request and browse JetStream from the inspector."
                }
                (SessionSpec::BleClient(_), _) => {
                    "Connect to find the peripheral and browse its GATT services. Every characteristic becomes a point: read, written or pushed by notifications."
                }
                (SessionSpec::MtconnectAgent(_), _) => {
                    "Start it to play the machine behind an MTConnect agent on this computer. Any MTConnect client can probe and stream it, including this app."
                }
                (SessionSpec::MtconnectClient(_), _) => {
                    "Connect to probe the agent. Every data item of its devices becomes a point, kept current by the live stream."
                }
                (SessionSpec::FocasSimulator(_), _) => {
                    "Start it to play a FANUC controller on this computer. Any FOCAS/Ethernet client can poll it, including this app."
                }
                (SessionSpec::FocasClient(_), _) => {
                    "Connect to poll the controller: status, axes, feed, spindle, program, alarms and macro variables."
                }
                (SessionSpec::SecsGemSimulator(_), _) => {
                    "Start it to play a wafer processing chamber behind a GEM interface on this computer. Any GEM host can connect to it, including this app."
                }
                (SessionSpec::CanSimulator(_), _) => {
                    "Start it to play a diesel genset's ECUs on a virtual CAN bus in this app. CAN clients on the same bus decode it with its DBC."
                }
                (SessionSpec::CanClient(_), _) => {
                    "Connect to watch the bus: decoded signals (or each identifier's frame rate) as points, every frame in the traffic view, frames sent from the inspector."
                }
                (SessionSpec::HistorianClient(_), _) => {
                    "Connect to read the historian's tags. Pick some to see their latest stored values, chart a time range and list its rows."
                }
                (SessionSpec::SecsGemClient(_), _) => {
                    "Connect to host the equipment: status variables and equipment constants as points, events and alarms in the log, every message as SML in the traffic view."
                }
                (_, true) => {
                    "Start it to serve its registers on this computer. Any Modbus master can poll it, including this app."
                }
                (_, false) => {
                    "Connect to start polling. Values, trends and traffic appear here as they arrive."
                }
            },
            vec![
                Button::new(
                    ElementId::NamedInteger("empty-connect".into(), pane_id.0),
                    if simulator { "Start simulator" } else { "Connect" },
                )
                .icon(Icon::Play)
                .primary()
                .on_click(cx.listener(move |model, _, _, cx| model.connect(connection_id, cx)))
                .into_any_element(),
            ],
            cx,
        )
        .into_any_element(),
    };

    let widths = model.pane_widths.clone();
    div()
        .id(ElementId::NamedInteger("pane".into(), pane_id.0))
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .bg(theme.bg)
        .debug_selector(move || format!("pane-{}", pane_id.0))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, _, _, cx| {
                if model.workspace.active_tab().map(|tab| tab.focused) != Some(pane_id) {
                    model.focus_pane(pane_id, cx);
                }
            }),
        )
        // Measure the pane; when its width changes, draw once more so the
        // header and columns fit the new space.
        .child(
            canvas(
                move |area, window, _| {
                    let previous = widths.borrow_mut().insert(pane_id, area.size.width);
                    if previous != Some(area.size.width) {
                        window.request_animation_frame();
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(header)
        // A failure a forum topic answers: a quiet link under the header.
        .when_some(help, |this, link| {
            this.child(
                div()
                    .flex()
                    .flex_none()
                    .px(SPACE_7)
                    .py(SPACE_3)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(super::help_link(
                        ElementId::NamedInteger("pane-help".into(), pane_id.0),
                        link,
                        cx,
                    )),
            )
        })
        .child(div().flex_1().min_h_0().child(body))
        // Last, so it covers the pane. It takes no mouse events: a click
        // reaches the pane under it, which takes focus.
        .when(dimmed, |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(theme.pane_dim)
                    .debug_selector(move || format!("pane-dim-{}", pane_id.0)),
            )
        })
        .into_any_element()
}

/// The header of a pane that has the page to itself.
#[allow(clippy::too_many_arguments)]
fn page_header(
    pane_id: PaneId,
    connection: &Connection,
    live: Option<&Live>,
    view: PaneView,
    (dot, status): (AnyElement, String),
    map: Option<AiAccess>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let id = connection.id;
    let running = live.is_some_and(|live| live.session.is_some());
    let simulator = connection.spec.role() == Role::Simulator;
    let (session_label, session_icon) = session_action(running, simulator);
    let writes = live.is_some_and(|live| live.points.iter().any(|point| point.writable));
    let picked = live
        .and_then(|live| live.point(live.selected?))
        .is_some_and(|(info, _)| info.writable);
    let find_map = map.and_then(|access| {
        super::register_map::button(
            "points-find-register-map",
            access,
            move |model, window, cx| model.find_register_map(id, window, cx),
            cx,
        )
    });
    let views = views_of(&connection.spec)
        .into_iter()
        .enumerate()
        .map(|(index, option)| {
            let (label, _) = view_label(option, &connection.spec);
            let selected = option == view;
            let element = ElementId::NamedInteger(
                format!("views-{}-segment", pane_id.0).into(),
                index as u64,
            );
            let hover = theme.fg;
            let ring = theme.accent;
            div()
                .debug_selector(|| element.to_string())
                .id(element)
                .h_full()
                .flex()
                .items_center()
                .border_b_2()
                .border_color(if selected {
                    theme.accent
                } else {
                    gpui::transparent_black()
                })
                .text_size(FONT_EMPHASIS)
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected { theme.fg } else { theme.fg_muted })
                .whitespace_nowrap()
                .cursor_pointer()
                .tab_index(0)
                .focus(move |style| style.border_color(ring))
                .hover(move |style| style.text_color(hover))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.set_pane_view(pane_id, option, cx);
                }))
                .child(label)
        })
        .collect::<Vec<_>>();

    div()
        .flex()
        .flex_col()
        .flex_none()
        .px(SPACE_9)
        .pt(SPACE_8)
        .border_b_1()
        .border_color(theme.border)
        .debug_selector(move || format!("pane-header-{}", pane_id.0))
        .child(
            div()
                .flex()
                .items_start()
                .gap(SPACE_7)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(SPACE_2)
                        .child(
                            truncated_with_tooltip("pane-name", connection.name.clone())
                                .text_size(px(28.0))
                                .line_height(px(36.0))
                                .font_weight(FontWeight::BOLD),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_4)
                                .text_size(FONT_EMPHASIS)
                                .text_color(theme.fg_muted)
                                .child(dot)
                                .child(truncated_with_tooltip("pane-status", status).flex_1()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_4)
                        .pt(SPACE_2)
                        .children(find_map)
                        .when(running && writes, |this| {
                            this.child(
                                Button::new(
                                    ElementId::NamedInteger("pane-write".into(), pane_id.0),
                                    "Write value",
                                )
                                .disabled(!picked)
                                .tooltip(if picked {
                                    "Write the selected point"
                                } else {
                                    "Select a point that can be written first"
                                })
                                .on_click(cx.listener(
                                    move |model, _, window, cx| {
                                        model.focus_write(id, window, cx);
                                    },
                                )),
                            )
                        })
                        .child(
                            Button::new(
                                ElementId::NamedInteger("session".into(), pane_id.0),
                                session_label,
                            )
                            .icon(session_icon)
                            .on_click(
                                cx.listener(move |model, _, _, cx| model.toggle_session(id, cx)),
                            ),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_9)
                .h(px(44.0))
                .mt(SPACE_3)
                .children(views),
        )
        .into_any_element()
}

/// The menu a narrow pane's overflow button opens: its views and its
/// session, where the toolbar would be.
pub fn menu(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Overlay::PaneMenu { pane: pane_id, at } = model.overlay else {
        return div().into_any_element();
    };
    let Some(pane) = model.workspace.pane(pane_id) else {
        return div().into_any_element();
    };
    let Some(connection) = model.workspace.connection(pane.connection) else {
        return div().into_any_element();
    };
    let connection_id = connection.id;
    let running = model
        .live
        .get(&connection_id)
        .is_some_and(|live| live.session.is_some());
    let simulator = connection.spec.role() == Role::Simulator;
    let current = pane.view;
    let hover = theme.hover;
    let item = |id: &'static str, index: u64, icon: Icon, label: &'static str, selected: bool| {
        div()
            .id(ElementId::NamedInteger(id.into(), index))
            .flex()
            .items_center()
            .gap(SPACE_4)
            .h(px(28.0))
            .px(SPACE_4)
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .text_size(FONT_BODY)
            .text_color(if selected { theme.fg } else { theme.fg_muted })
            .when(selected, |this| this.bg(theme.selected))
            .when(!selected, |this| this.hover(move |style| style.bg(hover)))
            .child(vt_ui::icon(
                icon,
                ICON_MD,
                if selected { theme.fg } else { theme.fg_muted },
            ))
            .child(div().flex_1().child(label))
            .when(selected, |this| {
                this.child(vt_ui::icon(Icon::Check, ICON_SM, theme.accent))
            })
    };
    let views = views_of(&connection.spec)
        .into_iter()
        .enumerate()
        .map(|(index, option)| {
            let (label, icon) = view_label(option, &connection.spec);
            item(
                "pane-menu-view",
                index as u64,
                icon,
                label,
                option == current,
            )
            .on_click(cx.listener(move |model, _, window, cx| {
                model.set_pane_view(pane_id, option, cx);
                model.close_overlay(window, cx);
            }))
            .into_any_element()
        })
        .collect::<Vec<_>>();
    let (session_label, session_icon) = session_action(running, simulator);
    let fit = vt_ui::popover::fit(at.y, SPACE_5, window.viewport_size().height, SPACE_4);

    div()
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, _, window, cx| model.close_overlay(window, cx)),
        )
        .child(
            anchored()
                .position(at)
                .anchor(fit.corner(true))
                .offset(point(px(0.0), fit.offset_y(SPACE_5)))
                .snap_to_window_with_margin(SPACE_4)
                .child(
                    div()
                        .id("pane-menu")
                        .flex()
                        .flex_col()
                        .gap(SPACE_1)
                        .w(px(200.0))
                        .max_h(fit.max_height)
                        .overflow_y_scroll()
                        .p(SPACE_3)
                        .rounded(RADIUS_LG)
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow(theme.shadow(Elevation::Popover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(views)
                        .child(div().flex_none().my(SPACE_2).h(px(1.0)).bg(theme.border))
                        .child(
                            item("pane-menu-session", 0, session_icon, session_label, false)
                                .flex_none()
                                .on_click(cx.listener(move |model, _, window, cx| {
                                    model.toggle_session(connection_id, cx);
                                    model.close_overlay(window, cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{TITLE_MIN, header_layout, toolbar_width};

    #[test]
    fn a_wide_pane_keeps_its_toolbar() {
        let (folded, text) = header_layout(776.0, 5);
        assert!(!folded);
        assert!(text >= TITLE_MIN);
        assert!((776.0 - 70.0 - toolbar_width(5) - text).abs() < 0.01);
    }

    #[test]
    fn a_narrow_pane_folds_its_toolbar_before_the_name_truncates() {
        // A two-pane split beside the sidebar and the inspector.
        let (folded, text) = header_layout(238.0, 4);
        assert!(folded);
        assert!(text >= 130.0, "name kept {text}");
        // Folding never leaves the name less than the full toolbar would.
        for width in 150..900 {
            #[allow(clippy::cast_precision_loss)]
            let width = width as f32;
            for views in [4, 5] {
                let (folded, text) = header_layout(width, views);
                if !folded {
                    assert!(text >= TITLE_MIN);
                }
            }
        }
    }
}
