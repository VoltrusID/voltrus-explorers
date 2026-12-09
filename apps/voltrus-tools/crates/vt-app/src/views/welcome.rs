//! What the window shows with no tab open.

use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, ElementId, FontWeight, SharedString, div, px};
use vt_protocol::{Protocol, Role};
use vt_ui::Icon;
use vt_ui::components::{Button, brand_mark, kbd, protocol_badge};
use vt_ui::theme::*;

use super::cnc::beta_badge;
use crate::model::AppModel;
use crate::model::cnc::is_beta;
use crate::model::editor::EditorKind;

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let has_connections = !model.workspace.connections.is_empty();
    let demo_pro = super::licence::badge_demo(model);
    let shortcut = |keys: &str| -> SharedString { keys.replace("Mod", "⌘").into() };

    let card = |icon: Icon, title: &'static str, body: &'static str| {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_3)
            .flex_1()
            .min_w_0()
            .p(SPACE_7)
            .rounded(RADIUS_LG)
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .child(vt_ui::icon(icon, ICON_LG, theme.accent))
            .child(
                div()
                    .text_size(FONT_EMPHASIS)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(body),
            )
    };

    // Centred when it fits; scrolls when the window is shorter than the content.
    div()
        .id("welcome")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .min_h_full()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .px(SPACE_10)
                .py(SPACE_10)
                .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_9)
                .w_full()
                .max_w(px(760.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_4)
                        .child(div().mb(SPACE_4).child(brand_mark(px(56.0))))
                        .child(
                            div()
                                .text_size(FONT_DISPLAY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if has_connections {
                                    "Pick up where you left off"
                                } else {
                                    "Talk to your plant"
                                }),
                        )
                        .child(
                            div()
                                .text_size(FONT_EMPHASIS)
                                .text_color(theme.fg_muted)
                                .child(
                                    "Poll devices, watch live trends, read the raw traffic and \
                                     simulate equipment, all in one window.",
                                ),
                        ),
                )
                .child(map_card(cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_4)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_3)
                                .child(
                                    Button::new("welcome-try-demo", "Try demo")
                                        .icon(Icon::Play)
                                        .primary()
                                        .tooltip(
                                            "Modbus, OPC UA, MQTT and S7 simulators on this \
                                             computer, their clients and a watch list",
                                        )
                                        .on_click(cx.listener(|model, _, _, cx| {
                                            model.try_demo(None, cx);
                                        })),
                                )
                                .child(
                                    Button::new("welcome-demo", "Start demo plant")
                                        .icon(Icon::Zap)
                                        .on_click(cx.listener(|model, _, _, cx| {
                                            model.start_demo_plant(cx);
                                        })),
                                )
                                .when(demo_pro, |this| {
                                    this.child(super::licence::pro_badge("welcome-demo-pro", cx))
                                }),
                        )
                        .child(
                            Button::new("welcome-new", "New connection")
                                .icon(Icon::Plus)
                                .on_click(cx.listener(|model, event: &ClickEvent, _, cx| {
                                    model.open_new_menu(Role::Client, event.position(), cx);
                                })),
                        )
                        .child(
                            Button::new("welcome-sim", "New simulator")
                                .icon(Icon::Server)
                                .ghost()
                                .on_click(cx.listener(|model, event: &ClickEvent, _, cx| {
                                    model.open_new_menu(Role::Simulator, event.position(), cx);
                                })),
                        )
                        .child(
                            Button::new("welcome-library", "Register library")
                                .icon(Icon::Table)
                                .ghost()
                                .tooltip("Modbus maps of meters, drives and inverters, checked against their manuals")
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.open_register_library(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_4)
                        .child(
                            div()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_dim)
                                .child("PROTOCOLS"),
                        )
                        .child(div().flex().flex_col().gap(SPACE_5).children(
                            Protocol::ALL.iter().copied().map(|protocol| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACE_4)
                                    .child(protocol_badge(super::protocol_icon(protocol), theme.accent, px(26.0)))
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
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .child(protocol.name()),
                                                    )
                                                    .when(is_beta(protocol), |this| {
                                                        this.child(beta_badge(
                                                            ElementId::Name(
                                                                format!("welcome-beta-{}", protocol.monogram())
                                                                    .into(),
                                                            ),
                                                            protocol,
                                                            cx,
                                                        ))
                                                    })
                                                    .when(super::licence::badge_any_role(model, protocol), |this| {
                                                        this.child(super::licence::pro_badge(
                                                            ElementId::Name(
                                                                format!("welcome-pro-{}", protocol.monogram())
                                                                    .into(),
                                                            ),
                                                            cx,
                                                        ))
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(FONT_SMALL)
                                                    .text_color(theme.fg_muted)
                                                    .child(protocol.summary()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .gap(SPACE_2)
                                            .when(EditorKind::for_protocol(protocol, Role::Client).is_some(), |this| {
                                                this.child(
                                                    Button::new(
                                                        ElementId::Name(format!("welcome-connect-{}", protocol.monogram()).into()),
                                                        "Connect",
                                                    )
                                                    .icon(Icon::Plug)
                                                    .compact()
                                                    .tooltip(format!("A new {} connection to a real device", protocol.name()))
                                                    .on_click(cx.listener(move |model, _, window, cx| {
                                                        model.new_connection(protocol, Role::Client, window, cx);
                                                    })),
                                                )
                                            })
                                            .when(EditorKind::for_protocol(protocol, Role::Simulator).is_some(), |this| {
                                                this.child(
                                                    Button::new(
                                                        ElementId::Name(format!("welcome-simulate-{}", protocol.monogram()).into()),
                                                        "Simulate",
                                                    )
                                                    .icon(Icon::Server)
                                                    .ghost()
                                                    .compact()
                                                    .tooltip(if super::licence::badge_protocol(model, protocol, Role::Simulator) {
                                                        format!("Serve a simulated {} device on this computer (Pro)", protocol.name())
                                                    } else {
                                                        format!("Serve a simulated {} device on this computer", protocol.name())
                                                    })
                                                    .on_click(cx.listener(move |model, _, window, cx| {
                                                        model.new_connection(protocol, Role::Simulator, window, cx);
                                                    })),
                                                )
                                            })
                                            .child(
                                                Button::new(
                                                    ElementId::Name(format!("welcome-demo-{}", protocol.monogram()).into()),
                                                    "Demo",
                                                )
                                                .icon(Icon::Play)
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
                                                    model.start_demo(protocol, cx);
                                                })),
                                            ),
                                    )
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap(SPACE_4)
                        .child(card(
                            Icon::Table,
                            "Live points",
                            "Every register with its raw words, quality and a sparkline of the last minute.",
                        ))
                        .child(card(
                            Icon::ChartLine,
                            "Live trends",
                            "Multi-series charts that scroll at your display's refresh rate.",
                        ))
                        .child(card(
                            Icon::Columns,
                            "Side by side",
                            "Split panes to watch a device and its simulator, or two views of one.",
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_6)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim)
                        .child(div().flex().items_center().gap(SPACE_3).child(kbd(shortcut("ModK"), cx)).child("Commands"))
                        .child(div().flex().items_center().gap(SPACE_3).child(kbd(shortcut("ModN"), cx)).child("New connection"))
                        .child(div().flex().items_center().gap(SPACE_3).child(kbd(shortcut("ModD"), cx)).child("Split")),
                ),
                ),
        )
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
        .gap(SPACE_6)
        .p(SPACE_7)
        .rounded(RADIUS_LG)
        .bg(theme.accent_soft)
        .border_1()
        .border_color(theme.accent.alpha(0.35))
        .cursor_pointer()
        .on_click(cx.listener(|model, _, window, cx| model.open_assistant(window, cx)))
        .child(vt_ui::icon(Icon::Sparkles, px(22.0), theme.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(SPACE_2)
                .child(
                    div()
                        .text_size(FONT_EMPHASIS)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Map a device from its manual"),
                )
                .child(
                    div()
                        .text_size(FONT_SMALL)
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
