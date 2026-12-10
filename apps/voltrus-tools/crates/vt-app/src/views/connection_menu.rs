//! A saved connection's context menu (right-click in the sidebar): its
//! session, edit, sharing with a team, "Don't sync" and delete.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, ElementId, MouseButton, SharedString, Window, anchored, div, point, px,
};
use vt_protocol::Role;
use vt_ui::Icon;
use vt_ui::components::section_label;
use vt_ui::theme::*;

use crate::model::editor::EditorKind;
use crate::model::{AppModel, Overlay};

/// One line of the menu: what it does when clicked, or why it can't.
enum Action {
    Session,
    Edit,
    Share(String),
    MakePrivate,
    /// "Don't sync (keep on this computer)" (`true`) or sync it again.
    KeepLocal(bool),
    Renew,
    ManageTeams,
    Delete,
}

struct Item {
    icon: Icon,
    label: SharedString,
    /// A short note on the right ("Renew to use").
    note: Option<&'static str>,
    action: Action,
    danger: bool,
}

pub fn render(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Overlay::ConnectionMenu { connection, at } = model.overlay else {
        return div().into_any_element();
    };
    let Some(saved) = model.workspace.connection(connection) else {
        return div().into_any_element();
    };
    let running = model.is_running(connection);
    let simulator = saved.spec.role() == Role::Simulator;
    let locked = model.connection_locked(saved);

    let mut items = vec![Item {
        icon: if running { Icon::Unplug } else { Icon::Play },
        label: match (running, simulator) {
            (true, true) => "Stop simulator",
            (true, false) => "Disconnect",
            (false, true) => "Start simulator",
            (false, false) => "Connect",
        }
        .into(),
        note: None,
        action: Action::Session,
        danger: false,
    }];
    if !locked || saved.needs_secret {
        items.push(Item {
            icon: Icon::Pencil,
            label: if locked {
                "Enter password…"
            } else {
                "Edit…"
            }
            .into(),
            note: None,
            action: Action::Edit,
            danger: false,
        });
    }
    let mut sharing = Vec::new();
    if model.licensing.has_account() && model.licensing.user.is_some() {
        if !model.licensing.cloud {
            sharing.push(Item {
                icon: Icon::Network,
                label: "Share with team…".into(),
                note: Some("Renew to use"),
                action: Action::Renew,
                danger: false,
            });
        } else if saved.mine() && !locked {
            let teams: Vec<(String, String)> = model
                .licensing
                .user
                .iter()
                .flat_map(|user| user.teams.iter())
                .filter(|team| team.shares() && saved.team.as_deref() != Some(team.id.as_str()))
                .map(|team| (team.id.clone(), team.name.clone()))
                .collect();
            for (id, name) in teams {
                sharing.push(Item {
                    icon: Icon::Network,
                    label: format!("Share with {name}").into(),
                    note: None,
                    action: Action::Share(id),
                    danger: false,
                });
            }
            if saved.team.is_some() {
                sharing.push(Item {
                    icon: Icon::Lock,
                    label: "Make private".into(),
                    note: None,
                    action: Action::MakePrivate,
                    danger: false,
                });
            }
        }
    }
    // Sold builds: keep one connection off the account. Not for a team's
    // connections: made private first, so nobody takes one from the team.
    if model.licensing.has_account() && saved.may_keep_local() && !locked {
        sharing.push(if saved.local_only {
            Item {
                icon: Icon::RefreshCw,
                label: "Sync to my account".into(),
                note: Some("this computer only"),
                action: Action::KeepLocal(false),
                danger: false,
            }
        } else {
            Item {
                icon: Icon::Lock,
                label: "Don't sync (keep on this computer)".into(),
                note: None,
                action: Action::KeepLocal(true),
                danger: false,
            }
        });
    }
    if model.licensing.has_account() && model.licensing.user.is_some() {
        sharing.push(Item {
            icon: Icon::Building,
            label: "Manage teams…".into(),
            note: Some("console"),
            action: Action::ManageTeams,
            danger: false,
        });
    }
    let delete = (!locked).then(|| Item {
        icon: Icon::Trash,
        label: "Delete".into(),
        note: None,
        action: Action::Delete,
        danger: true,
    });

    let hover = theme.hover;
    let mut index = 0_u64;
    let mut line = |item: Item, cx: &mut Context<AppModel>| -> AnyElement {
        index += 1;
        let color = if item.danger {
            theme.danger
        } else {
            theme.fg_muted
        };
        let action = item.action;
        div()
            .id(ElementId::NamedInteger("connection-menu".into(), index))
            .flex()
            .items_center()
            .gap(SPACE_4)
            .h(px(28.0))
            .px(SPACE_4)
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .text_size(FONT_BODY)
            .text_color(if item.danger { theme.danger } else { theme.fg })
            .hover(move |style| style.bg(hover))
            .child(vt_ui::icon(item.icon, ICON_MD, color))
            .child(div().flex_1().min_w_0().truncate().child(item.label))
            .when_some(item.note, |this, note| {
                this.child(
                    div()
                        .flex_none()
                        .text_size(FONT_CAPTION)
                        .text_color(if matches!(action, Action::Renew) {
                            theme.warning
                        } else {
                            theme.fg_dim
                        })
                        .child(note),
                )
            })
            .on_click(cx.listener(move |model, _, window, cx| match &action {
                Action::Session => {
                    model.close_overlay(window, cx);
                    if model.is_running(connection) {
                        model.disconnect(connection, cx);
                    } else if model
                        .workspace
                        .connection(connection)
                        .is_some_and(|saved| saved.needs_secret)
                    {
                        model.ask_for_secret(connection, window, cx);
                    } else {
                        model.launch(connection, cx);
                    }
                }
                Action::Edit => {
                    model.open_editor(EditorKind::Master, Some(connection), window, cx);
                }
                Action::Share(team) => {
                    model.share_connection(connection, Some(team.clone()), window, cx);
                }
                Action::MakePrivate => model.share_connection(connection, None, window, cx),
                Action::KeepLocal(local) => {
                    model.keep_connection_local(connection, *local, window, cx);
                }
                Action::Renew => {
                    model.close_overlay(window, cx);
                    model.see_plans(cx);
                }
                Action::ManageTeams => model.manage_teams(window, cx),
                Action::Delete => {
                    // Through the editor, which asks twice.
                    model.open_editor(EditorKind::Master, Some(connection), window, cx);
                    if let Some(editor) = model.editor_mut() {
                        editor.confirm_delete = true;
                    }
                }
            }))
            .into_any_element()
    };
    let session: Vec<AnyElement> = items.into_iter().map(|item| line(item, cx)).collect();
    let has_sharing = !sharing.is_empty();
    let sharing: Vec<AnyElement> = sharing.into_iter().map(|item| line(item, cx)).collect();
    let delete = delete.map(|item| line(item, cx));
    let separator = || div().flex_none().my(SPACE_2).h(px(1.0)).bg(theme.border);
    // Many teams make a long menu: it keeps inside the window and scrolls.
    let fit = vt_ui::popover::fit(at.y, px(2.0), window.viewport_size().height, SPACE_4);

    div()
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, _, window, cx| model.close_overlay(window, cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|model, _, window, cx| model.close_overlay(window, cx)),
        )
        .child(
            anchored()
                .position(at)
                .anchor(fit.corner(false))
                .offset(point(px(2.0), fit.offset_y(px(2.0))))
                .snap_to_window_with_margin(SPACE_4)
                .child(
                    div()
                        .id("connection-menu")
                        .flex()
                        .flex_col()
                        .w(px(264.0))
                        .max_h(fit.max_height)
                        .p(SPACE_3)
                        .rounded(RADIUS_LG)
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow(theme.shadow(Elevation::Popover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_none()
                                .px(SPACE_4)
                                .py(SPACE_2)
                                .child(section_label(saved.name.clone(), cx)),
                        )
                        .child(
                            div()
                                .id("connection-menu-items")
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_h_0()
                                .gap(SPACE_1)
                                .overflow_y_scroll()
                                .children(session)
                                .when(has_sharing, |this| {
                                    this.child(separator()).children(sharing)
                                })
                                .when_some(delete, |this, delete| {
                                    this.child(separator()).child(delete)
                                }),
                        ),
                ),
        )
        .into_any_element()
}
