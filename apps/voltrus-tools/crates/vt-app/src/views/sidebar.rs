//! Saved connections, grouped into devices and simulators.

use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, ElementId, FontWeight, MouseButton, MouseDownEvent,
    SharedString, div, px,
};
use vt_app_core::Connection;
use vt_protocol::Role;
use vt_ui::Icon;
use vt_ui::components::{
    IconButton, brand_mark, divider, section_label, status_dot, truncated, truncated_with_tooltip,
};
use vt_ui::theme::*;

use super::{caption, resize_handle, state_color};
use crate::actions::{NewConnection, NewSimulator, tip};
use crate::model::editor::EditorKind;
use crate::model::palette::Mode;
use crate::model::{AppModel, Drag};

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    let width = model.workspace.ui.sidebar_width;
    let top_pad = if cfg!(target_os = "macos") {
        TRAFFIC_LIGHT_WIDTH + SPACE_3
    } else {
        SPACE_7
    };
    // Connections shared with a team have their own group.
    let devices: Vec<&Connection> = model
        .workspace
        .connections
        .iter()
        .filter(|connection| connection.team.is_none())
        .filter(|connection| connection.spec.role() == Role::Client)
        .collect();
    let simulators: Vec<&Connection> = model
        .workspace
        .connections
        .iter()
        .filter(|connection| connection.team.is_none())
        .filter(|connection| connection.spec.role() == Role::Simulator)
        .collect();
    let shared: Vec<&Connection> = model
        .workspace
        .connections
        .iter()
        .filter(|connection| connection.team.is_some())
        .collect();
    let empty = model.workspace.connections.is_empty();

    let device_rows: Vec<AnyElement> = devices.iter().map(|c| row(model, c, cx)).collect();
    let simulator_rows: Vec<AnyElement> = simulators.iter().map(|c| row(model, c, cx)).collect();
    let team_rows: Vec<AnyElement> = shared.iter().map(|c| row(model, c, cx)).collect();
    let lapsed = model.cloud_lapsed();

    div()
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .h_full()
        .bg(theme.chrome)
        .border_r_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(SPACE_4)
                .h(TITLE_BAR_HEIGHT)
                .pl(top_pad)
                .pr(SPACE_4)
                // macOS's window buttons take the mark's place.
                .when(!cfg!(target_os = "macos"), |this| {
                    this.child(brand_mark(px(24.0)))
                })
                .child(
                    div()
                        .min_w_0()
                        .text_size(FONT_EMPHASIS)
                        .font_weight(FontWeight::BOLD)
                        .child(truncated("Voltrus Tools")),
                )
                .child(caption::drag_area())
                .child(
                    IconButton::new("hide-sidebar", Icon::PanelLeft)
                        .tooltip("Hide sidebar  ⌘B")
                        .on_click(cx.listener(|model, _, _, cx| model.toggle_sidebar(cx))),
                ),
        )
        .child(search(cx))
        .child(
            div()
                .id("connections")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap(SPACE_2)
                .child(section(
                    "Devices",
                    "new-device",
                    tip("New connection", &NewConnection),
                    Role::Client,
                    cx,
                ))
                .children(device_rows)
                // The welcome screen offers the demo plant; this stays quiet.
                .when(empty, |this| this.child(hint("No connections yet", cx)))
                .when(devices.is_empty() && !empty, |this| {
                    this.child(hint("No devices yet. ⌘N adds one.", cx))
                })
                .child(div().h(SPACE_7))
                .child(section(
                    "Simulators",
                    "new-simulator",
                    tip("New simulator", &NewSimulator),
                    Role::Simulator,
                    cx,
                ))
                .children(simulator_rows)
                .when(simulators.is_empty() && !empty, |this| {
                    this.child(hint("Simulators serve a device on this computer.", cx))
                })
                .when(!team_rows.is_empty(), |this| {
                    this.child(div().h(SPACE_7))
                        .child(team_section(cx))
                        .when(lapsed, |this| {
                            this.child(hint("Not syncing: kept here, read-only.", cx))
                        })
                        .children(team_rows)
                })
                .when(model.licensing.has_account(), |this| {
                    this.child(div().h(SPACE_7))
                        .child(super::remote::section(model, cx))
                }),
        )
        .when(model.licensing.has_account(), |this| {
            this.child(sync_status(model, cx))
        })
        .child(div().px(SPACE_7).child(divider(cx)))
        .child(map_from_manual(cx))
        .child(footer(model, cx))
        .child(
            resize_handle(
                "sidebar-resize",
                cx.listener(move |model, event: &MouseDownEvent, _, _| {
                    model.begin_drag(Drag::Sidebar {
                        start_x: event.position.x,
                        start_width: width,
                    });
                }),
            )
            .right(px(-3.0)),
        )
}

