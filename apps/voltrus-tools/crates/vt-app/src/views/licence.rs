//! The Pro sheet (start the trial, subscribe, sign in with Voltrus, restore;
//! in licence-key builds also a legacy key), the upsell in front of a Pro
//! feature, the About sheet, the Pro badge and the licence item in the
//! status bar.
//!
//! Community (free: the Modbus, MQTT and OPC UA clients, a historian viewer
//! of 3 tags over the last 7 days) and Pro (every simulator and protocol, the
//! demo plants, the full historian) are told apart wherever a
//! protocol is offered. Before the trial starts the sheet says how long it
//! lasts, what Community keeps when it ends and what Pro costs, as App
//! Review guideline 3.1.1 asks; the direct download says the same. Prices
//! come from StoreKit or the console, never from the app.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, ElementId, FontWeight, MouseButton, SharedString, div, hsla, px,
};
use vt_protocol::{Protocol, Role};
use vt_store::{GRACE_DAYS, Licence, PRO_MONTHLY, PRO_YEARLY, TRIAL_DAYS, format_date};
use vt_ui::Icon;
use vt_ui::components::{
    Button, IconButton, Tooltip, brand_mark, empty_state, field, kbd, pill, section_label,
    truncated_with_tooltip,
};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::licence::{
    Busy, LICENCE, LicenceConfirm, LicenceDismiss, LicenceMonthly, LicenceYearly, Sheet, Upsell,
    is_free, plural_days as days,
};

/// Everything Pro and the trial cover.
const PROTOCOLS: [&str; 16] = [
    "Modbus",
    "MQTT",
    "BACnet",
    "OPC UA",
    "S7",
    "EtherNet/IP",
    "DNP3",
    "NATS",
    "Serial",
    "CAN",
    "BLE",
    "MTConnect",
    "FANUC CNC",
    "SECS/GEM",
    "IPC-CFX",
    "Historian",
];

/// What Community keeps, in one line.
pub const COMMUNITY: &str =
    "Modbus, MQTT and OPC UA clients and a historian viewer (3 tags, last 7 days) stay free";

/// The trial-ended screen's one line (ellipsised: what stays free comes first).
pub const TRIAL_ENDED: &str = "Still free: Modbus, MQTT, OPC UA clients, historian viewer. \
                               Upgrade for simulators and all protocols.";

/// A small "Pro" pill beside a protocol (or the demo) Community lacks, with
/// what it means on hover.
pub fn pro_badge(id: impl Into<ElementId>, cx: &App) -> impl IntoElement {
    let color = theme(cx).warning;
    div()
        .id(id)
        .flex_none()
        .child(pill("Pro", color))
        .tooltip(|_, cx| {
            Tooltip::view(
                "Part of Voltrus Tools Pro. Community includes the Modbus, MQTT and OPC UA \
                 clients and a historian viewer."
                    .into(),
                cx,
            )
        })
}

/// Whether to badge `protocol` in `role` as Pro here.
pub fn badge_protocol(model: &AppModel, protocol: Protocol, role: Role) -> bool {
    model.licensing.sells() && model.licensing.locked(protocol, role)
}

/// Whether to badge a protocol offered for both roles (welcome, palette):
/// only when even its client is Pro.
pub fn badge_any_role(model: &AppModel, protocol: Protocol) -> bool {
    badge_protocol(model, protocol, Role::Client)
}

/// Whether to badge the network scan as Pro.
pub fn badge_scan(model: &AppModel) -> bool {
    model.licensing.sells() && model.licensing.scan_locked()
}

/// Whether to badge the demo plants as Pro.
pub fn badge_demo(model: &AppModel) -> bool {
    model.licensing.sells() && model.licensing.demo_locked()
}

/// The Community, trial or Pro state in the status bar; nothing for the old
/// unlock or source builds.
pub fn status_item(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let theme = theme(cx).clone();
    let (glyph, text, color) = match model.licensing.licence {
        Licence::NotStarted => (
            Icon::Play,
            "Community · Try Pro free".to_owned(),
            theme.accent,
        ),
        Licence::Trial { days_left, .. } => (
            Icon::Clock,
            format!("Trial · {} left", days(days_left)),
            if days_left <= 3 {
                theme.warning
            } else {
                theme.accent
            },
        ),
        Licence::Expired => (Icon::Zap, "Community · Upgrade".to_owned(), theme.accent),
        Licence::Pro {
            grace: true,
            expires_at,
            ..
        } => (
            Icon::CircleAlert,
            match expires_at {
                Some(ends) => format!("Pro ended {} · checking renewal", format_date(ends)),
                None => "Pro · checking renewal".to_owned(),
            },
            theme.warning,
        ),
        Licence::Pro {
            expires_at: Some(ends),
            ..
        } => (
            Icon::CircleCheck,
            format!("Pro until {}", format_date(ends)),
            theme.fg_muted,
        ),
        Licence::Pro { .. } => (Icon::CircleCheck, "Pro".to_owned(), theme.fg_muted),
        Licence::Fallback { cutoff } => (
            Icon::CircleCheck,
            format!("Pro (fallback: builds up to {})", format_date(cutoff)),
            theme.fg_muted,
        ),
        Licence::Unlocked | Licence::Unrestricted => return None,
    };
    let hover = theme.hover;
    Some(
        div()
            .id("licence-status")
            .flex()
            .items_center()
            .gap(SPACE_2)
            .px(SPACE_3)
            .rounded(RADIUS_SM)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .text_color(color)
            .font_weight(FontWeight::MEDIUM)
            .on_click(cx.listener(|model, _, _, cx| {
                model.open_licence_sheet(Sheet::Unlock, cx);
            }))
            .child(vt_ui::icon(glyph, ICON_SM, color))
            .child(text)
            .into_any_element(),
    )
}

