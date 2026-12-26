//! The confirmation sheet: exactly what an assistant-requested write or
//! scan would send, and the only way to send it. Its Confirm button is a
//! user event handler; the model refuses to confirm while an assistant
//! action runs (`vt_assist::gate::AssistGate::confirm`).

use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, FontWeight, MouseButton, SharedString, div, px};
use vt_assist::gate::Effect;
use vt_protocol::Command as EngineCommand;
use vt_ui::Icon;
use vt_ui::components::{Button, pill};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::assistant::UserClick;

fn line(label: &'static str, value: impl Into<SharedString>, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .gap(SPACE_5)
        .py(SPACE_2)
        .child(
            div()
                .flex_none()
                .w(px(130.0))
                .text_color(theme.fg_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(MONO)
                .child(value.into()),
        )
}

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(confirm) = model.assistant.confirm.as_ref() else {
        return div().into_any_element();
    };
    let Some(pending) = model
        .assistant
        .gate
        .pending()
        .into_iter()
        .find(|pending| pending.id == confirm.id)
    else {
        return div().into_any_element();
    };
    let theme = theme(cx).clone();
    let typed = confirm.value.read(cx).value().trim().parse::<f64>().ok();
    let details = model.describe_with_value(&pending, typed.filter(|value| value.is_finite()));
    let is_write = matches!(pending.command, EngineCommand::Write { .. });
    let title = match pending.effect {
        Effect::Network => "The assistant wants to scan the network",
        _ => "The assistant wants to change a device",
    };
    let action_label = match pending.effect {
        Effect::Network => "Scan",
        _ if is_write => "Write to the device",
        _ => "Send to the device",
    };

    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(SPACE_10)
        .bg(gpui::hsla(
            0.0,
            0.0,
            0.0,
            if theme.dark { 0.55 } else { 0.3 },
        ))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id("assist-confirm-sheet")
                .flex()
                .flex_col()
                .w(px(560.0))
                .max_w_full()
                .rounded(RADIUS_XL)
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.warning.alpha(0.6))
                .shadow(theme.shadow(Elevation::Modal))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(SPACE_5)
                        .px(SPACE_7)
                        .pt(SPACE_7)
                        .pb(SPACE_5)
                        .child(vt_ui::icon(Icon::CircleAlert, ICON_LG, theme.warning))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACE_2)
                                .child(
                                    div()
                                        .text_size(FONT_TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_muted)
                                        .child(
                                            "Nothing has been sent. Check what will be sent; only \
                                             your click sends it, once.",
                                        ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .mx(SPACE_7)
                        .px(SPACE_6)
                        .py(SPACE_4)
                        .rounded(RADIUS_LG)
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border)
                        .text_size(FONT_SMALL)
                        .children(
                            details
                                .into_iter()
                                .map(|(label, value)| line(label, value, &theme)),
                        )
                        .when(is_write, |this| {
                            this.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACE_5)
                                    .pt(SPACE_3)
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(130.0))
                                            .text_color(theme.fg_muted)
                                            .child("New value"),
                                    )
                                    .child(div().w(px(160.0)).child(confirm.value.clone()))
                                    .child(
                                        div()
                                            .text_size(FONT_CAPTION)
                                            .text_color(theme.fg_dim)
                                            .child("A value you change here is yours"),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_5)
                        .px(SPACE_7)
                        .py(SPACE_6)
                        .child(div().flex_1().min_w_0().text_size(FONT_SMALL).map(|this| {
                            match &confirm.error {
                                Some(error) => this.text_color(theme.danger).child(error.clone()),
                                None => this
                                    .flex()
                                    .gap(SPACE_3)
                                    .child(pill(pending.effect.name(), theme.warning))
                                    .child(div().text_color(theme.fg_dim).child(format!(
                                        "asked by the assistant ({})",
                                        pending.call
                                    ))),
                            }
                        }))
                        .child(
                            Button::new("assist-confirm-cancel", "Don't send")
                                .ghost()
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.cancel_pending(window, cx);
                                })),
                        )
                        .child(
                            Button::new("assist-confirm-send", action_label)
                                .danger()
                                .on_click(cx.listener(|model, event: &ClickEvent, window, cx| {
                                    model.confirm_pending(UserClick::from_click(event), window, cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}
