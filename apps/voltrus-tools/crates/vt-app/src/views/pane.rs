//! One pane: a connection's header and the view it shows.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, MouseButton, canvas, div, px};
use vt_app_core::{Layout, PaneId, PaneView};
use vt_protocol::{Role, SessionSpec, SessionState};
use vt_ui::Icon;
use vt_ui::components::{
    Button, ButtonKind, IconButton, Segment, empty_state, pill, protocol_badge, segmented,
    status_dot,
};
use vt_ui::theme::*;

use super::{log, points, state_color, terminal, traffic, trend};
use crate::model::AppModel;

/// Below this width the view switcher shows icons only and the latency hides.
const COMPACT: f32 = 720.0;
/// Below this width the state moves under the name and the session button
/// becomes an icon.
const NARROW: f32 = 520.0;
/// Width a narrow header spends on everything but the name: padding (32),
/// protocol badge (28), four gaps (40), icon-only switcher (116 for four views, 28
/// more for the Device view), session icon (22), plus a little slack.
fn narrow_chrome(device_view: bool) -> f32 {
    if device_view { 274.0 } else { 246.0 }
}
/// Assumed before the first layout measured the pane.
const UNMEASURED: f32 = 1200.0;

pub fn render(model: &AppModel, pane_id: PaneId, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    // The focused pane of a split tab carries an accent edge.
    let highlight = model
        .workspace
        .tab_of(pane_id)
        .is_some_and(|tab| tab.focused == pane_id && !matches!(tab.layout, Layout::Leaf(_)));
    let scroll = model.pane_scroll(pane_id);
    let width = model
        .pane_widths
        .borrow()
        .get(&pane_id)
        .map_or(UNMEASURED, |width| f32::from(*width));
    let compact = width < COMPACT;
    let narrow = width < NARROW;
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
    let latency = live
        .filter(|live| live.state == SessionState::Connected && live.stats.polls > 0)
        .filter(|_| !compact)
        // Serial lines arrive when the device prints them: no round trip.
        // Nor do CAN frames: a bus is listened to, not polled.
        .filter(|_| {
            !matches!(
                connection.spec.protocol(),
                vt_protocol::Protocol::Serial | vt_protocol::Protocol::Can
            )
        })
        .map(|live| format!("{:.1} ms", f64::from(live.stats.last_latency_us) / 1000.0));
    let session_label = match (running, simulator) {
        (true, true) => "Stop",
        (true, false) => "Disconnect",
        (false, true) => "Start",
        (false, false) => "Connect",
    };
    let session_id = ElementId::NamedInteger("session".into(), pane_id.0);
    let session_button = if narrow {
        IconButton::new(session_id, if running { Icon::Unplug } else { Icon::Play })
            .color(if running {
                theme.fg_muted
            } else {
                theme.accent
            })
            .tooltip(session_label)
            .on_click(cx.listener(move |model, _, _, cx| model.toggle_session(connection_id, cx)))
            .into_any_element()
    } else {
        Button::new(session_id, session_label)
            .icon(if running { Icon::Unplug } else { Icon::Play })
            .kind(if running {
                ButtonKind::Secondary
            } else {
                ButtonKind::Primary
            })
            .on_click(cx.listener(move |model, _, _, cx| model.toggle_session(connection_id, cx)))
            .into_any_element()
    };
    // Narrow headers hold the name over the state (or the failure) and drop
    // the address. Text only truncates inside a known width, so give it one:
    // what the header leaves after padding, protocol badge, gaps, the icon-only
    // view switcher and the session icon.
    let device_view = super::device::available(&connection.spec);
    let narrow_text = (width - narrow_chrome(device_view)).max(48.0);
    // Wide headers measure their name column instead: the switcher and the
    // session button carry labels of no fixed width.
    let text_widths = model.header_text_widths.clone();
    let wide_text = text_widths.borrow().get(&pane_id).copied();
    let narrow_status = detail.clone().unwrap_or_else(|| state.label().to_string());
    let has_detail = detail.is_some();
    let subtitle = detail.unwrap_or_else(|| connection.spec.endpoint());
    // Serial sessions show their bytes in a terminal where others show traffic.
    let serial = connection.spec.protocol() == vt_protocol::Protocol::Serial;

    let segments = PaneView::ALL
        .into_iter()
        .chain(device_view.then_some(PaneView::Device))
        .map(|option| {
            Segment::new(
                if serial && option == PaneView::Traffic {
                    "Terminal"
                } else if option == PaneView::Device {
                    super::device::label(&connection.spec)
                } else {
                    option.name()
                },
                option == view,
                cx.listener(move |model, _, _, cx| model.set_pane_view(pane_id, option, cx)),
            )
            .icon(match option {
                PaneView::Points => Icon::Table,
                PaneView::Trend => Icon::ChartLine,
                PaneView::Traffic if serial => Icon::Terminal,
                PaneView::Traffic => Icon::ArrowUpDown,
                PaneView::Log => Icon::ScrollText,
                PaneView::Device => Icon::Cpu,
            })
            // A fifth view needs the room of a wide pane to keep its labels.
            .icon_only(compact || (device_view && width < 1000.0))
        })
        .collect();

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(48.0))
        .px(SPACE_7)
        .border_b_1()
        .border_color(theme.border)
        .child(protocol_badge(
            super::protocol_icon(connection.spec.protocol()),
            theme.series(usize::try_from(connection_id.0).unwrap_or(0)),
            px(28.0),
        ))
        .map(|this| {
            if narrow {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w(px(narrow_text))
                        .child(
                            div()
                                .w(px(narrow_text))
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
                                        .w(px((narrow_text - 14.0).max(24.0)))
                                        .truncate()
                                        .text_size(FONT_CAPTION)
                                        .text_color(color)
                                        .child(narrow_status),
                                ),
                        ),
                )
                .child(div().flex_1())
            } else {
                this.child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        // When the column's width changes, draw once more so
                        // the address truncates to the new space.
                        .child(
                            canvas(
                                move |area, window, _| {
                                    let previous =
                                        text_widths.borrow_mut().insert(pane_id, area.size.width);
                                    if previous != Some(area.size.width) {
                                        window.request_animation_frame();
                                    }
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_4)
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(FONT_EMPHASIS)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(connection.name.clone()),
                                )
                                .child(pill(state.label(), color)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .when_some(wide_text, |this, wide_text| this.w(wide_text))
                                .truncate()
                                .font_family(MONO)
                                .text_size(FONT_CAPTION)
                                .text_color(if has_detail { color } else { theme.fg_dim })
                                .child(subtitle),
                        ),
                )
            }
        })
        .when_some(latency, |this, latency| {
            this.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(SPACE_2)
                    .font_family(MONO)
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(vt_ui::icon(Icon::Clock, ICON_SM, theme.fg_dim))
                    .child(latency),
            )
        })
        .child(segmented(
            ElementId::NamedInteger("views".into(), pane_id.0),
            segments,
            cx,
        ))
        .child(session_button);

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
    let body: AnyElement = match live {
        Some(live) if !live.points.is_empty() || running || !live.terminal.rows().is_empty() => {
            match view {
                // OPC UA clients browse the address space beside their points.
                PaneView::Points if matches!(connection.spec, SessionSpec::OpcuaClient(_)) => {
                    super::opcua::points(model, pane_id, connection_id, live, width, scroll.points, cx)
                }
                PaneView::Points => {
                    points::render(pane_id, connection_id, live, holds, width, scroll.points, cx)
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
                    super::device::render(connection_id, &connection.spec, live, cx)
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
        .when(highlight, |this| {
            this.border_t_2().border_color(theme.accent)
        })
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
        .child(div().flex_1().min_h_0().child(body))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::narrow_chrome;

    /// Padding (32), protocol badge (28), four gaps (40) and the session icon (22)
    /// around an icon-only switcher of `views` segments: 26 px each, 2 px
    /// apart, in a 6 px frame.
    fn chrome_for(views: f32) -> f32 {
        let switcher = views * 26.0 + (views - 1.0) * 2.0 + 6.0;
        32.0 + 28.0 + 40.0 + switcher + 22.0
    }

    #[test]
    fn a_narrow_name_leaves_room_for_every_view_button() {
        assert!(narrow_chrome(false) >= chrome_for(4.0));
        assert!(
            narrow_chrome(true) >= chrome_for(5.0),
            "an S7 client's Device view adds a fifth button"
        );
    }
}
