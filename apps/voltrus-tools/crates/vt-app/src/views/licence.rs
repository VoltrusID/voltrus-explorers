//! The Pro sheet (start the trial, subscribe, sign in with Voltrus, restore;
//! in licence-key builds also a legacy key), the About sheet and the licence
//! item in the status bar.
//!
//! Before the trial starts the sheet says how long it lasts, what stops when
//! it ends and what Pro costs, as App Review guideline 3.1.1 asks; the direct
//! download says the same.

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, FontWeight, MouseButton, SharedString, div, hsla, px};
use vt_store::{GRACE_DAYS, Licence, PRO_MONTHLY, PRO_YEARLY, TRIAL_DAYS, format_date};
use vt_ui::Icon;
use vt_ui::components::{Button, IconButton, brand_mark, field, kbd, pill, section_label};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::licence::{
    Busy, LICENCE, LicenceConfirm, LicenceDismiss, Sheet, plural_days as days,
};

/// Everything the trial and the unlock cover.
const PROTOCOLS: [&str; 14] = [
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
];

/// The trial, Pro or read-only state in the status bar; nothing for the old
/// unlock or source builds.
pub fn status_item(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let theme = theme(cx).clone();
    let (glyph, text, color) = match model.licensing.licence {
        Licence::NotStarted => (Icon::Play, "Start free trial".to_owned(), theme.accent),
        Licence::Trial { days_left, .. } => (
            Icon::Clock,
            format!("Trial · {} left", days(days_left)),
            if days_left <= 3 {
                theme.warning
            } else {
                theme.accent
            },
        ),
        Licence::Expired => (
            Icon::Lock,
            "Read-only · Subscribe".to_owned(),
            theme.warning,
        ),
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
        Sheet::About => about_text(model),
    };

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
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .flex()
                .flex_col()
                .w(px(560.0))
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
                                        .text_size(FONT_EMPHASIS)
                                        .text_color(theme.fg_muted)
                                        .child(lead),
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
                        .children(body.into_iter().map(|part| part.render(&theme, cx)))
                        .when_some(account_row(model, cx), |this, row| this.child(row))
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

/// Sold builds: the Voltrus account, with Sign in or Sign out.
fn account_row(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let licensing = &model.licensing;
    if !licensing.has_account() || licensing.licence == Licence::Unrestricted {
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
        None => (
            "Pro comes with your Voltrus account.".to_owned(),
            Button::new(
                "licence-sign-in",
                if busy == Some(Busy::SignIn) {
                    "Signing in…"
                } else {
                    "Sign in"
                },
            )
            .disabled(busy.is_some())
            .on_click(cx.listener(|model, _, window, cx| model.sign_in(window, cx))),
        ),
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
                    .flex_1()
                    .min_w_0()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(text),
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
    /// Each protocol as a pill: what the trial and Pro include.
    Protocols,
    /// Pro's plans: name and price.
    Plans(Vec<(&'static str, String)>),
    /// A highlighted note with an icon.
    Note(Icon, SharedString),
    /// A heading and paragraphs.
    Section(&'static str, Vec<SharedString>),
}

impl Part {
    fn render(self, theme: &Theme, cx: &App) -> AnyElement {
        match self {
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
            Part::Plans(plans) => div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(section_label("Voltrus Tools Pro", cx))
                .child(div().flex().gap(SPACE_4).children(plans.into_iter().map(
                    |(name, price)| {
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(SPACE_2)
                            .p(SPACE_5)
                            .rounded(RADIUS_LG)
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .text_size(FONT_SMALL)
                                    .text_color(theme.fg_muted)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(FONT_EMPHASIS)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(price),
                            )
                    },
                )))
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(
                            "Every tool, plus Voltrus Connect: profile sync, teams, the AI \
                             assistant and Remote.",
                        ),
                )
                .into_any_element(),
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
            Part::Section(heading, paragraphs) => div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(section_label(heading, cx))
                .children(paragraphs.into_iter().map(|text| {
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(text)
                }))
                .into_any_element(),
        }
    }
}

/// Pro's prices: StoreKit's in store builds ("$12.99", made "$12.99/month"),
/// `store.json`'s display strings in licence-key builds ("$12/month").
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

/// The plans block, without prices while they're unknown (offline).
fn plans(model: &AppModel) -> Part {
    let (monthly, yearly) = plan_prices(model);
    Part::Plans(vec![
        ("Monthly", monthly.unwrap_or_else(|| "Monthly".to_owned())),
        ("Yearly", yearly.unwrap_or_else(|| "Yearly".to_owned())),
    ])
}

fn unlock_text(model: &AppModel) -> (SharedString, SharedString, Vec<Part>) {
    let read_only = "Your saved connections, layouts and the data you recorded stay open to read.";
    match model.licensing.licence {
        Licence::NotStarted => (
            format!("Try Voltrus Tools free for {TRIAL_DAYS} days").into(),
            "Connect, simulate and write with every tool. Starting the trial costs nothing."
                .into(),
            vec![
                Part::Protocols,
                Part::Note(
                    Icon::Clock,
                    format!(
                        "After {TRIAL_DAYS} days, connecting, simulating and writing stop until you \
                         subscribe to Voltrus Tools Pro. {read_only}"
                    )
                    .into(),
                ),
                plans(model),
            ],
        ),
        Licence::Trial { days_left, .. } => (
            if days_left == 1 {
                "Last day of your free trial".into()
            } else {
                format!("{} left in your free trial", days(days_left)).into()
            },
            "Subscribe to Voltrus Tools Pro to keep connecting, simulating and writing after the \
             trial."
                .into(),
            vec![
                plans(model),
                Part::Note(
                    Icon::Info,
                    format!("When the trial ends the app turns read-only. {read_only}").into(),
                ),
            ],
        ),
        Licence::Expired => (
            "Voltrus Tools is read-only".into(),
            "Subscribe to Voltrus Tools Pro to connect, simulate and write again.".into(),
            vec![
                Part::Note(Icon::Lock, read_only.into()),
                plans(model),
            ],
        ),
        Licence::Pro {
            expires_at,
            grace,
            ..
        } => (
            "Voltrus Tools Pro".into(),
            match (expires_at, grace) {
                (Some(ends), true) => format!(
                    "Your subscription ended on {}. Voltrus Tools keeps working for up to \
                     {GRACE_DAYS} days while it checks for a renewal.",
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
                "This version stays yours: builds released up to {} keep working. Subscribe again \
                 for newer versions.",
                format_date(cutoff)
            )
            .into(),
            vec![plans(model)],
        ),
        Licence::Unlocked => (
            "Voltrus Tools is unlocked".into(),
            "Every tool, for good. Thank you for buying Voltrus Tools.".into(),
            vec![Part::Protocols],
        ),
        Licence::Unrestricted => (
            "Every tool is unlocked".into(),
            "This copy of Voltrus Tools was built from source, so nothing in it is sold.".into(),
            vec![Part::Protocols],
        ),
    }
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
        Licence::NotStarted => format!("The {TRIAL_DAYS}-day free trial hasn't started."),
        Licence::Trial { days_left, .. } => {
            format!("Free trial: {} left.", days(days_left))
        }
        Licence::Expired => "Read-only until you subscribe to Voltrus Tools Pro.".to_owned(),
        Licence::Pro {
            expires_at: Some(ends),
            grace: false,
            ..
        } => format!("Voltrus Tools Pro until {}.", format_date(ends)),
        Licence::Pro { grace: true, .. } => "Voltrus Tools Pro: checking for a renewal.".to_owned(),
        Licence::Pro { .. } => "Voltrus Tools Pro.".to_owned(),
        Licence::Fallback { cutoff } => format!(
            "Pro fallback licence: builds released up to {} work for good.",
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
        "Third-party notices and licences are in Voltrus Tools.app › Contents › Resources › \
         Licenses."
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
    if licensing.uses_keys() {
        let licence = licensing.licence;
        let (buttons, fine_print) = key_buttons(model, sheet, cx);
        return footer_frame(buttons, fine_print, sheet, licence, &theme, cx);
    }
    let busy = licensing.busy;
    let waiting = |item: Busy, label: String| -> String {
        if busy == Some(item) {
            "Waiting for the App Store…".to_owned()
        } else {
            label
        }
    };
    let (monthly_price, yearly_price) = plan_prices(model);
    let plan = |product: &'static str, primary: bool| {
        let (id, item, name, price) = if product == PRO_MONTHLY {
            ("licence-monthly", Busy::Monthly, "Monthly", &monthly_price)
        } else {
            ("licence-yearly", Busy::Yearly, "Yearly", &yearly_price)
        };
        let label = waiting(
            item,
            match price {
                Some(price) => format!("{name} · {price}"),
                None => format!("Subscribe {}", name.to_lowercase()),
            },
        );
        let button = Button::new(id, label)
            .disabled(busy.is_some())
            .on_click(cx.listener(move |model, _, window, cx| {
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
    let renews = "Pro renews automatically until you cancel it in your Apple Account settings at \
                  least 24 hours before the period ends. Terms: \
                  apple.com/legal/internet-services/itunes/dev/stdeula · Privacy: \
                  voltrus.id/voltrus-tools/privacy";

    let mut buttons: Vec<AnyElement> = Vec::new();
    let mut fine_print = None;
    match (sheet, licence) {
        (Sheet::Unlock, Licence::NotStarted) => {
            buttons.push(restore.into_any_element());
            buttons.push(div().flex_1().into_any_element());
            buttons.push(plan(PRO_YEARLY, false).into_any_element());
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
            fine_print = Some(
                "The trial is a free in-app purchase. Pro renews automatically until you cancel \
                 it in your Apple Account settings.",
            );
        }
        (Sheet::Unlock, Licence::Trial { .. } | Licence::Expired | Licence::Fallback { .. }) => {
            buttons.push(restore.into_any_element());
            buttons.push(div().flex_1().into_any_element());
            buttons.push(plan(PRO_MONTHLY, false).into_any_element());
            buttons.push(plan(PRO_YEARLY, true).into_any_element());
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
    footer_frame(buttons, fine_print, sheet, licence, &theme, cx)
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
            Some("The trial needs no account and no payment."),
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
            Some("Removing the key frees it to activate on another Mac."),
        ),
        _ => (vec![spacer(), done.into_any_element()], None),
    }
}

fn footer_frame(
    buttons: Vec<AnyElement>,
    fine_print: Option<&'static str>,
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
                .child(hint("↵", primary_hint(sheet, licence), theme, cx))
                .child(hint("esc", "close", theme, cx)),
        )
        .into_any_element()
}

/// What Enter does on this sheet.
fn primary_hint(sheet: Sheet, licence: Licence) -> &'static str {
    match (sheet, licence) {
        (Sheet::Unlock, Licence::NotStarted) => "start trial",
        (Sheet::Unlock, Licence::Trial { .. } | Licence::Expired | Licence::Fallback { .. }) => {
            "subscribe"
        }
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
        assert_eq!(PROTOCOLS.len(), vt_protocol::Protocol::ALL.len());
        assert_eq!(vt_protocol::Protocol::ALL.len(), 14);
    }
}
