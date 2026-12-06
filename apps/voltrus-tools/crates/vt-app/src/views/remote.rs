//! Voltrus Remote sites: the sidebar group and a site's card with the join
//! steps.

use gpui::prelude::*;
use gpui::{
    AnyElement, ClickEvent, Context, ElementId, FontWeight, MouseButton, SharedString, Window,
    anchored, div, point, px,
};
use vt_app_core::remote::{Join, Site};
use vt_ui::Icon;
use vt_ui::components::{Button, IconButton, pill, section_label, truncated_with_tooltip};
use vt_ui::theme::*;

use crate::model::remote::SITES_URL;
use crate::model::{AppModel, Overlay};

/// The sidebar's "Remote sites" group: the sites, or what unlocks them.
pub fn section(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let signed_in = model.licensing.user.is_some();
    let cloud = model.licensing.cloud && signed_in;
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .px(SPACE_6)
        .pr(SPACE_4)
        .h(px(24.0))
        .child(section_label("Remote sites", cx))
        .when(cloud, |this| {
            this.child(
                IconButton::new("remote-refresh", Icon::RefreshCw)
                    .size(px(20.0))
                    .tooltip("Refresh Remote sites")
                    .on_click(cx.listener(|model, _, _, cx| model.refresh_remote_sites(cx))),
            )
        });
    let mut group = div().flex().flex_col().gap(SPACE_2).child(header);
    if !cloud {
        // Locked: what it does, and what unlocks it.
        let lapsed = model.cloud_lapsed();
        let (title, action) = if lapsed {
            ("Renew to use", "Renew")
        } else {
            ("With Voltrus Tools Pro", "See plans")
        };
        let color = if lapsed { theme.warning } else { theme.fg_dim };
        return group
            .child(
                div()
                    .id("remote-locked")
                    .debug_selector(|| "remote-locked".into())
                    .flex()
                    .flex_col()
                    .gap(SPACE_1)
                    .mx(SPACE_4)
                    .px(SPACE_5)
                    .py(SPACE_3)
                    .rounded(RADIUS_MD)
                    .border_1()
                    .border_color(if lapsed {
                        theme.warning.alpha(0.3)
                    } else {
                        theme.border
                    })
                    .text_size(FONT_SMALL)
                    .child(
                        div()
                            .text_color(theme.fg_muted)
                            .child("Reach devices behind your Voltrus Remote sites from here."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_color(color).child(title))
                            .child(
                                div()
                                    .id("remote-unlock")
                                    .px(SPACE_3)
                                    .py(SPACE_1)
                                    .rounded(RADIUS_SM)
                                    .cursor_pointer()
                                    .text_color(if lapsed { theme.warning } else { theme.accent })
                                    .font_weight(FontWeight::MEDIUM)
                                    .hover(|style| style.bg(theme.hover))
                                    .on_click(cx.listener(|model, _, _, cx| model.see_plans(cx)))
                                    .child(action),
                            ),
                    )
                    .tooltip(|_, cx| {
                        vt_ui::components::Tooltip::view(
                            "Remote sites are a cloud service: they need an active Voltrus Tools \
                             Pro subscription or Team seat."
                                .into(),
                            cx,
                        )
                    }),
            )
            .into_any_element();
    }
    let remote = &model.remote;
    match &remote.sites {
        None => {
            group = group.child(hint(
                if remote.loading {
                    "Loading Remote sites…"
                } else {
                    remote
                        .error
                        .as_deref()
                        .unwrap_or("Remote sites load with sync.")
                },
                cx,
            ));
        }
        Some(sites) if sites.is_empty() => {
            group = group.child(
                div()
                    .id("remote-empty")
                    .px(SPACE_6)
                    .py(SPACE_2)
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.fg_muted))
                    .on_click(|_, _, cx| cx.open_url(SITES_URL))
                    .child("No Remote sites yet. Add them in the Voltrus console."),
            );
        }
        Some(sites) => {
            let rows: Vec<AnyElement> = sites
                .iter()
                .enumerate()
                .map(|(index, site)| row(model, index, site, cx))
                .collect();
            group = group.children(rows);
            if let Some(error) = &remote.error {
                group = group.child(hint(error, cx));
            }
        }
    }
    group.into_any_element()
}