/// The open sheet, or nothing.
pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(sheet) = model.licensing.sheet else {
        return div().into_any_element();
    };
    let theme = theme(cx).clone();
    let licensing = &model.licensing;
    let (title, lead, body) = match sheet {
        Sheet::Unlock => unlock_text(model),
        Sheet::Upsell(upsell) => upsell_text(model, upsell),
        Sheet::About => about_text(model),
        Sheet::AiPlus => {
            let (title, lead) = super::ai_plus::text(model);
            (title, lead, vec![Part::AiPlus])
        }
        Sheet::Settings => (
            "Settings".into(),
            format!("Voltrus Tools {}", env!("CARGO_PKG_VERSION")).into(),
            Vec::new(),
        ),
    };
    // The trial-ended screen keeps its lead to one line.
    let one_line = sheet == Sheet::Unlock && licensing.licence == Licence::Expired;

    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        // Keeps the sheet off the window's edges; with max_h_full below, a tall
        // sheet scrolls its body and keeps the title and the buttons in view.
        .p(SPACE_10)
        .bg(hsla(0.0, 0.0, 0.0, if theme.dark { 0.5 } else { 0.25 }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, _, window, cx| model.close_licence_sheet(window, cx)),
        )
        .child(
            div()
                .id("licence-sheet")
                .track_focus(&licensing.focus)
                .key_context(LICENCE)
                .on_action(cx.listener(|model, _: &LicenceConfirm, window, cx| {
                    model.licence_confirm(window, cx);
                }))
                .on_action(cx.listener(|model, _: &LicenceDismiss, window, cx| {
                    model.close_licence_sheet(window, cx);
                }))
                .on_action(cx.listener(|model, _: &LicenceMonthly, _, cx| {
                    model.select_plan(PRO_MONTHLY, cx);
                }))
                .on_action(cx.listener(|model, _: &LicenceYearly, _, cx| {
                    model.select_plan(PRO_YEARLY, cx);
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .w(px(if matches!(sheet, Sheet::Upsell(_)) {
                    480.0
                } else {
                    560.0
                }))
                .max_w_full()
                .max_h_full()
                .rounded(RADIUS_XL)
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow(theme.shadow(Elevation::Modal))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_start()
                        .gap(SPACE_7)
                        .p(SPACE_8)
                        .child(brand_mark(px(48.0)))
                        .child(
                            // min_w_0 gives the title and the lead a width to wrap at;
                            // without it they keep their one-line width and run past
                            // the sheet's edge.
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(SPACE_3)
                                .child(
                                    div()
                                        .text_size(FONT_DISPLAY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(FONT_EMPHASIS)
                                        .text_color(theme.fg_muted)
                                        .map(|this| {
                                            if one_line {
                                                this.child(truncated_with_tooltip(
                                                    "licence-lead",
                                                    lead,
                                                ))
                                            } else {
                                                this.child(lead)
                                            }
                                        }),
                                ),
                        )
                        .child(
                            IconButton::new("licence-close", Icon::X)
                                .tooltip("Close  esc")
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.close_licence_sheet(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .id("licence-body")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap(SPACE_7)
                        .px(SPACE_8)
                        .pb(SPACE_8)
                        .children(
                            body.into_iter()
                                .map(|part| part.render(model, &theme, cx))
                                .collect::<Vec<_>>(),
                        )
                        .when_some(account_row(model, cx), |this, row| this.child(row))
                        .when(sheet == Sheet::Settings, |this| {
                            this.children(super::ai_plus::settings_row(model, cx))
                                .children(settings_body(model, cx))
                        })
                        .when_some(key_entry(model, sheet, cx), |this, entry| this.child(entry)),
                )
                .when_some(licensing.notice.as_ref(), |this, (message, failed)| {
                    let color = if *failed { theme.danger } else { theme.success };
                    this.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_start()
                            .gap(SPACE_4)
                            .mx(SPACE_8)
                            .mb(SPACE_6)
                            .px(SPACE_6)
                            .py(SPACE_4)
                            .rounded(RADIUS_MD)
                            .bg(color.alpha(0.1))
                            .border_1()
                            .border_color(color.alpha(0.3))
                            .text_size(FONT_SMALL)
                            .text_color(color)
                            .child(vt_ui::icon(
                                if *failed {
                                    Icon::CircleAlert
                                } else {
                                    Icon::Info
                                },
                                ICON_MD,
                                color,
                            ))
                            // A bare text child gets no width to wrap at and runs past the box; the
                            // flex_1 + min_w_0 container lets long messages wrap inside it.
                            .child(div().flex_1().min_w_0().child(message.clone())),
                    )
                })
                .child(footer(model, sheet, cx)),
        )
        .into_any_element()
}

/// The Settings sheet above the account row: appearance and themes, the
/// usage ping (sold builds), the update check (the direct download on a
/// Mac) and the data folder.
fn settings_body(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    use vt_app_core::Appearance;
    use vt_ui::components::{Segment, checkbox, segmented};

    let theme = theme(cx).clone();
    let ui = &model.workspace.ui;
    let group = |title: &'static str, cx: &App| {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(section_label(title, cx))
    };
    let caption = |text: SharedString| {
        div()
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(text)
    };
    let mut parts = Vec::new();

    let appearance = ui.appearance;
    let segments = [
        ("System", Appearance::System),
        ("Light", Appearance::Light),
        ("Dark", Appearance::Dark),
    ]
    .into_iter()
    .map(|(label, option)| {
        Segment::new(
            label,
            appearance == option,
            cx.listener(move |model, _, window, cx| model.set_appearance(option, window, cx)),
        )
    })
    .collect();
    parts.push(
        group("Appearance", cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .child(segmented("settings-appearance", segments, cx))
                    .child(div().flex_1())
                    .child(
                        Button::new("settings-theme", "Choose theme…")
                            .icon(Icon::Palette)
                            .on_click(cx.listener(|model, _, window, cx| {
                                model.close_licence_sheet(window, cx);
                                model.open_palette(crate::model::palette::Mode::Themes, window, cx);
                            })),
                    ),
            )
            .child(caption(
                format!(
                    "Dark theme: {} · Light theme: {}",
                    ui.dark_theme, ui.light_theme
                )
                .into(),
            ))
            .into_any_element(),
    );

    if model.licensing.has_account() {
        parts.push(sync_group(model, cx));
    }

    if model.licensing.pings() || model.licensing.has_account() {
        let mut privacy = group("Privacy", cx);
        if model.licensing.pings() {
            let enabled = model.licensing.ping_enabled;
            privacy = privacy.child(
                div()
                    .id("usage-ping")
                    .child(checkbox(
                        "usage-ping-check",
                        enabled,
                        "Send anonymous daily usage ping",
                        cx.listener(move |model, _, _, cx| {
                            model.set_usage_ping(!enabled, cx);
                        }),
                        cx,
                    ))
                    .tooltip(|_, cx| {
                        Tooltip::view(
                            "Once a day: the app version, the system, the build, the plan \
                             and a random install id. Nothing about your connections, \
                             devices, data or account. Also off with VOLTRUS_NO_PING=1."
                                .into(),
                            cx,
                        )
                    }),
            );
        }
        if model.licensing.has_account() {
            let allowed = model.workspace.ai_chat_consent >= vt_store::ai::CHAT_CONSENT_VERSION;
            privacy = privacy.child(
                div()
                    .id("chat-consent")
                    .child(checkbox(
                        "chat-consent-check",
                        allowed,
                        "Let the assistant read live values and log lines",
                        cx.listener(move |model, _, _, cx| {
                            model.set_chat_consent(!allowed, cx);
                        }),
                        cx,
                    ))
                    .tooltip(|_, cx| {
                        Tooltip::view(
                            "AI Plus chat: the point values and log lines the assistant reads \
                             for you go through Voltrus to Cloudflare Workers AI, with host \
                             names and IP addresses masked. Off: the chat still answers, \
                             but can't read them."
                                .into(),
                            cx,
                        )
                    }),
            );
        }
        parts.push(privacy.into_any_element());
    }

    #[cfg(not(feature = "store"))]
    if model.update.checks() {
        let enabled = model.update.enabled;
        parts.push(
            group("Updates", cx)
                .child(
                    div()
                        .id("update-check")
                        .child(checkbox(
                            "update-check-box",
                            enabled,
                            "Check for updates once a day",
                            cx.listener(move |model, _, _, cx| {
                                model.set_update_check(!enabled, cx);
                            }),
                            cx,
                        ))
                        .tooltip(|_, cx| {
                            Tooltip::view(
                                "Once a day: asks dl-voltrus-tools.voltrus.id whether a newer \
                                 version is out, sending only this version, the system and \
                                 the processor type. A newer one shows a banner with a download \
                                 link; nothing is installed for you."
                                    .into(),
                                cx,
                            )
                        }),
                )
                .into_any_element(),
        );
    }

    let folder: Option<std::path::PathBuf> = model.data_folder();
    let reveal = if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(target_os = "windows") {
        "Show in Explorer"
    } else {
        "Open folder"
    };
    parts.push(
        group("Data", cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(MONO)
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(truncated_with_tooltip(
                                "settings-folder",
                                match &folder {
                                    Some(folder) => folder.display().to_string(),
                                    None => "Not saved this session".to_owned(),
                                },
                            )),
                    )
                    .when_some(folder, |this, folder| {
                        this.child(
                            Button::new("settings-reveal", reveal)
                                .icon(Icon::Folder)
                                .on_click(move |_, _, cx| cx.reveal_path(&folder)),
                        )
                    }),
            )
            .child(caption(
                "Saved connections, layout and settings. Passwords are kept in the system's \
                 vault, not in this folder."
                    .into(),
            ))
            .into_any_element(),
    );
    parts
}

/// Settings ▸ Sync (sold builds): the switch, what it syncs, and the
/// question asked once it is turned off with private copies on the account.
fn sync_group(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    use vt_ui::components::checkbox;

    let theme = theme(cx).clone();
    let on = !model.workspace.sync_off;
    let caption = |text: &'static str| {
        div()
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(text)
    };
    let note = if model.licensing.user.is_none() {
        "Sign in with a Pro subscription or Team seat to sync. Passwords, tokens and keys never \
         leave this computer."
    } else if on {
        "Names and settings of your connections, never their passwords, tokens or keys. To keep \
         one on this computer only, right-click it and choose Don't sync. Connections shared \
         with a team keep syncing with the team."
    } else {
        "Nothing is uploaded. Connections shared with your team stay here as copies that don't \
         sync."
    };
    div()
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .child(section_label("Sync", cx))
        .child(div().id("sync-enabled").child(checkbox(
            "sync-enabled-check",
            on,
            "Sync saved connections to my Voltrus account",
            cx.listener(move |model, _, _, cx| model.set_sync_enabled(!on, cx)),
            cx,
        )))
        .child(caption(note))
        .when(model.sync.ask_remove, |this| {
            let count = model.workspace.removable_from_account();
            this.child(
                div()
                    .id("sync-off-question")
                    .flex()
                    .flex_col()
                    .gap(SPACE_4)
                    .p(SPACE_5)
                    .rounded(RADIUS_MD)
                    .border_1()
                    .border_color(theme.border_strong)
                    .bg(theme.elevated)
                    .child(
                        div()
                            .text_size(FONT_BODY)
                            .text_color(theme.fg)
                            .child(if count == 1 {
                                "1 connection from this computer is still on your Voltrus \
                                 account. Remove it from the account too?"
                                    .to_owned()
                            } else {
                                format!(
                                    "{count} connections from this computer are still on your \
                                     Voltrus account. Remove them from the account too?"
                                )
                            }),
                    )
                    .child(caption(
                        "They stay on this computer either way. Removing deletes them from \
                         your other computers too; connections shared with a team stay with \
                         the team.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_4)
                            .child(
                                Button::new("sync-off-keep", "Keep on account")
                                    .compact()
                                    .on_click(cx.listener(|model, _, _, cx| {
                                        model.answer_sync_off(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("sync-off-remove", "Remove from account")
                                    .compact()
                                    .on_click(cx.listener(|model, _, _, cx| {
                                        model.answer_sync_off(true, cx);
                                    })),
                            ),
                    ),
            )
        })
        .into_any_element()
}

/// Store builds, signed out: what the account row says. Pro needs no
/// account in the App Store build (App Review 5.1.1(v)).
pub const ACCOUNT_OPTIONAL: &str =
    "No account needed. Sign in any time to sync your connections across computers.";

/// Under the account row while the sign-in sheet hasn't answered for a while.
const SIGN_IN_SHEET_SLOW: &str = "Sign-in window didn't open?";

/// The account row's button that starts deleting the Voltrus account.
const DELETE_ACCOUNT: &str = "Delete account…";

/// Under "Delete account…": where it is confirmed and what it removes.
fn delete_account_note(app_store: bool) -> String {
    let apple = if app_store {
        " App Store subscriptions are managed in your Apple Account settings."
    } else {
        ""
    };
    format!(
        "Opens console.voltrus.id to confirm. Deleting removes your Voltrus account and its \
         synced data.{apple}"
    )
}

/// The account row's "Sign in".
fn sign_in_button(busy: Option<Busy>, cx: &mut Context<AppModel>) -> Button {
    Button::new(
        "licence-sign-in",
        if busy == Some(Busy::SignIn) {
            "Signing in…"
        } else {
            "Sign in"
        },
    )
    .disabled(busy.is_some())
    .on_click(cx.listener(|model, _, window, cx| model.sign_in(window, cx)))
}

/// Sold builds: the Voltrus account, with Sign in or Sign out.
fn account_row(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let licensing = &model.licensing;
    if !licensing.shows_account_row() {
        return None;
    }
    let theme = theme(cx).clone();
    let busy = licensing.busy;
    let (text, button) = match &licensing.user {
        Some(user) => (
            if user.email.is_empty() {
                "Signed in to Voltrus.".to_owned()
            } else {
                format!("Signed in as {}", user.email)
            },
            Button::new(
                "licence-sign-out",
                if busy == Some(Busy::SignOut) {
                    "Signing out…"
                } else {
                    "Sign out"
                },
            )
            .ghost()
            .disabled(busy.is_some())
            .on_click(cx.listener(|model, _, _, cx| model.sign_out(cx))),
        ),
        // The direct download buys Pro on voltrus.id for an account; the
        // App Store sells it without one (App Review 5.1.1(v)).
        None if vt_store::license_build() => (
            "Pro and Team come with your Voltrus account.".to_owned(),
            sign_in_button(busy, cx),
        ),
        None => (ACCOUNT_OPTIONAL.to_owned(), sign_in_button(busy, cx)),
    };
    let check = (licensing.user.is_some() && !licensing.licence.paid()).then(|| {
        Button::new(
            "licence-check",
            if busy == Some(Busy::Check) {
                "Checking…"
            } else {
                "Check again"
            },
        )
        .ghost()
        .icon(Icon::RefreshCw)
        .disabled(busy.is_some())
        .on_click(cx.listener(|model, _, _, cx| model.check_subscription(cx)))
    });
    Some(
        div()
            .flex()
            .items_center()
            .gap(SPACE_4)
            .p(SPACE_5)
            .rounded(RADIUS_LG)
            .border_1()
            .border_color(theme.border)
            .child(vt_ui::icon(Icon::Voltrus, ICON_MD, theme.fg_muted))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_2)
                    .flex_1()
                    .min_w_0()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(text)
                    .when(licensing.user.is_some(), |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(SPACE_1)
                                .child(
                                    Button::new("licence-delete-account", DELETE_ACCOUNT)
                                        .ghost()
                                        .compact()
                                        .disabled(busy.is_some())
                                        .on_click(cx.listener(|model, _, _, cx| {
                                            model.delete_account(cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .debug_selector(|| "licence-delete-account-note".to_owned())
                                        .text_size(FONT_SMALL)
                                        .child(delete_account_note(vt_store::store_build())),
                                ),
                        )
                    })
                    .when(
                        licensing.offer_browser && busy == Some(Busy::SignIn),
                        |this| {
                            this.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(SPACE_3)
                                    .child(
                                        div()
                                            .debug_selector(|| "licence-sign-in-slow".to_owned())
                                            .child(SIGN_IN_SHEET_SLOW),
                                    )
                                    .child(
                                        Button::new(
                                            "licence-sign-in-browser",
                                            "Continue in your browser",
                                        )
                                        .ghost()
                                        .compact()
                                        .on_click(
                                            cx.listener(|model, _, _, cx| {
                                                model.continue_sign_in_in_browser(cx);
                                            }),
                                        ),
                                    ),
                            )
                        },
                    ),
            )
            .children(check)
            .child(button)
            .into_any_element(),
    )
}

/// Licence-key builds: the legacy key field with Activate (and Move licence
/// here once the server says the key is in use on another Mac), on the Pro
/// sheet when "Enter licence key" opened it.
fn key_entry(model: &AppModel, sheet: Sheet, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let licensing = &model.licensing;
    if !licensing.uses_keys()
        || !licensing.show_key
        || sheet != Sheet::Unlock
        || licensing.licence.paid()
    {
        return None;
    }
    let busy = licensing.busy;
    let activate = Button::new(
        "licence-activate",
        if busy == Some(Busy::Activate) {
            "Activating…"
        } else {
            "Activate"
        },
    )
    .icon(Icon::LockOpen)
    .primary()
    .disabled(busy.is_some())
    .on_click(cx.listener(|model, _, _, cx| model.activate_key(false, cx)));
    let mut row = div()
        .flex()
        .items_end()
        .gap(SPACE_4)
        .child(div().flex_1().min_w_0().child(field(
            "Licence key",
            licensing.key_input.clone(),
            cx,
        )))
        .child(activate);
    if licensing.seat_limit {
        let label = match (busy, licensing.confirm) {
            (Some(Busy::Move), _) => "Moving…",
            (_, Some(Busy::Move)) => "Confirm: move here",
            _ => "Move licence here",
        };
        row = row.child(
            Button::new("licence-move", label)
                .disabled(busy.is_some())
                .on_click(cx.listener(|model, _, _, cx| model.activate_key(true, cx))),
        );
    }
    Some(row.into_any_element())
}

/// One block of a sheet's body.
enum Part {
    /// Community and Pro side by side: what stays free, what Pro adds.
    Tiers,
    /// Each protocol as a pill: what the trial and Pro include.
    Protocols,
    /// Pro's plans with their prices, the Team line and how the plans work.
    Plans,
    /// One line: the price, or "See plans" when it isn't known.
    Price,
    /// A highlighted note with an icon.
    Note(Icon, SharedString),
    /// A heading and paragraphs.
    Section(&'static str, Vec<SharedString>),
    /// What AI Plus adds and its plans (the AI Plus sheet).
    AiPlus,
}

/// How the plans work, under them: the subscriptions only. They have no
/// free trial; the trial is a separate free item ([`trial_offer`]).
/// `app_store`: the App Store build's.
fn plan_terms(app_store: bool) -> String {
    let cancel = if app_store {
        " in your Apple Account settings"
    } else {
        ""
    };
    let terms = format!(
        "Monthly or yearly, renews automatically until you cancel it{cancel}. When a \
         subscription ends, the app stays on Community. Once 12 months are paid, the version you \
         have stays yours as a permanent fallback licence. Cloud services (sync, team sharing, \
         AI register mapping) need an active subscription."
    );
    if !app_store {
        return terms;
    }
    // The App Store build: buying Pro needs no Voltrus account.
    format!("{terms} {PRO_WITHOUT_ACCOUNT}")
}

/// The trial, in a sentence of its own: it is not part of the subscriptions
/// (which have no free trial) and never turns into one.
fn trial_offer() -> String {
    format!(
        "Not sure yet? Try every Pro feature free for {TRIAL_DAYS} days, with nothing to pay and \
         no subscription."
    )
}

/// Apple's subscription disclosure, under the App Store build's buy button
/// (the price and period are on the button and the cards).
macro_rules! store_renews {
    () => {
        "Pro renews automatically until you cancel it in your Apple Account settings at least 24 \
         hours before the period ends. Terms: \
         apple.com/legal/internet-services/itunes/dev/stdeula · Privacy: \
         voltrus.id/voltrus-tools/privacy"
    };
}
const STORE_RENEWS: &str = store_renews!();
/// Before the trial: the trial apart from the subscriptions, then Apple's
/// subscription disclosure.
const STORE_TRIAL_AND_RENEWS: &str = concat!(
    "The trial is free and separate from the subscriptions: it never renews and never \
     charges. ",
    store_renews!()
);

/// Store builds: under Pro's plans.
pub const PRO_WITHOUT_ACCOUNT: &str = "Buying Pro needs no Voltrus account. Sign in any time to \
     sync your connections across computers, share them with a team or use the AI assistant.";

impl Part {
    fn render(self, model: &AppModel, theme: &Theme, cx: &mut Context<AppModel>) -> AnyElement {
        let caption = |text: SharedString| {
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(text)
        };
        match self {
            Part::Tiers => {
                let tier = |name: &'static str, accent: bool, lines: [&'static str; 3]| {
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(SPACE_2)
                        .p(SPACE_5)
                        .rounded(RADIUS_LG)
                        .bg(theme.surface)
                        .border_1()
                        .border_color(if accent { theme.accent } else { theme.border })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_3)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name)
                                .when(accent, |this| this.child(pill("Pro", theme.warning))),
                        )
                        .children(lines.map(|line| {
                            div()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child(line)
                        }))
                };
                div()
                    .flex()
                    .gap(SPACE_4)
                    .child(tier(
                        "Community · free",
                        false,
                        [
                            "Modbus (TCP and RTU), MQTT and OPC UA clients.",
                            "A historian viewer: 3 tags, the last 7 days.",
                            "No sign-in. Commercial use allowed.",
                        ],
                    ))
                    .child(tier(
                        "Pro",
                        true,
                        [
                            "Every simulator and all 15 protocols, the demo plants.",
                            "The full historian: 16 tags, any range, CSV, compare.",
                            "Cloud services as they arrive: sync, teams, AI mapping.",
                        ],
                    ))
                    .into_any_element()
            }
            Part::Protocols => div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(section_label("Every protocol, client and simulator", cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(SPACE_3)
                        .children(PROTOCOLS.iter().map(|name| pill(*name, theme.accent))),
                )
                .into_any_element(),
            Part::Plans => {
                let (monthly, yearly) = plan_prices(model);
                let known = monthly.is_some() || yearly.is_some();
                // App Store copies: a card picks the plan the buy button buys.
                let chosen = selected_plan(model);
                let picks = chosen.is_some();
                let hover = theme.hover;
                let card = |product: &'static str, price: Option<String>| {
                    let (id, name) = plan_card(product);
                    let selected = chosen == Some(product);
                    div()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(SPACE_2)
                        .p(SPACE_5)
                        .rounded(RADIUS_LG)
                        .bg(if selected {
                            theme.accent.alpha(0.12)
                        } else {
                            theme.surface
                        })
                        .border_1()
                        .border_color(if selected { theme.accent } else { theme.border })
                        .when(picks && !selected, |this| {
                            this.cursor_pointer().hover(move |style| style.bg(hover))
                        })
                        .when(picks, |this| {
                            this.on_click(cx.listener(move |model, _, _, cx| {
                                model.select_plan(product, cx);
                            }))
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_2)
                                .text_size(FONT_SMALL)
                                .text_color(if selected { theme.fg } else { theme.fg_muted })
                                .child(div().flex_1().min_w_0().child(name))
                                .when(selected, |this| {
                                    this.child(vt_ui::icon(
                                        Icon::CircleCheck,
                                        ICON_SM,
                                        theme.accent,
                                    ))
                                }),
                        )
                        .when_some(price, |this, price| {
                            this.child(
                                div()
                                    .text_size(FONT_EMPHASIS)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(price),
                            )
                        })
                };
                let team = model
                    .licensing
                    .prices
                    .team
                    .clone()
                    .filter(|_| !vt_store::store_build());
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_4)
                    .child(section_label("Voltrus Tools Pro", cx))
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_4)
                            .child(card(PRO_MONTHLY, monthly))
                            .child(card(PRO_YEARLY, yearly)),
                    )
                    .when_some(team, |this, team| {
                        this.child(caption(
                            format!("Team: {team}, in the Voltrus console.").into(),
                        ))
                    })
                    .when(!known, |this| this.child(see_plans_line(model, cx)))
                    .child(caption(
                        plan_terms(model.licensing.sells() && !vt_store::license_build()).into(),
                    ))
                    // The trial apart from the subscriptions, while it can start.
                    .when(model.licensing.licence == Licence::NotStarted, |this| {
                        this.child(caption(trial_offer().into()))
                    })
                    .into_any_element()
            }
            Part::Price => {
                let (monthly, yearly) = plan_prices(model);
                let line = match (monthly, yearly) {
                    (Some(monthly), Some(yearly)) => Some(format!("{monthly} or {yearly}")),
                    (Some(price), None) | (None, Some(price)) => Some(price),
                    (None, None) => None,
                };
                // The trial apart from the subscriptions, while it can start.
                let trial = (model.licensing.licence == Licence::NotStarted)
                    .then(|| caption(trial_offer().into()));
                let price = match line {
                    Some(line) => div()
                        .flex()
                        .items_center()
                        .gap(SPACE_4)
                        .p(SPACE_5)
                        .rounded(RADIUS_LG)
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border)
                        .child(vt_ui::icon(Icon::Zap, ICON_MD, theme.accent))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::MEDIUM)
                                .child(line),
                        )
                        .into_any_element(),
                    None => div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_2)
                        .child(caption("Pro is a monthly or yearly subscription.".into()))
                        .child(see_plans_line(model, cx))
                        .into_any_element(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_3)
                    .child(price)
                    .children(trial)
                    .into_any_element()
            }
            Part::Note(glyph, text) => div()
                .flex()
                .items_start()
                .gap(SPACE_5)
                .p(SPACE_6)
                .rounded(RADIUS_LG)
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(vt_ui::icon(glyph, ICON_LG, theme.fg_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(FONT_BODY)
                        .text_color(theme.fg_muted)
                        .child(text),
                )
                .into_any_element(),
            Part::AiPlus => super::ai_plus::body(model, cx),
            Part::Section(heading, paragraphs) => div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(section_label(heading, cx))
                .children(paragraphs.into_iter().map(caption))
                .into_any_element(),
        }
    }
}

