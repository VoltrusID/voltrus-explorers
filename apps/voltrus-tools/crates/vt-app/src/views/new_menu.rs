//! The sidebar's "+" menus (⌘N, ⇧⌘N): pick the protocol of a new client or
//! simulator. The list keeps inside the window and scrolls.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, MouseButton, Window, anchored, div, point, px,
};
use vt_protocol::{Protocol, Role};
use vt_ui::Icon;
use vt_ui::components::{protocol_badge, section_label};
use vt_ui::theme::*;

use super::cnc::beta_badge;
use crate::model::cnc::is_beta;
use crate::model::editor::EditorKind;
use crate::model::{AppModel, Overlay};

pub fn render(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Overlay::NewMenu { role, at } = model.overlay else {
        return div().into_any_element();
    };
    let items = Protocol::ALL
        .iter()
        .copied()
        .filter(|protocol| EditorKind::for_protocol(*protocol, role).is_some())
        .enumerate()
        .map(|(index, protocol)| {
            div()
                .id(ElementId::NamedInteger("new-menu".into(), index as u64))
                .flex()
                .items_center()
                .gap(SPACE_5)
                .px(SPACE_4)
                .py(SPACE_3)
                .rounded(RADIUS_MD)
                .cursor_pointer()
                .hover(|style| style.bg(theme.hover))
                .on_click(cx.listener(move |model, _, window, cx| {
                    model.new_connection(protocol, role, window, cx);
                }))
                .child(protocol_badge(
                    super::protocol_icon(protocol),
                    theme.accent,
                    px(28.0),
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_3)
                                .child(div().font_weight(FontWeight::MEDIUM).child(match role {
                                    Role::Client => format!("{} connection", protocol.name()),
                                    Role::Simulator => format!("{} simulator", protocol.name()),
                                }))
                                .when(role == Role::Client && is_beta(protocol), |this| {
                                    this.child(beta_badge(("new-menu-beta", index), protocol, cx))
                                })
                                .when(
                                    super::licence::badge_protocol(model, protocol, role),
                                    |this| {
                                        this.child(super::licence::pro_badge(
                                            ("new-menu-pro", index),
                                            cx,
                                        ))
                                    },
                                ),
                        )
                        .child(
                            div()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child(protocol.summary()),
                        ),
                )
        })
        .map(IntoElement::into_any_element)
        .collect::<Vec<_>>();
    // New connections: the AI register map, for a Modbus device whose
    // registers aren't known yet.
    let access = model.ai_access();
    let find_map = (role == Role::Client && access.shown()).then(|| {
        div()
            .id("new-menu-register-map")
            .flex()
            .items_center()
            .gap(SPACE_5)
            .px(SPACE_4)
            .py(SPACE_3)
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .on_click(cx.listener(|model, _, window, cx| {
                model.close_overlay(window, cx);
                model.find_register_map_here(window, cx);
            }))
            .child(protocol_badge(Icon::Sparkles, theme.accent, px(28.0)))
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
                                    .child("Map registers with AI…"),
                            )
                            .children(super::register_map::access_note("new-menu-ai", access, cx)),
                    )
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child("Name the device; AI finds its registers in the manual"),
                    ),
            )
    });
    // The register library: a Modbus connection from a checked device map.
    let library = (role == Role::Client).then(|| {
        div()
            .id("new-menu-register-library")
            .flex()
            .items_center()
            .gap(SPACE_5)
            .px(SPACE_4)
            .py(SPACE_3)
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .on_click(cx.listener(|model, _, window, cx| {
                model.close_overlay(window, cx);
                model.open_register_library(window, cx);
            }))
            .child(protocol_badge(Icon::Table, theme.accent, px(28.0)))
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
                                    .child("From the register library…"),
                            )
                            .when(!model.library_allowed(), |this| {
                                this.child(super::licence::pro_badge(
                                    ("new-menu-library-pro", 0usize),
                                    cx,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child("A meter, drive or inverter with its registers filled in"),
                    ),
            )
    });
    // The network scan: a new connection to whatever answers on a subnet.
    let scan = (role == Role::Client).then(|| {
        div()
            .id("new-menu-scan")
            .flex()
            .items_center()
            .gap(SPACE_5)
            .px(SPACE_4)
            .py(SPACE_3)
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .on_click(cx.listener(|model, _, window, cx| {
                model.open_scan(window, cx);
            }))
            .child(protocol_badge(Icon::Network, theme.accent, px(28.0)))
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
                                    .child("Scan the network…"),
                            )
                            .when(super::licence::badge_scan(model), |this| {
                                this.child(super::licence::pro_badge(
                                    ("new-menu-scan-pro", 0usize),
                                    cx,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child("Find the PLCs, servers and brokers on a subnet"),
                    ),
            )
    });
    // Right under "Modbus connection", in view without scrolling; the scan first.
    let mut items = items;
    let first = usize::from(!items.is_empty());
    for row in [scan, find_map, library].into_iter().flatten().rev() {
        items.insert(first, row.into_any_element());
    }
    let gap = SPACE_3;
    let fit = vt_ui::popover::fit(at.y, gap, window.viewport_size().height, SPACE_4);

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
                .anchor(fit.corner(false))
                .offset(point(px(0.0), fit.offset_y(gap)))
                .snap_to_window_with_margin(SPACE_4)
                .child(
                    div()
                        // Interaction tests find the menu by this (a no-op outside them).
                        .debug_selector(|| "new-menu".to_owned())
                        .id("new-menu")
                        .flex()
                        .flex_col()
                        .w(px(340.0))
                        .max_h(fit.max_height)
                        .p(SPACE_3)
                        .rounded(RADIUS_LG)
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow(theme.shadow(Elevation::Popover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().flex_none().px(SPACE_4).py(SPACE_2).child(section_label(
                            match role {
                                Role::Client => "New connection",
                                Role::Simulator => "New simulator",
                            },
                            cx,
                        )))
                        .child(
                            div()
                                .id("new-menu-items")
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_h_0()
                                .gap(SPACE_1)
                                .overflow_y_scroll()
                                .children(items),
                        ),
                ),
        )
        .into_any_element()
}