fn section(
    title: &'static str,
    id: &'static str,
    tooltip: String,
    role: Role,
    cx: &mut Context<AppModel>,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .pl(SPACE_7)
        .pr(SPACE_5)
        .h(px(30.0))
        .child(section_label(title, cx))
        .child(
            IconButton::new(id, Icon::Plus)
                .size(px(24.0))
                .tooltip(tooltip)
                .on_click(cx.listener(move |model, event: &ClickEvent, _, cx| {
                    model.open_new_menu(role, event.position(), cx);
                })),
        )
}

fn team_section(cx: &mut Context<AppModel>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .pl(SPACE_7)
        .pr(SPACE_5)
        .h(px(30.0))
        .child(section_label("Team", cx))
        .child(
            IconButton::new("manage-teams", Icon::Building)
                .size(px(20.0))
                .tooltip("Manage teams in the Voltrus console")
                .on_click(cx.listener(|model, _, window, cx| model.manage_teams(window, cx))),
        )
}

/// Sync's state under the connections: synced, syncing, or off with
/// "Renew to use" when the account has no active subscription.
fn sync_status(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    if model.licensing.user.is_none() {
        return div().into_any_element();
    }
    if model.cloud_lapsed() {
        return div()
            .id("sync-renew")
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_3)
            .mx(SPACE_4)
            .mb(SPACE_3)
            .px(SPACE_5)
            .py(SPACE_3)
            .rounded(RADIUS_MD)
            .bg(theme.warning.alpha(0.1))
            .border_1()
            .border_color(theme.warning.alpha(0.3))
            .text_size(FONT_SMALL)
            .child(vt_ui::icon(Icon::RefreshCw, ICON_MD, theme.warning))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .child("Sync and team sharing"),
                    )
                    .child(div().text_color(theme.fg_muted).child("Renew to use")),
            )
            .child(
                div()
                    .id("sync-renew-link")
                    .flex_none()
                    .px(SPACE_3)
                    .py(SPACE_1)
                    .rounded(RADIUS_SM)
                    .cursor_pointer()
                    .text_color(theme.warning)
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|style| style.bg(theme.hover))
                    .on_click(cx.listener(|model, _, _, cx| model.see_plans(cx)))
                    .child("Renew"),
            )
            .tooltip(|_, cx| {
                vt_ui::components::Tooltip::view(
                    "Synced connections and team sharing need an active Voltrus Tools Pro \
                     subscription or Team seat. Your connections stay on this computer and \
                     keep working; nothing is deleted."
                        .into(),
                    cx,
                )
            })
            .into_any_element();
    }
    let sync = &model.sync;
    if model.workspace.sync_off {
        return div()
            .id("sync-status")
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_3)
            .mx(SPACE_4)
            .mb(SPACE_3)
            .px(SPACE_5)
            .h(CONTROL_MD)
            .text_size(FONT_CAPTION)
            .text_color(theme.fg_dim)
            .child(vt_ui::icon(Icon::RefreshCw, ICON_SM, theme.fg_dim))
            .child(truncated_with_tooltip(
                "sync-text",
                if sync.running {
                    "Removing from your account…"
                } else {
                    "Sync is off (Settings)"
                },
            ))
            .into_any_element();
    }
    let (text, color): (SharedString, _) = if sync.running {
        ("Syncing connections…".into(), theme.fg_dim)
    } else if let Some(error) = &sync.error {
        (error.clone(), theme.warning)
    } else if sync.synced_at.is_some() {
        ("Connections synced".into(), theme.fg_dim)
    } else {
        ("Connections sync with your account".into(), theme.fg_dim)
    };
    div()
        .id("sync-status")
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_3)
        .mx(SPACE_4)
        .mb(SPACE_3)
        .px(SPACE_5)
        .h(CONTROL_MD)
        .text_size(FONT_CAPTION)
        .text_color(color)
        .child(vt_ui::icon(Icon::RefreshCw, ICON_SM, color))
        .child(truncated_with_tooltip("sync-text", text).flex_1())
        .child(
            IconButton::new("sync-now", Icon::RefreshCw)
                .size(px(20.0))
                .tooltip("Sync now")
                .on_click(cx.listener(|model, _, _, cx| model.sync_now(cx))),
        )
        .into_any_element()
}