/// "Prices: see plans" as a link, while the prices aren't known (offline
/// with nothing cached). Store builds open the Pro sheet instead.
fn see_plans_line(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let label = if vt_store::store_build() || !model.licensing.sells() {
        "Prices appear when the App Store answers."
    } else {
        "Prices: see plans at voltrus.id/pricing"
    };
    let link = !vt_store::store_build();
    div()
        .id("licence-see-plans-link")
        .text_size(FONT_SMALL)
        .text_color(if link { theme.accent } else { theme.fg_muted })
        .when(link, |this| {
            this.cursor_pointer()
                .on_click(cx.listener(|model, _, _, cx| model.see_plans(cx)))
        })
        .child(label)
        .into_any_element()
}

/// Pro's prices per period: StoreKit's display price in store builds (made
/// "<price>/month"), the console's in licence-key builds (already per
/// period, with rupiah). `None` while unknown.
fn plan_prices(model: &AppModel) -> (Option<String>, Option<String>) {
    let prices = &model.licensing.prices;
    let per = |price: &Option<String>, period: &str| {
        price.as_ref().map(|price| {
            if price.contains('/') {
                price.clone()
            } else {
                format!("{price}/{period}")
            }
        })
    };
    (per(&prices.monthly, "month"), per(&prices.yearly, "year"))
}

