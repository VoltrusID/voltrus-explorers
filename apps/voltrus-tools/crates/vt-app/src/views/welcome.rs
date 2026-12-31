//! What the window shows with no tab open.

use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, ElementId, FontWeight, Window, div, px, relative};
use vt_protocol::{Protocol, Role};
use vt_ui::Icon;
use vt_ui::components::{Button, truncated};
use vt_ui::theme::*;

use super::cnc::beta_badge;
use crate::model::AppModel;
use crate::model::cnc::is_beta;
use crate::model::editor::EditorKind;

/// The page's widest, so its lines stay readable on a large screen.
const PAGE_MAX: f32 = 1080.0;
/// The narrowest a protocol's card gets: its three actions side by side.
const CARD_MIN: f32 = 236.0;

/// Protocol cards per row on a page `width` wide.
fn columns(width: f32) -> u16 {
    let gap = f32::from(SPACE_6);
    match (width + gap) / (CARD_MIN + gap) {
        fit if fit >= 4.0 => 4,
        fit if fit >= 3.0 => 3,
        fit if fit >= 2.0 => 2,
        _ => 1,
    }
}

/// What a protocol is met in, in two or three words.
fn met_in(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Modbus => "Meters, drives, PLCs",
        Protocol::Mqtt => "Sparkplug B too",
        Protocol::Bacnet => "Building systems",
        Protocol::Opcua => "Browse and write",
        Protocol::Dnp3 => "Utilities",
        Protocol::Enip => "Allen-Bradley",
        Protocol::Serial => "Terminal",
        Protocol::S7 => "S7-300 to 1500",
        Protocol::Nats => "JetStream",
        Protocol::Ble => "Sensors",
        Protocol::Mtconnect => "Machine tools",
        Protocol::Focas => "FOCAS",
        Protocol::SecsGem => "Chip fabs",
        Protocol::Can => "CANopen, J1939",
        Protocol::Cfx => "Electronics lines",
        Protocol::Historian => "Past data",
    }
}

pub fn render(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let has_connections = !model.workspace.connections.is_empty();
    let ui = &model.workspace.ui;
    let mut width = f32::from(window.viewport_size().width);
    if ui.sidebar_open {
        width -= ui.sidebar_width;
    }
    if ui.assistant_open {
        width -= ui.assistant_width;
    }
    let page = (width - 2.0 * f32::from(SPACE_10)).min(PAGE_MAX);
    let cards: Vec<AnyElement> = Protocol::ALL
        .iter()
        .map(|protocol| protocol_card(model, *protocol, cx))
        .collect();

    // Scrolls when the window is shorter than the content.
    div()
        .id("welcome")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .max_w(px(PAGE_MAX) + SPACE_10 * 2.0)
                .mx_auto()
                .px(SPACE_10)
                .pt(px(52.0))
                .pb(SPACE_10)
                .child(
                    div()
                        .text_size(px(if page < 700.0 { 36.0 } else { 48.0 }))
                        .line_height(relative(1.15))
                        .font_weight(FontWeight::BOLD)
                        .child(if has_connections {
                            "Pick up where you left off"
                        } else {
                            "Talk to your plant"
                        }),
                )
                .child(
                    div()
                        .mt(SPACE_4)
                        .text_size(px(16.0))
                        .text_color(theme.fg_muted)
                        .child(
                            "Poll devices, watch live trends, read the raw traffic and simulate \
                             equipment, all in one window.",
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(SPACE_5)
                        .mt(SPACE_9)
                        .child(
                            Button::new("welcome-try-demo", "Try demo")
                                .primary()
                                .tooltip(
                                    "Modbus, OPC UA, MQTT and S7 simulators on this computer, \
                                     their clients and a watch list",
                                )
                                .on_click(cx.listener(|model, _, _, cx| {
                                    model.try_demo(None, cx);
                                })),
                        )
                        .child(
                            Button::new("welcome-new", "New connection").on_click(cx.listener(
                                |model, event: &ClickEvent, _, cx| {
                                    model.open_new_menu(Role::Client, event.position(), cx);
                                },
                            )),
                        )
                        .child(
                            Button::new("welcome-sim", "New simulator").on_click(cx.listener(
                                |model, event: &ClickEvent, _, cx| {
                                    model.open_new_menu(Role::Simulator, event.position(), cx);
                                },
                            )),
                        )
                        .child(
                            Button::new("welcome-library", "Register library")
                                .tooltip(
                                    "Modbus maps of meters, drives and inverters, checked \
                                     against their manuals",
                                )
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.open_register_library(window, cx);
                                })),
                        ),
                )
                .child(map_card(cx))
                .child(
                    div()
                        .mt(SPACE_10)
                        .mb(SPACE_6)
                        .text_size(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Protocols"),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(columns(page))
                        .gap(SPACE_6)
                        .children(cards),
                ),
        )
        .into_any_element()
}