fn hint(text: &'static str, cx: &Context<AppModel>) -> impl IntoElement {
    div()
        .px(SPACE_7)
        .py(SPACE_2)
        .text_size(FONT_BODY)
        .text_color(theme(cx).fg_dim)
        .child(vt_ui::shortcut(text))
}

fn row(model: &AppModel, connection: &Connection, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let id = connection.id;
    let live = model.live.get(&id);
    let running = live.is_some_and(|live| live.session.is_some());
    let focused = model.focused_connection() == Some(id);
    let simulator = connection.spec.role() == Role::Simulator;
    let group: SharedString = format!("connection-{}", id.0).into();
    let state = live.map(|live| (state_color(&live.state, &theme), live.state.label()));
    let locked = model.connection_locked(connection);
    let needs_secret = connection.needs_secret;
    let address: SharedString = match connection.team.as_deref() {
        Some(team) => {
            let team = model.team_name(team).unwrap_or_else(|| "Team".to_owned());
            if model.not_syncing(connection) {
                format!("{team}, not syncing · {}", connection.spec.address()).into()
            } else {
                format!("{team} · {}", connection.spec.address()).into()
            }
        }
        // Kept off the account: say so while signed in, where it matters.
        None if connection.local_only && model.licensing.user.is_some() => {
            format!("This computer only · {}", connection.spec.address()).into()
        }
        None => connection.spec.address().into(),
    };
    let protocol = connection.spec.protocol().name();
    // Devices in a joined Voltrus Remote site's networks: traffic goes
    // through the site's tunnel.
    let via_remote = model
        .remote_site_for(&connection.spec.address())
        .map(|site| site.name.clone());
    let address: SharedString = match &via_remote {
        Some(_) => format!("{protocol}, via Remote · {address}").into(),
        None => format!("{protocol}, {address}").into(),
    };

    div()
        .id(ElementId::NamedInteger("connection".into(), id.0))
        .group(group.clone())
        .relative()
        .flex()
        .items_center()
        .gap(SPACE_5)
        .mx(SPACE_4)
        .px(SPACE_4)
        .h(px(52.0))
        .rounded(RADIUS_MD)
        .cursor_pointer()
        .when(focused, |this| this.bg(theme.fg.alpha(0.09)))
        .when(!focused, |this| this.hover(|style| style.bg(theme.hover)))
        .on_click(cx.listener(move |model, _, _, cx| model.open_connection(id, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                model.open_connection_menu(id, event.position, cx);
            }),
        )
        .child(super::tile(
            super::protocol_icon(connection.spec.protocol()),
            focused,
            px(34.0),
            &theme,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    truncated_with_tooltip("name", connection.name.clone())
                        .text_size(FONT_BODY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    truncated_with_tooltip("address", address)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim),
                ),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(SPACE_2)
                .when(
                    !running
                        && super::licence::badge_protocol(
                            model,
                            connection.spec.protocol(),
                            connection.spec.role(),
                        ),
                    |this| {
                        this.child(super::licence::pro_badge(
                            ElementId::NamedInteger("connection-pro".into(), id.0),
                            cx,
                        ))
                    },
                )
                .when_some(via_remote, |this, site| {
                    this.child(
                        div()
                            .id(ElementId::NamedInteger("via-remote".into(), id.0))
                            .child(vt_ui::icon(Icon::Waypoints, ICON_SM, theme.accent))
                            .tooltip(move |_, cx| {
                                vt_ui::components::Tooltip::view(
                                    format!(
                                        "Through Voltrus Remote: this address is in a network \
                                         of {site}, joined on this computer."
                                    )
                                    .into(),
                                    cx,
                                )
                            }),
                    )
                })
                .when(needs_secret, |this| {
                    this.child(
                        div()
                            .id(ElementId::NamedInteger("needs-secret".into(), id.0))
                            .child(vt_ui::icon(Icon::CircleAlert, ICON_SM, theme.warning))
                            .tooltip(|_, cx| {
                                vt_ui::components::Tooltip::view(
                                    "Synced from another computer: enter its password here \
                                     once. Passwords are never synced."
                                        .into(),
                                    cx,
                                )
                            }),
                    )
                })
                .when(locked && !needs_secret, |this| {
                    this.child(
                        div()
                            .id(ElementId::NamedInteger("read-only".into(), id.0))
                            .child(vt_ui::icon(Icon::Lock, ICON_SM, theme.fg_dim))
                            .tooltip(|_, cx| {
                                vt_ui::components::Tooltip::view(
                                    "Shared by your team: you can open and connect it; its \
                                     creator edits it."
                                        .into(),
                                    cx,
                                )
                            }),
                    )
                })
                .when_some(state.filter(|_| running), |this, (color, _)| {
                    this.child(status_dot(color))
                }),
        )
        // Over the row's end, so the name and address keep its whole width.
        .child(
            div()
                .absolute()
                .right(SPACE_3)
                .flex()
                .items_center()
                .rounded_full()
                .bg(theme.elevated)
                .invisible()
                .group_hover(group.clone(), |style| style.visible())
                .when(!locked || needs_secret, |this| {
                    this.child(
                        IconButton::new(ElementId::NamedInteger("edit".into(), id.0), Icon::Pencil)
                            .size(px(28.0))
                            .tooltip(if locked { "Enter password" } else { "Edit" })
                            .on_click(cx.listener(move |model, _, window, cx| {
                                cx.stop_propagation();
                                model.open_editor(EditorKind::Master, Some(id), window, cx);
                            })),
                    )
                })
                .child(
                    IconButton::new(
                        ElementId::NamedInteger("toggle".into(), id.0),
                        if running { Icon::Unplug } else { Icon::Play },
                    )
                    .size(px(28.0))
                    .tooltip(match (running, simulator) {
                        (true, true) => "Stop simulator",
                        (true, false) => "Disconnect",
                        (false, true) => "Start simulator",
                        (false, false) => "Connect",
                    })
                    .on_click(cx.listener(move |model, _, window, cx| {
                        cx.stop_propagation();
                        if model.is_running(id) {
                            model.disconnect(id, cx);
                        } else if model
                            .workspace
                            .connection(id)
                            .is_some_and(|saved| saved.needs_secret)
                        {
                            model.ask_for_secret(id, window, cx);
                        } else {
                            model.launch(id, cx);
                        }
                    })),
                ),
        )
        .into_any_element()
}