/// A Pro plan card's id and name.
fn plan_card(product: &'static str) -> (&'static str, &'static str) {
    if product == PRO_MONTHLY {
        ("licence-plan-monthly", "Monthly")
    } else {
        ("licence-plan-yearly", "Yearly")
    }
}

/// The plan whose card is selected (highlighted, and bought by the buy
/// button), where the cards pick one: App Store copies on the Pro sheet
/// while Pro can be bought. `None` elsewhere: licence-key builds choose the
/// plan on voltrus.id.
pub fn selected_plan(model: &AppModel) -> Option<&'static str> {
    let licensing = &model.licensing;
    (licensing.sheet == Some(Sheet::Unlock)
        && licensing.picks_plan()
        && buys_plan(licensing.licence))
    .then_some(licensing.plan)
}

/// The buy button's label for the selected plan.
pub fn buy_button_label(model: &AppModel) -> String {
    let (monthly, yearly) = plan_prices(model);
    buy_label(model.licensing.plan, &monthly, &yearly)
}

/// Whether the Pro sheet offers the plans for sale with `licence`.
fn buys_plan(licence: Licence) -> bool {
    matches!(
        licence,
        Licence::NotStarted | Licence::Trial { .. } | Licence::Expired | Licence::Fallback { .. }
    )
}

