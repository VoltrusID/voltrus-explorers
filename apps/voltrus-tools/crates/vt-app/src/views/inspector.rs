//! The right-hand inspector: the selected point in detail, or the focused
//! session's summary.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, Pixels, SharedString, div, px};
use vt_protocol::{Protocol, Quality, Role, SessionSpec};
use vt_ui::Icon;
use vt_ui::chart::{History, Series, area_chart, format_value, value_scale};
use vt_ui::components::{
    Button, ButtonKind, IconButton, Segment, divider, pill, section_label, segmented, truncated,
    truncated_with_tooltip,
};
use vt_ui::theme::*;

use super::ble;
use super::trend::WINDOWS;
use super::{cip, now_ms, publish, resize_handle, state_color};
use crate::model::editor::EditorKind;
use crate::model::live::Live;
use crate::model::{AppModel, Drag};

/// The selected point's value.
const BIG_VALUE: Pixels = px(40.0);

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    let width = model.workspace.ui.inspector_width;
    let title: SharedString = model
        .focused_connection()
        .filter(|connection| !super::opcua::inspects_node(model, *connection))
        .map_or_else(
            || "Inspector".into(),
            |connection| {
                model
                    .live
                    .get(&connection)
                    .and_then(|live| live.point(live.selected?))
                    .map(|(info, _)| info.name.clone())
                    .or_else(|| {
                        model
                            .workspace
                            .connection(connection)
                            .map(|saved| saved.name.clone())
                    })
                    .unwrap_or_default()
                    .into()
            },
        );
    let body = match model.focused_connection() {
        Some(connection) if super::opcua::inspects_node(model, connection) => {
            super::opcua::node_detail(model, connection, cx)
        }
        Some(connection) => match model
            .live
            .get(&connection)
            .and_then(|live| live.selected.map(|point| (live, point)))
        {
            Some((live, point)) => point_detail(model, connection, live, point, cx),
            None => session_summary(model, connection, cx),
        },
        None => div().into_any_element(),
    };

    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h_full()
        .bg(theme.bg)
        .pt(SPACE_6)
        .pr(SPACE_6)
        .pb(SPACE_6)
        .child(
            div()
                .flex()
                .flex_col()
                .size_full()
                .rounded(RADIUS_XL)
                .overflow_hidden()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_4)
                        .pl(SPACE_7)
                        .pr(SPACE_5)
                        .pt(SPACE_5)
                        .child(
                            truncated_with_tooltip("inspector-title", title)
                                .flex_1()
                                .text_size(FONT_TITLE)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            IconButton::new("inspector-close", Icon::X)
                                .tooltip("Hide the inspector  ⌘I")
                                .on_click(
                                    cx.listener(|model, _, _, cx| model.toggle_inspector(cx)),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("inspector-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(body),
                ),
        )
        .child(
            resize_handle(
                "inspector-resize",
                cx.listener(move |model, event: &gpui::MouseDownEvent, _, _| {
                    model.begin_drag(Drag::Inspector {
                        start_x: event.position.x,
                        start_width: width,
                    });
                }),
            )
            .left(px(-3.0)),
        )
}