/// A protocol: its name and what it is met in, and, under the mouse, the ways in. A click on the
/// card itself (or Enter) opens a new connection.
fn protocol_card(model: &AppModel, protocol: Protocol, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let key = protocol.monogram();
    let group = gpui::SharedString::from(format!("welcome-{key}"));
    let id = |part: &str| ElementId::Name(format!("welcome-{part}-{key}").into());
    let demo_pro = super::licence::badge_demo(model);
    let client = EditorKind::for_protocol(protocol, Role::Client).is_some();
    let simulator = EditorKind::for_protocol(protocol, Role::Simulator).is_some();
    let glyph = super::protocol_icon(protocol);
    let ring = theme.accent;
    let raised = theme.elevated;
    let edge = theme.border_strong;

    let quiet = div()
        .flex()
        .items_center()
        .gap(SPACE_6)
        .size_full()
        .px(SPACE_7)
        .group_hover(group.clone(), |style| style.invisible())
        .child(super::tile(glyph, false, px(40.0), &theme))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(15.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(truncated(protocol.name())),
                        )
                        .when(super::licence::badge_any_role(model, protocol), |this| {
                            this.child(super::licence::pro_badge(id("pro"), cx))
                        }),
                )
                .child(
                    // Beside the name, two badges left no room for "FANUC CNC".
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .child(
                            div()
                                .min_w_0()
                                .text_color(theme.fg_dim)
                                .child(truncated(met_in(protocol))),
                        )
                        .when(is_beta(protocol), |this| {
                            this.child(beta_badge(id("beta"), protocol, cx))
                        }),
                ),
        );
    let actions = div()
        .flex()
        .gap(SPACE_1)
        .when(client, |this| {
            this.child(
                Button::new(id("connect"), "Connect")
                    .primary()
                    .compact()
                    .tooltip(format!(
                        "A new {} connection to a real device",
                        protocol.name()
                    ))
                    .on_click(cx.listener(move |model, _, window, cx| {
                        cx.stop_propagation();
                        model.new_connection(protocol, Role::Client, window, cx);
                    })),
            )
        })
        .when(simulator, |this| {
            let pro = super::licence::badge_protocol(model, protocol, Role::Simulator);
            this.child(
                Button::new(id("simulate"), "Simulate")
                    .ghost()
                    .compact()
                    .tooltip(format!(
                        "Serve a simulated {} device on this computer{}",
                        protocol.name(),
                        if pro { " (Pro)" } else { "" }
                    ))
                    .on_click(cx.listener(move |model, _, window, cx| {
                        cx.stop_propagation();
                        model.new_connection(protocol, Role::Simulator, window, cx);
                    })),
            )
        })
        .child(
            Button::new(id("demo"), "Demo")
                .ghost()
                .compact()
                .tooltip(if protocol == Protocol::Historian {
                    "A built-in historian with 30 days of a pump, a tank and a motor".to_owned()
                } else {
                    format!(
                        "A simulated {} plant and a client, side by side{}",
                        protocol.name(),
                        if demo_pro { " (Pro)" } else { "" }
                    )
                })
                .on_click(cx.listener(move |model, _, _, cx| {
                    cx.stop_propagation();
                    model.start_demo(protocol, cx);
                })),
        );
    let open = div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .justify_center()
        .gap(SPACE_4)
        .px(SPACE_6)
        .invisible()
        .group_hover(group.clone(), |style| style.visible())
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_4)
                .px(SPACE_3)
                .child(vt_ui::icon(glyph, ICON_LG, theme.accent))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(15.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(truncated(protocol.name())),
                ),
        )
        .child(actions);

    div()
        .debug_selector(|| format!("welcome-card-{key}"))
        .id(id("card"))
        .group(group)
        .relative()
        .h(px(82.0))
        .rounded(RADIUS_LG)
        .border_1()
        .border_color(theme.border)
        .when(!theme.dark, |this| this.bg(theme.surface))
        .cursor_pointer()
        .tab_index(0)
        .focus(move |style| style.border_color(ring))
        .hover(move |style| style.bg(raised).border_color(edge))
        .on_click(cx.listener(move |model, _, window, cx| {
            if client {
                model.new_connection(protocol, Role::Client, window, cx);
            } else {
                model.start_demo(protocol, cx);
            }
        }))
        .child(quiet)
        .child(open)
        .into_any_element()
}

/// "Map a device from its manual": the assistant's drop flow, on the first
/// screen.
fn map_card(cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    div()
        .id("welcome-map")
        .flex()
        .items_center()
        .flex_none()
        .gap(SPACE_8)
        .mt(SPACE_10)
        .p(SPACE_8)
        .rounded(RADIUS_XL)
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .on_click(cx.listener(|model, _, window, cx| model.open_assistant(window, cx)))
        .child(super::tile(Icon::Sparkles, true, px(48.0), &theme))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(SPACE_2)
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Map a device from its manual"),
                )
                .child(
                    div()
                        .text_size(FONT_EMPHASIS)
                        .text_color(theme.fg_muted)
                        .child(
                            "Drop a register list (CSV or Excel), a PDF manual or a device file \
                             anywhere in this window: review the points Tools found, then add them.",
                        ),
                ),
        )
        .child(
            Button::new("welcome-map-sample", "Try with a sample")
                .on_click(cx.listener(|model, _, window, cx| model.try_sample(window, cx))),
        )
}

#[cfg(test)]
mod tests {
    use super::columns;

    #[test]
    fn the_cards_fill_the_page() {
        assert_eq!(columns(1080.0), 4);
        assert_eq!(columns(900.0), 3);
        assert_eq!(columns(632.0), 2);
        assert_eq!(columns(300.0), 1);
    }
}