/// The buy button's label for `product`: "Yearly · <price>/year", or
/// "Subscribe yearly" while the price isn't known.
fn buy_label(product: &'static str, monthly: &Option<String>, yearly: &Option<String>) -> String {
    let (_, name) = plan_card(product);
    let price = if product == PRO_MONTHLY {
        monthly
    } else {
        yearly
    };
    match price {
        // The first currency only: the cards show the rest.
        Some(price) => format!(
            "{name} · {}",
            price.split(" · ").next().unwrap_or(price.as_str())
        ),
        None => format!("Subscribe {}", name.to_lowercase()),
    }
}

fn unlock_text(model: &AppModel) -> (SharedString, SharedString, Vec<Part>) {
    match model.licensing.licence {
        Licence::NotStarted => (
            format!("Try Voltrus Tools Pro free for {TRIAL_DAYS} days").into(),
            "Every simulator and protocol, and the demo plants. Starting the trial costs nothing \
             and starts no subscription."
                .into(),
            vec![
                Part::Tiers,
                Part::Note(
                    Icon::Clock,
                    format!(
                        "After {TRIAL_DAYS} days the app stays on Community: the Modbus, MQTT and \
                         OPC UA clients and the historian viewer keep working, for free. \
                         Everything you saved stays."
                    )
                    .into(),
                ),
                Part::Plans,
            ],
        ),
        Licence::Trial { days_left, .. } => (
            if days_left == 1 {
                "Last day of your free trial".into()
            } else {
                format!("{} left in your free trial", days(days_left)).into()
            },
            "Subscribe to Voltrus Tools Pro to keep every simulator and protocol after the trial."
                .into(),
            vec![
                Part::Plans,
                Part::Note(
                    Icon::Info,
                    format!(
                        "When the trial ends you're on Community: {COMMUNITY}. Everything you \
                         saved stays."
                    )
                    .into(),
                ),
            ],
        ),
        Licence::Expired => (
            "Your free trial has ended".into(),
            TRIAL_ENDED.into(),
            vec![Part::Tiers, Part::Plans],
        ),
        Licence::Pro {
            expires_at, grace, ..
        } => (
            "Voltrus Tools Pro".into(),
            match (expires_at, grace) {
                (Some(ends), true) => format!(
                    "Your subscription ended on {}. Pro keeps working for up to {GRACE_DAYS} days \
                     while Voltrus Tools checks for a renewal.",
                    format_date(ends)
                ),
                (Some(ends), false) => format!("Pro until {}. Thank you!", format_date(ends)),
                (None, _) => "Pro, with no end date. Thank you!".to_owned(),
            }
            .into(),
            vec![Part::Protocols],
        ),
        Licence::Fallback { cutoff } => (
            "Your Pro subscription has ended".into(),
            format!(
                "This version stays yours: builds released up to {} keep every Pro tool, offline \
                 and for good. Subscribe again for newer versions and cloud services.",
                format_date(cutoff)
            )
            .into(),
            vec![Part::Plans],
        ),
        Licence::Unlocked => (
            "Voltrus Tools is unlocked".into(),
            "Every tool, for good. Thank you for buying Voltrus Tools. Cloud services need a Pro \
             subscription."
                .into(),
            vec![Part::Protocols],
        ),
        Licence::Unrestricted => (
            "Every tool is unlocked".into(),
            "This copy of Voltrus Tools was built from source, so nothing in it is sold.".into(),
            vec![Part::Protocols],
        ),
    }
}

/// The short upsell in front of a Pro feature.
fn upsell_text(model: &AppModel, upsell: Upsell) -> (SharedString, SharedString, Vec<Part>) {
    let _ = model;
    let body = match upsell {
        Upsell::Historian(_) => HISTORIAN_BODY,
        Upsell::RegisterLibrary => REGISTER_LIBRARY_BODY,
        Upsell::NetworkScan => NETWORK_SCAN_BODY,
        Upsell::DrawingDrift => DRAWING_DRIFT_BODY,
        _ => {
            "Community keeps the Modbus, MQTT and OPC UA clients and a historian viewer free. \
             Pro adds every simulator and protocol."
        }
    };
    (upsell_title(upsell).into(), body.into(), vec![Part::Price])
}

/// What the network scan's upsell says.
const NETWORK_SCAN_BODY: &str = "The network scan finds the Modbus, S7, OPC UA, MQTT, \
     EtherNet/IP and BACnet devices on a subnet you choose, with who made them, and opens a \
     connection to one in a click. Community keeps the Modbus, MQTT and OPC UA clients free.";

/// What the drawing comparison's upsell says.
const DRAWING_DRIFT_BODY: &str = "Compare the drawings' I/O list with the PLC: every point the \
     PLC has under another name or at another address, the ones it lacks and its I/O tags no \
     drawing shows, with live values. Opening a drawing, its point list and its CSV stay free.";

/// What the historian upsell says Community keeps and Pro adds.
const HISTORIAN_BODY: &str = "Community reads 3 tags at a time from the last 7 days of any \
     historian. Pro charts up to 16 tags over any range, exports CSV, compares history with a \
     live point and saves tag sets.";

/// What the register library upsell says Community keeps and Pro adds.
pub const REGISTER_LIBRARY_BODY: &str = "The register library holds Modbus maps of meters, \
     drives, inverters and controllers, each read against the manufacturer's manual. Anyone can \
     search and preview every map. An active Pro subscription adds a map as a new connection or \
     as points, with its addresses, types, word order, scale and units filled in. Like sync, it \
     is a cloud feature: it is not part of the fallback licence.";

fn upsell_title(upsell: Upsell) -> String {
    match upsell {
        Upsell::Protocol(protocol, Role::Simulator) if !is_free(protocol, Role::Client) => {
            format!("{} is part of Voltrus Tools Pro", protocol.name())
        }
        Upsell::Protocol(protocol, Role::Simulator) => {
            format!(
                "The {} simulator is part of Voltrus Tools Pro",
                protocol.name()
            )
        }
        Upsell::Protocol(protocol, Role::Client) => {
            format!("{} is part of Voltrus Tools Pro", protocol.name())
        }
        Upsell::Demo => "The demo plants are part of Voltrus Tools Pro".to_owned(),
        Upsell::Historian(limit) => limit.title().to_owned(),
        Upsell::RegisterLibrary => {
            "Adding from the register library needs a Voltrus Tools Pro subscription".to_owned()
        }
        Upsell::NetworkScan => "The network scan is part of Voltrus Tools Pro".to_owned(),
        Upsell::DrawingDrift => {
            "Comparing drawings with the PLC is part of Voltrus Tools Pro".to_owned()
        }
        Upsell::Pro => "This is part of Voltrus Tools Pro".to_owned(),
    }
}

