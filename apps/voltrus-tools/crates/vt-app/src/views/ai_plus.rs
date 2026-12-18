//! The AI Plus sheet: what the add-on adds, its plans and prices (StoreKit's
//! in store builds, never built in), and how it is bought: the App Store in
//! store builds, the Voltrus console in the direct download. Also the AI Plus
//! row in Settings.

use gpui::prelude::*;
use gpui::{AnyElement, Context, FontWeight, SharedString, div};
use vt_store::{AI_PLUS_MONTHLY, AI_PLUS_YEARLY};
use vt_ui::Icon;
use vt_ui::components::{Button, pill, section_label};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::ai_plus::per_period;
use crate::model::licence::Busy;

/// What AI Plus adds, one line each.
pub const INCLUDES: [&str; 3] = [
    "Chat with the assistant about your connections; it proposes changes you confirm.",
    "PDF manuals read with AI: register maps from the device's own documentation.",
    "Your own knowledge library of manuals and notes, also for the CLI and MCP.",
];

/// The App Store's terms for an auto-renewable subscription (App Review
/// 3.1.2), under the plans.
pub const RENEWS: &str = "AI Plus is one seat for your Voltrus account, beside any plan. It renews \
                          automatically until you cancel it in your Apple Account settings at \
                          least 24 hours before the period ends. Terms: \
                          apple.com/legal/internet-services/itunes/dev/stdeula · Privacy: \
                          voltrus.id/voltrus-tools/privacy";

/// Signed out, under the plans: why AI Plus, unlike Pro, needs an account
/// (App Review 5.1.1(v) allows sign-in for account-based features).
pub const ACCOUNT_NEEDED: &str = "AI Plus runs on Voltrus servers for your account, so it needs \
                                  a free Voltrus account. You sign in before buying.";

/// The direct download's line under the plans.
pub const CONSOLE: &str = "AI Plus is bought per seat in the Voltrus console (card or QRIS) and \
                           comes with your Voltrus account.";

/// Whether this copy buys through the App Store (store builds, and previews
/// in source builds) rather than the console.
pub fn app_store(model: &AppModel) -> bool {
    !model.licensing.uses_keys() && !vt_store::license_build()
}

/// The monthly and yearly prices, per period; `None` while the App Store
/// hasn't answered (and always in the direct download).
pub fn prices(model: &AppModel) -> (Option<String>, Option<String>) {
    let prices = &model.licensing.prices;
    (
        per_period(prices.ai_plus_monthly.as_ref(), "month"),
        per_period(prices.ai_plus_yearly.as_ref(), "year"),
    )
}

/// The sheet's title and lead.
pub fn text(model: &AppModel) -> (SharedString, SharedString) {
    if model.ai_plus_active() {
        (
            "AI Plus is active".into(),
            "Chat, PDF manuals read with AI and your knowledge library are on for this account. \
             Thank you!"
                .into(),
        )
    } else {
        (
            "AI Plus".into(),
            "The assistant that works in the app, for every protocol. Per seat, beside Community \
             or Pro."
                .into(),
        )
    }
}

/// What AI Plus adds and its two plans.
pub fn body(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let (monthly, yearly) = prices(model);
    let store = app_store(model);
    let card = |name: &'static str, price: Option<String>| {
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
            .border_color(theme.border)
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(name),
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
    let known = monthly.is_some() || yearly.is_some();
    let signed_out = model.licensing.user.is_none();
    let free = match model.free_imports_line() {
        Some(line) => format!("Without it: {line}, and dropping CSV, Excel and device files."),
        None => "Without it: 3 free AI imports per account, and dropping CSV, Excel and device \
                 files."
            .to_owned(),
    };
    div()
        .debug_selector(|| "ai-plus-body".to_owned())
        .id("ai-plus-body")
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(section_label("What AI Plus adds", cx))
                .children(INCLUDES.iter().map(|line| {
                    div()
                        .flex()
                        .items_start()
                        .gap(SPACE_3)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(vt_ui::icon(Icon::Sparkles, ICON_SM, theme.accent))
                        .child(div().flex_1().min_w_0().child(*line))
                }))
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim)
                        .child(free),
                ),
        )
        .when(!model.ai_plus_active(), |this| {
            this.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_4)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACE_3)
                            .child(section_label("Plans", cx))
                            .child(pill("Per seat", theme.accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_4)
                            .child(card("Monthly", monthly))
                            .child(card("Yearly", yearly)),
                    )
                    .when(store && !known, |this| {
                        this.child(
                            div()
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child("Prices appear when the App Store answers."),
                        )
                    })
                    .when(store && signed_out, |this| {
                        this.child(
                            div()
                                .debug_selector(|| "ai-plus-account-needed".to_owned())
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .child(ACCOUNT_NEEDED),
                        )
                    }),
            )
        })
        .into_any_element()
}