fn point_detail(
    model: &AppModel,
    connection: vt_app_core::ConnectionId,
    live: &Live,
    point: u32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let Some((info, reading)) = live.point(point) else {
        return div().into_any_element();
    };
    let spec = model
        .workspace
        .connection(connection)
        .map(|connection| &connection.spec);
    let simulator = spec.is_some_and(|spec| spec.role() == Role::Simulator);
    // Only template simulators drift, so only they hold values.
    let holds = match spec {
        Some(SessionSpec::ModbusSlave(slave)) => slave.template.is_some(),
        Some(SessionSpec::MqttBroker(broker)) => broker.template.is_some(),
        Some(SessionSpec::BacnetDevice(_)) => true,
        Some(SessionSpec::OpcuaServer(_)) => true,
        // DNP3 outputs take a value as a command; only inputs are held.
        Some(SessionSpec::Dnp3Outstation(_)) => {
            !(info.address.starts_with("BO ") || info.address.starts_with("AO "))
        }
        Some(SessionSpec::EnipAdapter(_)) => true,
        Some(SessionSpec::SerialDevice(_)) => true,
        Some(SessionSpec::S7Server(_)) => true,
        // Samples and the emergency stop can be held at a value; conditions
        // are raised and cleared (they have named states).
        Some(SessionSpec::MtconnectAgent(_)) => info.writable && info.states.is_empty(),
        Some(SessionSpec::NatsServer(server)) => server.template.is_some(),
        _ => false,
    };
    let mqtt = matches!(spec, Some(SessionSpec::MqttClient(_)));
    // A CAN signal write encodes its message and sends it.
    let can_client = match spec {
        Some(SessionSpec::CanClient(client)) => Some(client),
        _ => None,
    };
    // OPC UA points take typed text writes, in their own section.
    let opcua = spec.is_some_and(|spec| spec.protocol() == Protocol::Opcua);
    // BACnet clients command at a priority, and can give the command up.
    let priority = match spec {
        Some(SessionSpec::BacnetClient(client)) => Some(client.priority),
        _ => None,
    };
    // DNP3 masters command outputs by select-before-operate or direct operate.
    let dnp3_mode = match spec {
        Some(SessionSpec::Dnp3Master(master)) => Some(master.control_mode),
        _ => None,
    };
    let running = live.session.is_some();
    let payload = live.payload(point);
    // Text payloads (MQTT) have no number to show: show the text.
    let text_value = payload.filter(|_| reading.quality == Quality::Good && reading.value.is_nan());
    let good =
        reading.quality == Quality::Good && (reading.value.is_finite() || text_value.is_some());
    let locked = live.locked.contains(&point);
    let trended = live.trend_points().contains(&point);
    let watched = model.is_watched(connection, point);

    // Multi-state points show their state's name, with the number beside it.
    let state = info
        .state_name(reading.value)
        .filter(|_| reading.quality == Quality::Good);
    let big_value: SharedString = if let Some(name) = state {
        name.to_owned().into()
    } else if let Some(text) = text_value {
        text.lines().next().unwrap_or_default().to_owned().into()
    } else if !good {
        "—".into()
    } else if info.boolean {
        SharedString::from(if reading.value != 0.0 { "ON" } else { "OFF" })
    } else {
        format_value(reading.value).into()
    };
    let words = reading.raw_words();

    let mut content = div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .px(SPACE_7)
        .pt(SPACE_1)
        .pb(SPACE_7)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_2)
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim)
                        .child(
                            match usize::try_from(point)
                                .ok()
                                .and_then(|index| live.mqtt_qos.get(index))
                            {
                                Some(qos) => {
                                    format!(
                                        "{} · {} · {}",
                                        info.address,
                                        info.data_type,
                                        qos.name()
                                    )
                                }
                                None => format!("{} · {}", info.address, info.data_type),
                            },
                        ),
                )
                .when_some(
                    usize::try_from(point)
                        .ok()
                        .and_then(|index| live.enip_addresses.get(index)),
                    |this, address| {
                        this.child(
                            div()
                                .font_family(MONO)
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child(address.clone()),
                        )
                    },
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(SPACE_3)
                        .child(
                            div()
                                .min_w_0()
                                .when(text_value.is_none(), |this| {
                                    this.text_size(BIG_VALUE).line_height(BIG_VALUE * 1.15)
                                })
                                .when(text_value.is_some(), |this| {
                                    this.font_family(MONO)
                                        .text_size(FONT_TITLE)
                                        .overflow_hidden()
                                })
                                .font_weight(FontWeight::BOLD)
                                .text_color(if good { theme.fg } else { theme.danger })
                                .child(truncated(big_value)),
                        )
                        .when(!info.unit.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(FONT_EMPHASIS)
                                    .text_color(theme.fg_muted)
                                    .child(info.unit.clone()),
                            )
                        })
                        .when(state.is_some(), |this| {
                            this.child(
                                div()
                                    .font_family(MONO)
                                    .text_size(FONT_EMPHASIS)
                                    .text_color(theme.fg_muted)
                                    .child(format!("state {}", format_value(reading.value))),
                            )
                        }),
                )
                .when(!good || locked, |this| {
                    this.child(
                        div()
                            .flex()
                            .gap(SPACE_3)
                            .when(!good, |this| this.child(pill("Bad quality", theme.danger)))
                            .when(locked, |this| this.child(pill("Held", theme.warning))),
                    )
                }),
        );

    if let Some(card) = super::live_check::card(model, connection, live, point, cx) {
        content = content.child(card);
    }

    if text_value.is_none()
        && let Some(history) = live.history(point).filter(|history| history.len() > 1)
    {
        content = content.child(recent(connection, live, info, history.clone(), cx));
    }

    // BLE: the characteristic, its notifications and decoder, right under its value.
    if spec.is_some_and(|spec| spec.protocol() == Protocol::Ble) {
        content = content.child(ble::card(live, point, &model.ble, cx));
    }

    if !words.is_empty() && good {
        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(section_label(
                    if spec.is_some_and(|spec| spec.protocol() == Protocol::S7) {
                        "On the wire"
                    } else {
                        "Registers"
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(SPACE_3)
                        .children(words.iter().map(|word| {
                            div()
                                .px(SPACE_4)
                                .py(SPACE_2)
                                .rounded(RADIUS_SM)
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.border)
                                .font_family(MONO)
                                .text_size(FONT_SMALL)
                                .child(format!("0x{word:04X}"))
                        })),
                )
                .when(words.len() == 1, |this| {
                    let bits = format!("{:016b}", words[0]);
                    let grouped = bits
                        .as_bytes()
                        .chunks(4)
                        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
                        .collect::<Vec<_>>()
                        .join(" ");
                    this.child(
                        div()
                            .font_family(MONO)
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(grouped),
                    )
                }),
        );
    }

    // A 32 or 64-bit Modbus value: what its registers read as in each word
    // order, to find the order a manual doesn't confirm.
    if good
        && let Some(SessionSpec::ModbusMaster(master)) = spec
        && let Some(block) = master
            .block_of_point(point)
            .filter(|block| block.multi_word())
        && words.len() >= usize::from(block.data_type.words())
    {
        let locked = model
            .workspace
            .connection(connection)
            .is_some_and(|saved| model.connection_locked(saved));
        content = content.child(word_orders(
            connection,
            master.word_order,
            block,
            words,
            &info.unit,
            locked,
            cx,
        ));
    }

    if let Some(payload) = payload {
        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(section_label(
                    if dnp3_mode.is_some() || matches!(spec, Some(SessionSpec::Dnp3Outstation(_))) {
                        "Point status"
                    } else if can_client.is_some() {
                        "Last frame"
                    } else {
                        "Last message"
                    },
                    cx,
                ))
                .child(
                    div()
                        .id("inspector-message")
                        .max_h(px(220.0))
                        .overflow_y_scroll()
                        .px(SPACE_5)
                        .py(SPACE_4)
                        .rounded(RADIUS_MD)
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border)
                        .font_family(MONO)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .children(
                            payload
                                .lines()
                                .map(|line| div().min_h(px(14.0)).child(line.to_owned())),
                        ),
                ),
        );
    }

    content = content.child(divider(cx));

    // A DNP3 master's binary outputs take CROBs from their own card instead.
    let crob = dnp3_mode.is_some() && info.address.starts_with("BO ");
    if opcua {
        content = content.child(super::opcua::point_section(
            model, connection, live, point, info, cx,
        ));
    }

    if info.writable && !crob && !opcua {
        let result = live
            .write_result
            .as_ref()
            .filter(|(written, _)| *written == point)
            .map(|(_, result)| result.clone());
        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(section_label(
                    match priority {
                        Some(priority) => format!("Command at priority {priority}"),
                        None if simulator => "Set value".to_owned(),
                        None if dnp3_mode.is_some() => format!(
                            "Command · {}",
                            dnp3_mode.map_or("", vt_protocol::Dnp3ControlMode::name)
                        ),
                        None if mqtt => "Publish a value to this topic".to_owned(),
                        None if can_client.is_some() => "Send in its message".to_owned(),
                        None => "Write to device".to_owned(),
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .gap(SPACE_3)
                        .child(div().flex_1().child(model.write_input.clone()))
                        .child(
                            Button::new(
                                "write",
                                if simulator {
                                    "Set"
                                } else if mqtt {
                                    "Publish"
                                } else if can_client.is_some() {
                                    "Send"
                                } else {
                                    "Write"
                                },
                            )
                            .icon(Icon::Send)
                            .primary()
                            .disabled(!running)
                            .on_click(cx.listener(
                                |model, _, window, cx| {
                                    model.write_selected(window, cx);
                                },
                            )),
                        ),
                )
                .when(priority.is_some(), |this| {
                    this.child(
                        div().flex().child(
                            Button::new("relinquish", "Relinquish")
                                .icon(Icon::LockOpen)
                                .compact()
                                .disabled(!running)
                                .tooltip("Write NULL at this priority: the next priority or the default takes over")
                                .on_click(cx.listener(|model, _, _, cx| {
                                    model.relinquish_selected(cx);
                                })),
                        ),
                    )
                })
                .when(!running, |this| {
                    this.child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_dim)
                            .child("Connect to write."),
                    )
                })
                .when(info.boolean, |this| {
                    this.child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_dim)
                            .child("Write 1 for ON, 0 for OFF."),
                    )
                })
                .when_some(result, |this, result| {
                    let (glyph, color, text): (Icon, gpui::Hsla, SharedString) = match result {
                        Ok(()) => (
                            Icon::CircleCheck,
                            theme.success,
                            if holds {
                                "Value set and held"
                            } else if simulator {
                                "Value set"
                            } else if mqtt {
                                "Published"
                            } else if can_client.is_some() {
                                "Sent: the other signals keep their last values"
                            } else if priority.is_some() {
                                "The device accepted it"
                            } else {
                                "Written"
                            }
                            .into(),
                        ),
                        Err(error) => (Icon::CircleAlert, theme.danger, error.into()),
                    };
                    this.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(SPACE_3)
                            .text_size(FONT_SMALL)
                            .text_color(color)
                            .child(vt_ui::icon(glyph, ICON_MD, color))
                            .child(div().flex_1().child(text)),
                    )
                }),
        );
    }
    if let Some(card) = super::dnp3::point_card(model, connection, live, info, reading, cx) {
        content = content.child(card);
    }

    content = content.child(
        div()
            .flex()
            .flex_wrap()
            .gap(SPACE_4)
            .child(
                Button::new(
                    "inspector-trend",
                    if trended { "On trend" } else { "Add to trend" },
                )
                .on_click(
                    cx.listener(move |model, _, _, cx| model.toggle_trend(connection, point, cx)),
                ),
            )
            .child(
                Button::new(
                    "inspector-watch",
                    if watched {
                        "On watch list"
                    } else {
                        "Add to watch list"
                    },
                )
                // Writing is the main thing to do with a point that can be written.
                .kind(if watched || info.writable {
                    ButtonKind::Secondary
                } else {
                    ButtonKind::Primary
                })
                .tooltip(if watched {
                    "On the watch list: click to take it off"
                } else {
                    "Add to the watch list"
                })
                .on_click(
                    cx.listener(move |model, _, _, cx| model.toggle_watch(connection, point, cx)),
                ),
            )
            .when(holds && running, |this| {
                this.child(
                    Button::new(
                        "inspector-hold",
                        if locked { "Release" } else { "Hold value" },
                    )
                    .icon(if locked { Icon::LockOpen } else { Icon::Lock })
                    .on_click(
                        cx.listener(move |model, _, _, cx| {
                            model.toggle_lock(connection, point, cx)
                        }),
                    ),
                )
            }),
    );
    if spec.is_some_and(|spec| spec.protocol() == Protocol::Mqtt) {
        content = content
            .child(divider(cx))
            .child(publish::card(live, &model.publish, cx));
    }
    if matches!(spec, Some(SessionSpec::EnipClient(_))) {
        content = content
            .child(divider(cx))
            .child(cip::card(live, &model.cip, cx));
    }
    if let Some(client) = can_client {
        content = content.child(divider(cx)).child(super::can::send_card(
            live,
            &model.can_send,
            client.listen_only,
            cx,
        ));
    }
    if let Some(SessionSpec::CfxClient(_)) = spec {
        content = content
            .child(divider(cx))
            .child(super::cfx::card(model, connection, live, true, cx));
    }
    if spec.is_some_and(|spec| spec.protocol() == Protocol::Nats) {
        let client = matches!(spec, Some(SessionSpec::NatsClient(_)));
        content = content
            .child(divider(cx))
            .child(super::nats::card(model, connection, live, client, cx));
    }
    content.into_any_element()
}