/// The upsell inside a pane, in place of a tool Community lacks: what it
/// is, the price, and the same buttons as the upsell sheet.
pub fn upsell_panel(model: &AppModel, upsell: Upsell, cx: &mut Context<AppModel>) -> AnyElement {
    let (monthly, yearly) = plan_prices(model);
    let price = match (monthly, yearly) {
        (Some(monthly), Some(yearly)) => format!("{monthly} or {yearly}. "),
        (Some(price), None) | (None, Some(price)) => format!("{price}. "),
        (None, None) => String::new(),
    };
    // The trial apart from the subscriptions, while it can start.
    let trial = if model.licensing.licence == Licence::NotStarted {
        format!("{} ", trial_offer())
    } else {
        String::new()
    };
    let body = format!(
        "{price}{trial}Community keeps the Modbus, MQTT and OPC UA clients and a historian viewer \
         free."
    );
    empty_state(
        Icon::Lock,
        upsell_title(upsell),
        body,
        upsell_buttons(model, "pane-upsell", cx),
        cx,
    )
    .into_any_element()
}

/// "See plans" and "Start free trial" or "Upgrade".
fn upsell_buttons(model: &AppModel, prefix: &str, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let licensing = &model.licensing;
    let busy = licensing.busy;
    let trial = licensing.licence == Licence::NotStarted;
    let mut buttons = Vec::new();
    // Store builds' "See plans" is the Pro sheet, the same as Upgrade.
    if !vt_store::store_build() || trial {
        buttons.push(
            Button::new(
                SharedString::from(format!("{prefix}-see-plans")),
                "See plans",
            )
            .ghost()
            .on_click(cx.listener(|model, _, _, cx| model.see_plans(cx)))
            .into_any_element(),
        );
    }
    buttons.push(if trial {
        Button::new(
            SharedString::from(format!("{prefix}-trial")),
            if busy == Some(Busy::Trial) {
                "Starting…"
            } else {
                "Start free trial"
            },
        )
        .primary()
        .icon(Icon::Play)
        .disabled(busy.is_some())
        .on_click(cx.listener(|model, _, _, cx| model.start_trial(cx)))
        .into_any_element()
    } else {
        Button::new(SharedString::from(format!("{prefix}-upgrade")), "Upgrade")
            .primary()
            .icon(Icon::Zap)
            .on_click(cx.listener(|model, _, _, cx| {
                model.open_licence_sheet(Sheet::Unlock, cx);
            }))
            .into_any_element()
    });
    buttons
}

fn about_text(model: &AppModel) -> (SharedString, SharedString, Vec<Part>) {
    let licensing = &model.licensing;
    let edition = if licensing.uses_keys() {
        "direct download"
    } else if licensing.sells() {
        "Mac App Store"
    } else {
        "built from source"
    };
    let state = match licensing.licence {
        Licence::Unrestricted => "Every tool is unlocked in this build.".to_owned(),
        Licence::NotStarted => {
            format!("Community: {COMMUNITY}. The {TRIAL_DAYS}-day Pro trial hasn't started.")
        }
        Licence::Trial { days_left, .. } => {
            format!("Free trial: {} left.", days(days_left))
        }
        Licence::Expired => format!(
            "Community: {COMMUNITY}. Upgrade to Voltrus Tools Pro for simulators and all \
             protocols."
        ),
        Licence::Pro {
            expires_at: Some(ends),
            grace: false,
            ..
        } => format!("Voltrus Tools Pro until {}.", format_date(ends)),
        Licence::Pro { grace: true, .. } => "Voltrus Tools Pro: checking for a renewal.".to_owned(),
        Licence::Pro { .. } => "Voltrus Tools Pro.".to_owned(),
        Licence::Fallback { cutoff } => format!(
            "Pro fallback licence: builds released up to {} keep every Pro tool for good. Cloud \
             services need an active subscription.",
            format_date(cutoff)
        ),
        Licence::Unlocked if licensing.uses_keys() => {
            "Unlocked with a licence key. Thank you for buying Voltrus Tools.".to_owned()
        }
        Licence::Unlocked => "Unlocked. Thank you for buying Voltrus Tools.".to_owned(),
    };
    let mut software: Vec<SharedString> = vec![
        "Voltrus Tools is free software: you can redistribute and modify it under the GNU \
         General Public License, version 3 or later."
            .into(),
        notices_text(
            std::env::consts::OS,
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(std::path::Path::parent),
            std::env::var_os("APPDIR")
                .map(std::path::PathBuf::from)
                .as_deref(),
        )
        .into(),
    ];
    // Store builds point nowhere else (App Review 3.1.1); the direct download
    // may.
    if !licensing.sells() || licensing.uses_keys() {
        software.push("Source: github.com/VoltrusID/voltrus-explorers".into());
    }
    software.push("© 2026 Joyo Digitama".into());
    (
        "Voltrus Tools".into(),
        format!("Version {} · {edition}", env!("CARGO_PKG_VERSION")).into(),
        vec![
            Part::Section(
                "Licence",
                std::iter::once(state.into())
                    .chain(licensing.user.as_ref().map(|user| {
                        if user.email.is_empty() {
                            SharedString::from("Signed in to Voltrus.")
                        } else {
                            format!("Signed in to Voltrus as {}.", user.email).into()
                        }
                    }))
                    .collect(),
            ),
            Part::Section("Software licence", software),
            Part::Section(
                "Trademarks",
                crate::model::cnc::TRADEMARK_NOTES
                    .iter()
                    .map(|note| SharedString::from(*note))
                    .collect(),
            ),
        ],
    )
}