fn hint(text: &str, cx: &Context<AppModel>) -> impl IntoElement {
    div()
        .px(SPACE_6)
        .py(SPACE_2)
        .text_size(FONT_SMALL)
        .text_color(theme(cx).fg_dim)
        .child(SharedString::from(text.to_owned()))
}

fn row(model: &AppModel, index: usize, site: &Site, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let joined = model.remote_joined(&site.id);
    let selected =
        matches!(&model.overlay, Overlay::RemoteSite { site: open, .. } if *open == site.id);
    let owner = match site.team_id.as_deref() {
        Some(team) => model.team_name(team).unwrap_or_else(|| "Team".to_owned()),
        None => "Yours".to_owned(),
    };
    let networks = if site.subnets.is_empty() {
        "no networks listed".to_owned()
    } else {
        site.subnets.join(", ")
    };
    let detail: SharedString = format!("{owner} · {networks}").into();
    let id = site.id.clone();
    let key = u64::try_from(index).unwrap_or(0);
    div()
        .id(ElementId::NamedInteger("remote-site".into(), key))
        .flex()
        .items_center()
        .gap(SPACE_4)
        .mx(SPACE_3)
        .px(SPACE_3)
        .h(px(44.0))
        .rounded(RADIUS_MD)
        .cursor_pointer()
        .when(selected, |this| this.bg(theme.selected))
        .when(!selected, |this| this.hover(|style| style.bg(theme.hover)))
        .on_click(cx.listener(move |model, event: &ClickEvent, _, cx| {
            model.open_remote_site(id.clone(), event.position(), cx);
        }))
        .child(vt_ui::components::protocol_badge(
            Icon::Waypoints,
            if joined { theme.success } else { theme.fg_dim },
            px(28.0),
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    truncated_with_tooltip("remote-name", site.name.clone())
                        .text_size(FONT_BODY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    truncated_with_tooltip("remote-detail", detail)
                        .font_family(MONO)
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_dim),
                ),
        )
        .when(joined, |this| this.child(pill("Joined", theme.success)))
        .into_any_element()
}