/// The point over the trend's window: the line, its scale, and the lowest, highest and average.
fn recent(
    connection: vt_app_core::ConnectionId,
    live: &Live,
    info: &vt_protocol::PointInfo,
    history: Rc<History>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let window_ms = live.trend_window_ms;
    #[allow(clippy::cast_precision_loss)]
    let now = if live.state.is_live() {
        now_ms()
    } else {
        live.last_frame_ms as f64
    };
    let since = now - window_ms;
    let scale = history
        .range(since)
        .map(|(low, high)| value_scale(low, high));
    let summary = history.summary(since);
    let windows = WINDOWS
        .into_iter()
        .map(|(label, span)| {
            Segment::new(
                label,
                (window_ms - span).abs() < 1.0,
                cx.listener(move |model, _, _, cx| model.set_trend_window(connection, span, cx)),
            )
        })
        .collect();
    let edge = |text: String| {
        div()
            .text_size(FONT_SMALL)
            .text_color(theme.fg_dim)
            .child(text)
    };
    let unit = |value: String| {
        if info.unit.is_empty() {
            value
        } else {
            format!("{value} {}", info.unit)
        }
    };
    let row = |label: &'static str, value: String| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACE_4)
            .py(SPACE_4)
            .border_t_1()
            .border_color(theme.border)
            .child(div().flex_none().text_color(theme.fg_muted).child(label))
            .child(
                truncated_with_tooltip(label, value)
                    .font_family(MONO)
                    .text_size(FONT_SMALL),
            )
    };
    let series = Series::new(info.name.clone(), theme.accent, history).stepped(info.boolean);
    div()
        .flex()
        .flex_col()
        .gap(SPACE_3)
        .child(
            div()
                .flex()
                .child(segmented("inspector-window", windows, cx)),
        )
        .child(edge(
            scale.map_or_else(String::new, |(_, high)| format_value(high)),
        ))
        .child(
            div()
                .h(px(132.0))
                .child(area_chart(series, now, window_ms, cx)),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .child(edge(
                    scale.map_or_else(String::new, |(low, _)| format_value(low)),
                ))
                .child(edge("now".to_owned())),
        )
        .when_some(summary, |this, summary| {
            this.child(
                div()
                    .flex()
                    .flex_col()
                    .child(row(
                        "Lowest and highest",
                        unit(format!(
                            "{} to {}",
                            format_value(summary.min),
                            format_value(summary.max)
                        )),
                    ))
                    .child(row("Average", unit(format_value(summary.mean))))
                    .child(row("Samples", summary.count.to_string())),
            )
        })
        .into_any_element()
}