/// The footer's buttons and fine print, and whether Enter subscribes.
pub fn footer(
    model: &AppModel,
    cx: &mut Context<AppModel>,
) -> (Vec<AnyElement>, Option<&'static str>, bool) {
    let licensing = &model.licensing;
    let busy = licensing.busy;
    let active = model.ai_plus_active();
    let mut buttons: Vec<AnyElement> = Vec::new();
    let done = Button::new("ai-plus-done", "Done")
        .primary()
        .on_click(cx.listener(|model, _, window, cx| model.close_licence_sheet(window, cx)));
    if !app_store(model) {
        if licensing.user.is_some() {
            buttons.push(
                Button::new(
                    "ai-plus-check",
                    if busy == Some(Busy::Check) {
                        "Checking…"
                    } else {
                        "Check again"
                    },
                )
                .ghost()
                .icon(Icon::RefreshCw)
                .disabled(busy.is_some())
                .on_click(cx.listener(|model, _, _, cx| model.check_ai_plus(cx)))
                .into_any_element(),
            );
        }
        buttons.push(div().flex_1().into_any_element());
        if active {
            buttons.push(done.into_any_element());
            return (buttons, None, false);
        }
        for (product, id, label, primary) in [
            (AI_PLUS_MONTHLY, "ai-plus-monthly", "Buy monthly", false),
            (AI_PLUS_YEARLY, "ai-plus-yearly", "Buy yearly", true),
        ] {
            let button = Button::new(id, label)
                .disabled(busy.is_some())
                .on_click(cx.listener(move |model, _, window, cx| {
                    model.buy_ai_plus(product, window, cx);
                }));
            buttons.push(if primary { button.primary() } else { button }.into_any_element());
        }
        return (buttons, Some(CONSOLE), true);
    }
    let waiting = |item: Busy, label: String| -> String {
        if busy == Some(item) {
            "Waiting for the App Store…".to_owned()
        } else {
            label
        }
    };
    buttons.push(
        Button::new(
            "ai-plus-restore",
            waiting(Busy::Restore, "Restore purchases".to_owned()),
        )
        .ghost()
        .icon(Icon::RefreshCw)
        .disabled(busy.is_some())
        .on_click(cx.listener(|model, _, _, cx| model.restore_purchases(cx)))
        .into_any_element(),
    );
    buttons.push(div().flex_1().into_any_element());
    if active {
        buttons.push(done.into_any_element());
        return (buttons, None, false);
    }
    let (monthly, yearly) = prices(model);
    for (product, id, item, name, price, primary) in [
        (
            AI_PLUS_MONTHLY,
            "ai-plus-monthly",
            Busy::AiPlusMonthly,
            "Monthly",
            monthly,
            false,
        ),
        (
            AI_PLUS_YEARLY,
            "ai-plus-yearly",
            Busy::AiPlusYearly,
            "Yearly",
            yearly,
            true,
        ),
    ] {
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
                model.buy_ai_plus(product, window, cx);
            }));
        buttons.push(if primary { button.primary() } else { button }.into_any_element());
    }
    (buttons, Some(RENEWS), true)
}

/// Settings: the AI Plus row (sold builds): on, or what it adds and the
/// button to the sheet.
pub fn settings_row(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    if !model.licensing.sells() {
        return None;
    }
    let theme = theme(cx).clone();
    let active = model.ai_plus_active();
    let line: SharedString = if active {
        "AI Plus is active on this account.".into()
    } else {
        match model.free_imports_line() {
            Some(line) => format!("Chat and PDF manuals read with AI. {line}.").into(),
            None => "Chat and PDF manuals read with AI, per seat.".into(),
        }
    };
    Some(
        div()
            .debug_selector(|| "settings-ai-plus".to_owned())
            .id("settings-ai-plus")
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(section_label("AI Plus", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .child(vt_ui::icon(Icon::Sparkles, ICON_MD, theme.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(line),
                    )
                    .child(
                        Button::new(
                            "settings-ai-plus-open",
                            if active {
                                "Manage…"
                            } else {
                                "Get AI Plus…"
                            },
                        )
                        .on_click(cx.listener(|model, _, _, cx| model.see_ai_plus(cx))),
                    ),
            )
            .into_any_element(),
    )
}