fn footer(model: &AppModel, sheet: Sheet, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let licensing = &model.licensing;
    if sheet == Sheet::Settings {
        let done = Button::new("licence-done", "Done")
            .primary()
            .on_click(cx.listener(|model, _, window, cx| model.close_licence_sheet(window, cx)));
        let buttons = vec![div().flex_1().into_any_element(), done.into_any_element()];
        return footer_frame(buttons, None, false, sheet, licensing.licence, &theme, cx);
    }
    if sheet == Sheet::AiPlus {
        let (buttons, fine_print, subscribes) = super::ai_plus::footer(model, cx);
        // Enter's hint: "subscribe" while AI Plus can be bought, else "done".
        let licence = if subscribes {
            Licence::Expired
        } else {
            Licence::Unrestricted
        };
        return footer_frame(buttons, fine_print, false, sheet, licence, &theme, cx);
    }
    if matches!(sheet, Sheet::Upsell(_)) {
        let mut buttons = vec![div().flex_1().into_any_element()];
        buttons.extend(upsell_buttons(model, "licence-upsell", cx));
        let licence = licensing.licence;
        return footer_frame(buttons, None, false, sheet, licence, &theme, cx);
    }
    if licensing.uses_keys() {
        let licence = licensing.licence;
        let (buttons, fine_print) = key_buttons(model, sheet, cx);
        return footer_frame(buttons, fine_print, false, sheet, licence, &theme, cx);
    }
    let busy = licensing.busy;
    let waiting = |item: Busy, label: String| -> String {
        if busy == Some(item) {
            "Waiting for the App Store…".to_owned()
        } else {
            label
        }
    };
    // One buy button, for the plan whose card is selected.
    let buy = |primary: bool| {
        let product = licensing.plan;
        let item = if product == PRO_MONTHLY {
            Busy::Monthly
        } else {
            Busy::Yearly
        };
        let label = waiting(item, buy_button_label(model));
        let button = Button::new("licence-buy", label)
            .disabled(busy.is_some())
            .on_click(cx.listener(|model, _, window, cx| {
                let product = model.licensing.plan;
                model.subscribe(product, window, cx);
            }));
        if primary { button.primary() } else { button }
    };
    let restore = Button::new(
        "licence-restore",
        waiting(Busy::Restore, "Restore purchases".to_owned()),
    )
    .ghost()
    .icon(Icon::RefreshCw)
    .disabled(busy.is_some())
    .on_click(cx.listener(|model, _, _, cx| model.restore_purchases(cx)));
    let done = Button::new("licence-done", "Done")
        .primary()
        .on_click(cx.listener(|model, _, window, cx| model.close_licence_sheet(window, cx)));
    let open_pro = Button::new("licence-open-unlock", "Voltrus Tools Pro…")
        .icon(Icon::LockOpen)
        .on_click(cx.listener(|model, _, _, cx| {
            model.open_licence_sheet(Sheet::Unlock, cx);
        }));
    let sells = licensing.sells();
    let licence = licensing.licence;
    let renews = STORE_RENEWS;

    let mut buttons: Vec<AnyElement> = Vec::new();
    let mut fine_print = None;
    match (sheet, licence) {
        (Sheet::Unlock, Licence::NotStarted) => {
            buttons.push(restore.into_any_element());
            buttons.push(div().flex_1().into_any_element());
            buttons.push(buy(false).into_any_element());
            buttons.push(
                Button::new(
                    "licence-trial",
                    waiting(Busy::Trial, "Start free trial".to_owned()),
                )
                .primary()
                .icon(Icon::Play)
                .disabled(busy.is_some())
                .on_click(cx.listener(|model, _, _, cx| model.start_trial(cx)))
                .into_any_element(),
            );
            fine_print = Some(STORE_TRIAL_AND_RENEWS);
        }
        (Sheet::Unlock, Licence::Trial { .. } | Licence::Expired | Licence::Fallback { .. }) => {
            buttons.push(restore.into_any_element());
            buttons.push(div().flex_1().into_any_element());
            buttons.push(buy(true).into_any_element());
            fine_print = Some(renews);
        }
        (
            Sheet::About,
            Licence::NotStarted
            | Licence::Trial { .. }
            | Licence::Expired
            | Licence::Fallback { .. },
        ) => {
            buttons.push(restore.into_any_element());
            buttons.push(div().flex_1().into_any_element());
            buttons.push(open_pro.into_any_element());
            buttons.push(done.into_any_element());
        }
        (_, Licence::Unlocked | Licence::Pro { .. }) if sells => {
            buttons.push(restore.into_any_element());
            buttons.push(div().flex_1().into_any_element());
            buttons.push(done.into_any_element());
        }
        _ => {
            buttons.push(div().flex_1().into_any_element());
            buttons.push(done.into_any_element());
        }
    }
    // ← and → pick a plan wherever its cards do.
    let plans = sheet == Sheet::Unlock && licensing.picks_plan() && buys_plan(licence);
    footer_frame(buttons, fine_print, plans, sheet, licence, &theme, cx)
}

/// Licence-key builds' buttons: start the trial, subscribe on voltrus.id,
/// open the legacy key field, remove the key. Activating is next to the key
/// field; signing in is in the account row.
fn key_buttons(
    model: &AppModel,
    sheet: Sheet,
    cx: &mut Context<AppModel>,
) -> (Vec<AnyElement>, Option<&'static str>) {
    let licensing = &model.licensing;
    let busy = licensing.busy;
    let subscribe = |primary: bool| {
        let button = Button::new("licence-subscribe", "Subscribe")
            .icon(Icon::Zap)
            .disabled(busy.is_some())
            .on_click(cx.listener(|model, _, _, cx| model.open_subscribe_page(cx)));
        if primary { button.primary() } else { button }
    };
    let key_toggle = Button::new(
        "licence-key-toggle",
        if licensing.show_key {
            "Hide licence key"
        } else {
            "Enter licence key"
        },
    )
    .ghost()
    .icon(Icon::Keyboard)
    .on_click(cx.listener(|model, _, window, cx| model.toggle_key_entry(window, cx)));
    let remove = Button::new(
        "licence-remove-key",
        match (busy, licensing.confirm) {
            (Some(Busy::RemoveKey), _) => "Removing…",
            (_, Some(Busy::RemoveKey)) => "Confirm: remove key",
            _ => "Remove key",
        },
    )
    .ghost()
    .icon(Icon::Trash)
    .disabled(busy.is_some())
    .on_click(cx.listener(|model, _, _, cx| model.remove_key(cx)));
    let done = Button::new("licence-done", "Done")
        .primary()
        .on_click(cx.listener(|model, _, window, cx| model.close_licence_sheet(window, cx)));
    let spacer = || div().flex_1().into_any_element();
    let how = "Subscribe on voltrus.id, then sign in here with the same Voltrus account. A licence \
               key bought before subscriptions still works.";

    match (sheet, licensing.licence) {
        (Sheet::Unlock, Licence::NotStarted) => (
            vec![
                key_toggle.into_any_element(),
                spacer(),
                subscribe(false).into_any_element(),
                Button::new("licence-trial", "Start free trial")
                    .primary()
                    .icon(Icon::Play)
                    .disabled(busy.is_some())
                    .on_click(cx.listener(|model, _, _, cx| model.start_trial(cx)))
                    .into_any_element(),
            ],
            Some("The trial needs no account and no payment, and starts no subscription."),
        ),
        (Sheet::Unlock, Licence::Trial { .. } | Licence::Expired | Licence::Fallback { .. }) => (
            vec![
                key_toggle.into_any_element(),
                spacer(),
                subscribe(true).into_any_element(),
            ],
            Some(how),
        ),
        (
            Sheet::About,
            Licence::NotStarted
            | Licence::Trial { .. }
            | Licence::Expired
            | Licence::Fallback { .. },
        ) => (
            vec![
                spacer(),
                Button::new("licence-open-unlock", "Voltrus Tools Pro…")
                    .icon(Icon::LockOpen)
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.open_licence_sheet(Sheet::Unlock, cx);
                    }))
                    .into_any_element(),
                done.into_any_element(),
            ],
            None,
        ),
        (_, Licence::Unlocked) => (
            vec![remove.into_any_element(), spacer(), done.into_any_element()],
            Some(if cfg!(target_os = "macos") {
                "Removing the key frees it to activate on another Mac."
            } else {
                "Removing the key frees it to activate on another computer."
            }),
        ),
        _ => (vec![spacer(), done.into_any_element()], None),
    }
}

fn footer_frame(
    buttons: Vec<AnyElement>,
    fine_print: Option<&'static str>,
    plans: bool,
    sheet: Sheet,
    licence: Licence,
    theme: &Theme,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .flex_col()
        .gap(SPACE_4)
        .px(SPACE_8)
        .py(SPACE_6)
        .border_t_1()
        .border_color(theme.border)
        .child(div().flex().items_center().gap(SPACE_4).children(buttons))
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_4)
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .when_some(fine_print, |this, text| {
                    this.child(div().flex_1().min_w_0().child(text))
                })
                .when(fine_print.is_none(), |this| this.child(div().flex_1()))
                .when(plans, |this| this.child(hint("← →", "plan", theme, cx)))
                .child(hint("↵", primary_hint(sheet, licence), theme, cx))
                .child(hint("esc", "close", theme, cx)),
        )
        .into_any_element()
}

/// What Enter does on this sheet.
fn primary_hint(sheet: Sheet, licence: Licence) -> &'static str {
    match (sheet, licence) {
        (Sheet::Unlock | Sheet::Upsell(_), Licence::NotStarted) => "start trial",
        (Sheet::Upsell(_), _) => "upgrade",
        (Sheet::Unlock, Licence::Trial { .. } | Licence::Expired | Licence::Fallback { .. })
        | (Sheet::AiPlus, Licence::Expired) => "subscribe",
        _ => "done",
    }
}