/// "Decode in all orders": the value in each of the four word orders, the
/// connection's marked, with "Use" to switch the connection to another.
fn word_orders(
    connection: vt_app_core::ConnectionId,
    current: vt_protocol::WordOrder,
    block: &vt_protocol::RegisterBlock,
    words: &[u16],
    unit: &str,
    locked: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let rows = block
        .decode_all(words)
        .into_iter()
        .map(|(order, value)| {
            let in_use = order == current;
            div()
                .flex()
                .items_center()
                .gap(SPACE_4)
                .h(px(30.0))
                .px(SPACE_5)
                .border_b_1()
                .border_color(theme.border)
                .when(in_use, |this| this.bg(theme.accent.alpha(0.08)))
                .child(
                    div()
                        .w(px(52.0))
                        .flex_none()
                        .font_family(MONO)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(order.name()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(MONO)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg)
                        .child(truncated(SharedString::from(if value.is_finite() {
                            if unit.is_empty() {
                                format_value(value)
                            } else {
                                format!("{} {unit}", format_value(value))
                            }
                        } else {
                            "not a number".to_owned()
                        }))),
                )
                .child(if in_use {
                    pill("IN USE", theme.accent).into_any_element()
                } else if locked {
                    div().into_any_element()
                } else {
                    Button::new(
                        gpui::ElementId::NamedInteger("use-word-order".into(), order as u64),
                        "Use",
                    )
                    .ghost()
                    .compact()
                    .tooltip(format!("Read this connection's values as {}", order.name()))
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.set_modbus_word_order(connection, order, cx);
                    }))
                    .into_any_element()
                })
        })
        .collect::<Vec<_>>();
    div()
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .child(section_label("Decode in all orders", cx))
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(RADIUS_MD)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .children(rows),
        )
        .child(
            div()
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(
                    "Not sure of the word order? Compare with a value you know (the device's \
                     display, a clamp meter): the right order reads it. Use sets it for the \
                     whole connection.",
                ),
        )
        .into_any_element()
}

