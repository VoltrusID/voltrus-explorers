//! The inspector's "Live check" card: what a point from Voltrus
//! Commissioning still has to show, and where its signed readings are.

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div};
use vt_app_core::ConnectionId;
use vt_app_core::live_check::{LiveCheck, Phase, Sent};
use vt_ui::Icon;
use vt_ui::components::{Button, section_label};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::live::Live;
use crate::model::live_check::{Entry, point_of};

/// The card for the selected point, when a check on this connection is for
/// it or still looks for its point.
pub fn card(
    model: &AppModel,
    connection: ConnectionId,
    live: &Live,
    point: u32,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let here = |entry: &&Entry| entry.connection == connection;
    let mut entries = model.checks.entries.iter().filter(here);
    if let Some(entry) = entries.clone().find(|e| point_of(e, live) == Some(point)) {
        return Some(checking(model, entry, cx));
    }
    let lost = entries.find(|entry| point_of(entry, live).is_none())?;
    let name = live.point(point)?.0.name.clone();
    Some(attach(lost, name, cx))
}

fn shell(cx: &mut Context<AppModel>) -> Div {
    let theme = theme(cx).clone();
    div()
        .debug_selector(|| "live-check".to_owned())
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .p(SPACE_6)
        .rounded(RADIUS_MD)
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg)
        .child(section_label("Live check", cx))
}

fn line(text: impl Into<SharedString>, cx: &Context<AppModel>) -> Div {
    div()
        .text_size(FONT_SMALL)
        .text_color(theme(cx).fg_muted)
        .child(text.into())
}

/// The connection lists its points under names of its own: ask which it is.
fn attach(entry: &Entry, point: String, cx: &mut Context<AppModel>) -> AnyElement {
    let (project, tag) = (entry.link.project.clone(), entry.link.tag.clone());
    let text = if entry.link.address.is_empty() {
        format!("Which point is {tag}? Select it in the table.")
    } else {
        format!(
            "Which point is {tag} ({})? Select it in the table.",
            entry.link.address
        )
    };
    shell(cx)
        .child(line(text, cx))
        .child(div().flex().child(
            Button::new("live-check-attach", format!("It is {point}")).on_click(cx.listener(
                move |model, _, _, cx| {
                    model.attach_live_check(&project, &tag, point.clone(), cx);
                },
            )),
        ))
        .into_any_element()
}

fn checking(model: &AppModel, entry: &Entry, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let (project, tag) = (entry.link.project.clone(), entry.link.tag.clone());
    let card = shell(cx);
    let check = match &entry.check {
        Ok(check) => check,
        Err(reason) => return card.child(line(reason.clone(), cx)).into_any_element(),
    };
    let start = |label: &'static str, cx: &mut Context<AppModel>| {
        let (project, tag) = (project.clone(), tag.clone());
        Button::new("live-check-start", label)
            .icon(Icon::Play)
            .primary()
            .disabled(model.checks.asking())
            .on_click(cx.listener(move |model, _, _, cx| {
                model.start_live_check(&project, &tag, cx);
            }))
    };
    let open = |cx: &mut Context<AppModel>| {
        let (project, tag) = (project.clone(), tag.clone());
        Button::new("live-check-project", "Open project")
            .ghost()
            .on_click(cx.listener(move |model, _, _, cx| {
                model.open_live_check_project(&project, &tag, cx);
            }))
    };
    let buttons = || div().flex().flex_wrap().gap(SPACE_4);

    if let Some(pairing) = &model.checks.pairing {
        return card
            .child(line(
                "Connect this computer to your Commissioning account in the browser. The page \
                 has to show this code:",
                cx,
            ))
            .child(
                div()
                    .debug_selector(|| "live-check-code".to_owned())
                    .font_family(MONO)
                    .text_size(FONT_TITLE)
                    .font_weight(FontWeight::BOLD)
                    .child(pairing.code.clone()),
            )
            .child(line("The check starts by itself once you have.", cx))
            .child(
                buttons().child(
                    Button::new("live-check-cancel", "Cancel")
                        .on_click(cx.listener(|model, _, _, cx| model.cancel_live_pairing(cx))),
                ),
            )
            .into_any_element();
    }

    let card = card.child(steps(check, &theme));
    let card = match &check.phase {
        Phase::Ready => card
            .child(line(
                "Tools only reads. Each value that counts is signed and sent to Commissioning \
                 under your name.",
                cx,
            ))
            .child(buttons().child(start("Start live check", cx))),
        Phase::Running => {
            let hint = if check.is_waiting_for_server() {
                "All values taken. They are kept on this computer until Commissioning has \
                 them."
                    .to_owned()
            } else if check.holding().is_some() {
                "Hold it there…".to_owned()
            } else {
                check
                    .next()
                    .map(|step| format!("{}.", step.hint))
                    .unwrap_or_default()
            };
            let (project, tag) = (project.clone(), tag.clone());
            card.child(
                div()
                    .text_size(FONT_BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(hint),
            )
            .child(
                buttons().child(Button::new("live-check-stop", "Stop").on_click(
                    cx.listener(move |model, _, _, cx| model.stop_live_check(&project, &tag, cx)),
                )),
            )
        }
        Phase::Verified => card
            .child(
                div()
                    .debug_selector(|| "live-check-verified".to_owned())
                    .flex()
                    .items_center()
                    .gap(SPACE_3)
                    .text_size(FONT_BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.success)
                    .child(vt_ui::icon(Icon::CircleCheck, ICON_MD, theme.success))
                    .child("Verified live"),
            )
            .child(buttons().child(open(cx))),
        Phase::Stopped(reason) => card
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.danger)
                    .child(reason.clone()),
            )
            .child(buttons().child(start("Start again", cx)).child(open(cx))),
    };
    card.when_some(model.checks.notice.clone(), |card, notice| {
        card.child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.warning)
                .child(notice),
        )
    })
    .into_any_element()
}

/// "✓ 0 %  0.1", one row per step.
fn steps(check: &LiveCheck, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .children(check.steps.iter().enumerate().map(|(index, step)| {
            let (icon, color, state) = match step.taken {
                Some(taken) if taken.sent == Sent::Received => {
                    (Icon::CircleCheck, theme.success, "")
                }
                Some(_) => (Icon::Clock, theme.warning, "waiting to be sent"),
                None if check.holding() == Some(index) => (Icon::CircleDot, theme.accent, ""),
                None => (Icon::Circle, theme.fg_dim, ""),
            };
            div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .text_size(FONT_BODY)
                .child(vt_ui::icon(icon, ICON_MD, color))
                .child(step.label.clone())
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(state),
                )
                .when_some(step.taken, |row, taken| {
                    row.child(div().font_family(MONO).text_size(FONT_SMALL).child(
                        if check.is_digital() {
                            String::new()
                        } else {
                            vt_ui::chart::format_value(taken.value)
                        },
                    ))
                })
        }))
}