/// "Map a device from its manual": the assistant's drop flow.
fn map_from_manual(cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    div()
        .id("map-from-manual")
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .mx(SPACE_4)
        .mt(SPACE_4)
        .px(SPACE_4)
        .py(SPACE_3)
        .rounded(RADIUS_MD)
        .cursor_pointer()
        .hover(|style| style.bg(theme.hover))
        .on_click(cx.listener(|model, _, window, cx| model.open_assistant(window, cx)))
        .child(vt_ui::icon(Icon::Sparkles, ICON_LG, theme.accent))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(truncated("Map a device from its manual")),
                )
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim)
                        .child(truncated("PDF, CSV or Excel")),
                ),
        )
}

/// The way to every command, first in the sidebar.
fn search(cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    div()
        .id("palette-hint")
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_4)
        .mx(SPACE_6)
        .mt(SPACE_3)
        .mb(SPACE_6)
        .px(SPACE_6)
        .h(CONTROL_LG)
        .rounded_full()
        .bg(if theme.dark {
            theme.surface
        } else {
            theme.fg.alpha(0.05)
        })
        .text_color(theme.fg_dim)
        .cursor_pointer()
        .hover(|style| style.text_color(theme.fg))
        .on_click(cx.listener(|model, _, window, cx| {
            model.open_palette(Mode::Commands, window, cx);
        }))
        .child(vt_ui::icon(Icon::Search, ICON_MD, theme.fg_dim))
        .child(div().flex_1().min_w_0().child(truncated("Search or run")))
        .child(
            div()
                .flex_none()
                .text_size(FONT_SMALL)
                .child(vt_ui::shortcut("⌘K")),
        )
}

/// The version, the plan (sold builds) and the theme.
fn footer(model: &AppModel, cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(SPACE_3)
        .pl(SPACE_7)
        .pr(SPACE_4)
        .py(SPACE_4)
        .text_size(FONT_SMALL)
        .text_color(theme.fg_dim)
        .child(concat!("Version ", env!("CARGO_PKG_VERSION")))
        .children(super::licence::status_item(model, cx))
        .child(div().flex_1())
        .child(
            IconButton::new("theme", Icon::Palette)
                .tooltip(format!("Theme: {}", theme.name))
                .on_click(cx.listener(|model, _, window, cx| {
                    model.open_palette(Mode::Themes, window, cx);
                })),
        )
}