fn hint(keys: &'static str, label: &'static str, theme: &Theme, cx: &App) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(SPACE_2)
        .text_color(theme.fg_dim)
        .child(kbd(keys, cx))
        .child(label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unlock_sheet_lists_every_protocol() {
        assert_eq!(PROTOCOLS.len(), Protocol::ALL.len());
        assert_eq!(Protocol::ALL.len(), 16);
    }

    #[test]
    fn upsells_name_what_was_refused() {
        assert_eq!(
            upsell_title(Upsell::Protocol(Protocol::S7, Role::Client)),
            "Siemens S7 is part of Voltrus Tools Pro"
        );
        assert_eq!(
            upsell_title(Upsell::Protocol(Protocol::Modbus, Role::Simulator)),
            "The Modbus simulator is part of Voltrus Tools Pro"
        );
        assert_eq!(
            upsell_title(Upsell::Demo),
            "The demo plants are part of Voltrus Tools Pro"
        );
        assert_eq!(
            upsell_title(Upsell::Historian(
                crate::model::historian::HistorianLimit::Tags
            )),
            "More than 3 tags on a historian chart is part of Voltrus Tools Pro"
        );
    }

    /// No price is built into the copy: they come from StoreKit or the
    /// console.
    #[test]
    fn the_copy_has_no_prices_or_one_time_purchase() {
        let source = include_str!("licence.rs");
        let copy = &source[..source.find("#[cfg(test)]").unwrap()];
        for banned in [
            "$",
            "Rp ",
            "one-time purchase",
            "not a subscription",
            "read-only",
        ] {
            assert!(!copy.contains(banned), "{banned:?} in the licence views");
        }
        assert!(plan_terms(false).contains("permanent fallback"));
        assert!(!plan_terms(false).contains("account"));
    }

    /// Owner rule: the Tools subscriptions have no free trial. The plans' copy describes the
    /// subscriptions only; the trial (a separate free item) gets its own sentence and never
    /// reads as part of a subscription.
    #[test]
    fn the_subscription_copy_has_no_free_trial() {
        let source = include_str!("licence.rs");
        let copy = &source[..source.find("#[cfg(test)]").unwrap()];
        for banned in [
            "-day free trial",
            "with a {TRIAL_DAYS}",
            "When the trial or a",
        ] {
            assert!(!copy.contains(banned), "{banned:?} in the licence views");
        }
        for app_store in [false, true] {
            let terms = plan_terms(app_store);
            assert!(!terms.contains("trial"), "{terms}");
            assert!(
                terms.starts_with("Monthly or yearly, renews automatically until you cancel it"),
                "{terms}"
            );
        }
        assert!(plan_terms(true).contains("in your Apple Account settings"));
        let trial = trial_offer();
        assert!(
            trial.starts_with("Not sure yet? Try every Pro feature free for 14 days"),
            "{trial}"
        );
        assert!(trial.contains("no subscription"), "{trial}");
        // Apple's disclosures stay under the buy button, before the trial and after it.
        for fine_print in [STORE_RENEWS, STORE_TRIAL_AND_RENEWS] {
            assert!(fine_print.contains("renews automatically"), "{fine_print}");
            assert!(fine_print.contains("24 hours before the period ends"));
            assert!(
                fine_print.contains("Terms: apple.com/legal/internet-services/itunes/dev/stdeula")
            );
            assert!(fine_print.contains("Privacy: voltrus.id/voltrus-tools/privacy"));
        }
        assert!(STORE_TRIAL_AND_RENEWS.starts_with("The trial is free and separate"));
    }

    /// The buy button names the selected plan and its price (the first currency only).
    #[test]
    fn the_buy_button_names_the_selected_plan() {
        let monthly = Some("$11.99/month".to_owned());
        let yearly = Some("$99.99/year · Rp 1.599.000/year".to_owned());
        assert_eq!(
            buy_label(PRO_MONTHLY, &monthly, &yearly),
            "Monthly · $11.99/month"
        );
        assert_eq!(
            buy_label(PRO_YEARLY, &monthly, &yearly),
            "Yearly · $99.99/year"
        );
        assert_eq!(buy_label(PRO_MONTHLY, &None, &None), "Subscribe monthly");
    }

    /// App Review 5.1.1(v): the App Store build's Pro copy never says an
    /// account is needed to buy it.
    #[test]
    fn the_app_store_pro_copy_says_no_account_is_needed() {
        let terms = plan_terms(true);
        assert!(terms.contains("permanent fallback"));
        assert!(
            terms.contains("Buying Pro needs no Voltrus account"),
            "{terms}"
        );
        assert!(ACCOUNT_OPTIONAL.starts_with("No account needed."));
        for copy in [terms.as_str(), ACCOUNT_OPTIONAL] {
            assert!(!copy.contains("come with your Voltrus account"), "{copy}");
            assert!(!copy.contains("sign in first"), "{copy}");
        }
    }

    /// Delete account says where it is confirmed and what goes; only the App Store copy points
    /// at the Apple Account for its subscription.
    #[test]
    fn the_delete_account_note_names_the_console_and_the_apple_subscription() {
        assert!(DELETE_ACCOUNT.starts_with("Delete account"));
        let store = delete_account_note(true);
        assert!(store.contains("console.voltrus.id"), "{store}");
        assert!(store.contains("Apple Account"), "{store}");
        let direct = delete_account_note(false);
        assert!(direct.contains("console.voltrus.id"), "{direct}");
        assert!(!direct.contains("Apple"), "{direct}");
    }
}

/// Where this copy's third-party notices and licences are: the bundle's Resources on the Mac,
/// beside the exe on Windows (the installer and the portable zip ship NOTICE.md, LICENSE.txt and
/// a licenses folder there), inside the AppImage on Linux (usr/share/doc/voltrus-tools, mounted
/// at `$APPDIR` while the app runs). A copy with neither (a source build) points at the source.
fn notices_text(
    os: &str,
    exe_dir: Option<&std::path::Path>,
    appdir: Option<&std::path::Path>,
) -> String {
    const ONLINE: &str =
        "github.com/VoltrusID/voltrus-explorers/blob/main/apps/voltrus-tools/NOTICE.md";
    match (os, exe_dir, appdir) {
        ("macos", _, _) => "Third-party notices and licences are in Voltrus Tools.app › Contents \
             › Resources › Licenses."
            .to_owned(),
        // The installer and the portable zip put NOTICE.md beside the exe; the MSIX keeps it in
        // a Licenses folder there.
        ("windows", Some(dir), _)
            if dir.join("NOTICE.md").exists() || !dir.join("Licenses").is_dir() =>
        {
            format!(
                "Third-party notices and licences are in NOTICE.md and the licenses folder next to \
             voltrus-tools.exe, in {}. Also at {ONLINE}",
                dir.display()
            )
        }
        ("windows", Some(dir), _) => format!(
            "Third-party notices and licences are in the Licenses folder next to \
             voltrus-tools.exe, in {}. Also at {ONLINE}",
            dir.display()
        ),
        ("linux", _, Some(appdir)) => format!(
            "Third-party notices and licences are inside the AppImage, in \
             usr/share/doc/voltrus-tools (while the app runs: {}/usr/share/doc/voltrus-tools). \
             Also at {ONLINE}",
            // An AppImage path is a Linux path: join with '/' whatever the host (the unit test
            // runs on Windows too, where `Path::join` would add a backslash).
            appdir.display().to_string().trim_end_matches('/')
        ),
        _ => format!("Third-party notices and licences: {ONLINE}"),
    }
}

#[cfg(test)]
mod notices_tests {
    use super::notices_text;
    use std::path::Path;

    #[test]
    fn notices_are_where_each_platform_ships_them() {
        assert!(notices_text("macos", None, None).contains("Voltrus Tools.app › Contents"));
        let windows = notices_text("windows", Some(Path::new(r"C:\Tools\Voltrus Tools")), None);
        assert!(windows.contains("next to voltrus-tools.exe"), "{windows}");
        assert!(windows.contains(r"C:\Tools\Voltrus Tools"), "{windows}");
        assert!(!windows.contains(".app"), "{windows}");
        let appimage = notices_text(
            "linux",
            Some(Path::new("/tmp/.mount_x/usr/bin")),
            Some(Path::new("/tmp/.mount_x")),
        );
        assert!(appimage.contains("inside the AppImage"), "{appimage}");
        assert!(
            appimage.contains("/tmp/.mount_x/usr/share/doc/voltrus-tools"),
            "{appimage}"
        );
        // A source build on Linux: the notices online.
        let source = notices_text("linux", Some(Path::new("/home/me/target/debug")), None);
        assert!(
            source.contains("github.com/VoltrusID/voltrus-explorers"),
            "{source}"
        );
        assert!(!source.contains(".app"), "{source}");
    }
}