/// A site's card: where it is, its networks, and joining it from here.
pub fn render(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Overlay::RemoteSite { site: id, at } = &model.overlay else {
        return div().into_any_element();
    };
    let at = *at;
    let Some(site) = model.remote.site(id).cloned() else {
        return div().into_any_element();
    };
    let joined = model.remote_joined(&site.id);
    let join =
        (model.remote.join.site() == Some(site.id.as_str())).then(|| model.remote.join.clone());
    let dim = |text: String| {
        div()
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(text)
    };

    let mut body = div()
        .id("remote-card-body")
        .flex()
        .flex_col()
        .gap(SPACE_3)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .child(
            div()
                .font_family(MONO)
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(site.login_server.clone()),
        )
        .child(dim(if site.subnets.is_empty() {
            "Networks: none listed".to_owned()
        } else {
            format!("Networks: {}", site.subnets.join(", "))
        }))
        .when_some(site.notes.clone(), |this, notes| this.child(dim(notes)));

    if joined {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .text_size(FONT_SMALL)
                .text_color(theme.success)
                .child(vt_ui::icon(Icon::CircleCheck, ICON_MD, theme.success))
                .child("Joined on this computer. Devices in its networks go via Remote."),
        );
    }

    match join {
        Some(Join::Fetching { .. }) => body = body.child(dim("Getting the join steps…".into())),
        Some(Join::Failed { message, .. }) => {
            body = body.child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.danger)
                    .child(message),
            );
        }
        Some(Join::Steps { steps, .. }) => {
            let steps_list: Vec<AnyElement> = steps
                .steps
                .iter()
                .enumerate()
                .map(|(i, step)| dim(format!("{}. {step}", i + 1)).into_any_element())
                .collect();
            let limits: Vec<AnyElement> = steps
                .limits
                .iter()
                .map(|limit| {
                    div()
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_dim)
                        .child(format!("· {limit}"))
                        .into_any_element()
                })
                .collect();
            let command = steps.command.clone();
            let site_id = site.id.clone();
            body = body
                .child(div().h(px(1.0)).bg(theme.border))
                .children(steps_list)
                .child(
                    div()
                        .p(SPACE_3)
                        .rounded(RADIUS_MD)
                        .bg(theme.bg)
                        .border_1()
                        .border_color(theme.border)
                        .font_family(MONO)
                        .text_size(FONT_CAPTION)
                        .child(steps.command.clone()),
                )
                .children(limits)
                .child(
                    div()
                        .flex()
                        .gap(SPACE_3)
                        .child(
                            Button::new("remote-copy", "Copy command")
                                .icon(Icon::Copy)
                                .compact()
                                .on_click(cx.listener(move |model, _, _, cx| {
                                    model.copy_join_command(command.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new("remote-joined", "I've joined")
                                .primary()
                                .compact()
                                .tooltip("Run the command first; Voltrus Tools never runs it")
                                .on_click(cx.listener(move |model, _, _, cx| {
                                    model.confirm_remote_joined(&site_id, cx);
                                })),
                        )
                        .child(
                            Button::new("remote-cancel", "Cancel")
                                .ghost()
                                .compact()
                                .on_click(cx.listener(|model, _, _, cx| {
                                    model.cancel_remote_join(cx);
                                })),
                        ),
                );
        }
        Some(Join::Idle) | None => {}
    }

    let showing_steps =
        matches!(model.remote.join, Join::Steps { site: ref s, .. } if *s == site.id);
    let mut actions = div().flex().flex_wrap().gap(SPACE_3);
    if !showing_steps {
        let join_id = site.id.clone();
        let button = Button::new(
            "remote-join",
            if joined { "Join again" } else { "How to join" },
        )
        .icon(Icon::Waypoints)
        .compact();
        let button = if joined { button } else { button.primary() };
        actions = actions.child(button.on_click(cx.listener(move |model, _, _, cx| {
            model.join_remote_site(&join_id, cx);
        })));
    }
    if joined {
        let new_id = site.id.clone();
        let leave_id = site.id.clone();
        actions = actions
            .child(
                Button::new("remote-new", "New connection here")
                    .icon(Icon::Plus)
                    .compact()
                    .tooltip(
                        "Opens the editor with the site's network; nothing connects until you do",
                    )
                    .on_click(cx.listener(move |model, _, window, cx| {
                        model.new_connection_on_site(&new_id, window, cx);
                    })),
            )
            .child(
                Button::new("remote-leave", "Mark as left")
                    .ghost()
                    .compact()
                    .tooltip("Forget the join here; end the tunnel with tailscale down")
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.leave_remote_site(&leave_id, cx);
                    })),
            );
    }
    if let Some(url) = site.dashboard_url.clone() {
        actions = actions.child(
            Button::new("remote-dashboard", "Open Remote dashboard")
                .ghost()
                .compact()
                .on_click(move |_, _, cx| cx.open_url(&url)),
        );
    }

    let fit = vt_ui::popover::fit(at.y, px(2.0), window.viewport_size().height, SPACE_4);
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
                .offset(point(px(8.0), fit.offset_y(px(2.0))))
                .snap_to_window_with_margin(SPACE_4)
                .child(
                    div()
                        .id("remote-card")
                        .debug_selector(|| "remote-card".into())
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .w(px(420.0))
                        .max_h(fit.max_height)
                        .p(SPACE_5)
                        .rounded(RADIUS_LG)
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow(theme.shadow(Elevation::Popover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_3)
                                .child(vt_ui::icon(Icon::Waypoints, ICON_MD, theme.fg_muted))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(FONT_EMPHASIS)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(site.name.clone()),
                                ),
                        )
                        .child(body)
                        .child(actions),
                ),
        )
        .into_any_element()
}