fn session_summary(
    model: &AppModel,
    connection: vt_app_core::ConnectionId,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let Some(saved) = model.workspace.connection(connection) else {
        return div().into_any_element();
    };
    let live = model.live.get(&connection);
    let state = live.map(|live| live.state.clone());
    let stats = live.map(|live| live.stats).unwrap_or_default();
    let mqtt = saved.spec.protocol() == Protocol::Mqtt;
    let serial = saved.spec.protocol() == Protocol::Serial;
    let can = saved.spec.protocol() == Protocol::Can;
    let row = |label: &'static str, value: String| {
        div()
            .flex()
            .justify_between()
            .text_size(FONT_SMALL)
            .child(div().text_color(theme.fg_muted).child(label))
            .child(div().font_family(MONO).child(value))
    };
    div()
        .flex()
        .flex_col()
        .gap(SPACE_6)
        .px(SPACE_7)
        .pt(SPACE_1)
        .pb(SPACE_7)
        .child(
            div().flex().flex_col().gap(SPACE_2).child(
                div()
                    .font_family(MONO)
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .child(saved.spec.endpoint()),
            ),
        )
        .when_some(state, |this, state| {
            this.child(
                div()
                    .flex()
                    .child(pill(state.label(), state_color(&state, &theme))),
            )
        })
        .when_some(
            live.filter(|_| matches!(saved.spec, SessionSpec::EnipClient(_))),
            |this, live| this.child(cip::card(live, &model.cip, cx)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .p(SPACE_6)
                .rounded(RADIUS_LG)
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(row(
                    if mqtt {
                        "Updates"
                    } else if serial {
                        "Lines"
                    } else if can {
                        "Frames in"
                    } else {
                        "Polls"
                    },
                    stats.polls.to_string(),
                ))
                .child(row("Errors", stats.errors.to_string()))
                .child(row(
                    if mqtt {
                        "Messages"
                    } else if serial {
                        "Bytes"
                    } else if can {
                        "Frames out"
                    } else {
                        "Frames"
                    },
                    stats.frames.to_string(),
                ))
                .when(!serial && !can, |this| {
                    this.child(row(
                        if mqtt { "Ping" } else { "Latency" },
                        format!("{:.1} ms", f64::from(stats.last_latency_us) / 1000.0),
                    ))
                }),
        )
        .when_some(live.filter(|_| mqtt), |this, live| {
            this.child(publish::card(live, &model.publish, cx))
        })
        .children(super::dnp3::station_card(model, connection, cx))
        .when(serial, |this| {
            this.child(serial_card(connection, &saved.spec, live, cx))
        })
        // CAN clients: the adapter and DBC, then the send card.
        .when_some(
            match &saved.spec {
                SessionSpec::CanClient(client) => Some(client),
                _ => None,
            },
            |this, client| {
                this.child(super::can::session_card(client, live, cx))
                    .when_some(live, |this, live| {
                        this.child(divider(cx)).child(super::can::send_card(
                            live,
                            &model.can_send,
                            client.listen_only,
                            cx,
                        ))
                    })
            },
        )
        // IPC-CFX: requests to endpoints (clients), the line's handles (simulators).
        .when(saved.spec.protocol() == Protocol::Cfx, |this| {
            let client = matches!(saved.spec, SessionSpec::CfxClient(_));
            this.children(live.map(|live| super::cfx::card(model, connection, live, client, cx)))
        })
        // NATS: the JetStream browser (clients), then publish and request.
        .when(saved.spec.protocol() == Protocol::Nats, |this| {
            let client = matches!(saved.spec, SessionSpec::NatsClient(_));
            let card = live.map(|live| super::nats::card(model, connection, live, client, cx));
            this.when(client, |this| {
                this.child(super::nats::jetstream(model, connection, cx))
                    .child(divider(cx))
            })
            .children(card)
        })
        .child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_dim)
                .child("Select a point to inspect, trend or write it. ↑ ↓ move through points."),
        )
        .child(
            div().flex().child(
                Button::new("inspector-edit", "Edit connection")
                    .icon(Icon::Pencil)
                    .compact()
                    .on_click(cx.listener(move |model, _, window, cx| {
                        model.open_editor(EditorKind::Master, Some(connection), window, cx);
                    })),
            ),
        )
        .into_any_element()
}

