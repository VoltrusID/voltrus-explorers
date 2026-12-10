//! The usage ping's first-launch notice, under the tab bar: one sentence on
//! what the daily ping sends, "Privacy" (the policy in the browser), "Turn
//! off" (the same as Settings ▸ Privacy) and "Got it". Shown once per
//! install, in every build that pings; the ping waits until it is dismissed.

use gpui::prelude::*;
use gpui::{AnyElement, Context, div};
use vt_ui::Icon;
use vt_ui::components::{Button, IconButton};
use vt_ui::theme::*;

use crate::model::AppModel;

/// The notice's sentence.
pub const TEXT: &str = "Voltrus Tools sends one anonymous usage ping a day (version, system, \
                        plan and a random install ID) so we can count copies in use.";

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    if !model.licensing.ping_notice {
        return None;
    }
    let theme = theme(cx).clone();
    Some(
        div()
            .debug_selector(|| "ping-notice".to_owned())
            .id("ping-notice")
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .px(SPACE_6)
            .py(SPACE_2)
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.border)
            .text_size(FONT_SMALL)
            .child(vt_ui::icon(Icon::Info, ICON_SM, theme.fg_muted))
            .child(
                div()
                    .debug_selector(|| "ping-notice-text".to_owned())
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.fg_muted)
                    .child(TEXT),
            )
            .child(
                Button::new("ping-notice-privacy", "Privacy")
                    .ghost()
                    .compact()
                    .tooltip("Opens the Voltrus Tools privacy policy in your browser")
                    .on_click(cx.listener(|model, _, _, cx| model.open_ping_privacy(cx))),
            )
            .child(
                Button::new("ping-notice-off", "Turn off")
                    .ghost()
                    .compact()
                    .tooltip("Stops the ping. Settings ▸ Privacy turns it on again")
                    .on_click(cx.listener(|model, _, _, cx| model.turn_off_ping_from_notice(cx))),
            )
            .child(
                Button::new("ping-notice-ok", "Got it")
                    .compact()
                    .on_click(cx.listener(|model, _, _, cx| model.dismiss_ping_notice(cx))),
            )
            .child(
                IconButton::new("ping-notice-dismiss", Icon::X)
                    .tooltip("Hide this notice")
                    .on_click(cx.listener(|model, _, _, cx| model.dismiss_ping_notice(cx))),
            )
            .into_any_element(),
    )
}