/// A serial session's line settings, parser and macros.
fn serial_card(
    connection: vt_app_core::ConnectionId,
    spec: &SessionSpec,
    live: Option<&Live>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let running = live.is_some_and(|live| live.session.is_some());
    let logging = live.and_then(|live| live.terminal.logging.clone());
    let row = |label: &'static str, value: String| {
        div()
            .flex()
            .justify_between()
            .gap(SPACE_4)
            .text_size(FONT_SMALL)
            .child(div().flex_none().text_color(theme.fg_muted).child(label))
            .child(truncated_with_tooltip(label, value).font_family(MONO))
    };
    let mut card = div()
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .child(section_label("Serial", cx));
    match spec {
        SessionSpec::SerialMonitor(monitor) => {
            card = card
                .child(row("Flow control", monitor.flow.name().to_owned()))
                .child(row("Sends end with", monitor.line_ending.name().to_owned()))
                .child(row("Lines into points", monitor.parser.name().to_owned()));
            if !monitor.macros.is_empty() {
                card = card.child(div().flex().flex_wrap().gap(SPACE_3).children(
                    monitor.macros.iter().enumerate().map(|(index, item)| {
                        Button::new(
                            gpui::ElementId::NamedInteger(
                                format!("inspector-macro-{index}").into(),
                                connection.0,
                            ),
                            item.name.clone(),
                        )
                        .icon(Icon::Send)
                        .compact()
                        .disabled(!running)
                        .tooltip(if index < crate::model::serial::MACRO_KEYS {
                            format!("{}  ⌃{}", item.payload, index + 1)
                        } else {
                            item.payload.clone()
                        })
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.run_serial_macro(connection, index, cx);
                        }))
                    }),
                ));
            }
        }
        SessionSpec::SerialDevice(device) => {
            card = card
                .child(row("Port link", device.path()))
                .child(row("Prints", device.format.name().to_owned()))
                .child(row("Every", format!("{} ms", device.interval_ms)))
                .child(div().text_size(FONT_SMALL).text_color(theme.fg_dim).child(
                    "It answers HELP, READ, SET <name> <value>, RELEASE <name|ALL> and RATE <ms>.",
                ));
        }
        _ => {}
    }
    card.when_some(logging, |this, path| this.child(row("Logging to", path)))
        .child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_dim)
                .child(vt_ui::shortcut(
                    "⌘L types in the send bar; ↑↓ walk what was sent.",
                )),
        )
        .into_any_element()
}
