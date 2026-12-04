//! The inspector's CAN cards: the client's adapter and DBC, and sending a
//! frame or a DBC message.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, SharedString, div};
use vt_protocol::{CanClientSpec, CanDbc};
use vt_ui::Icon;
use vt_ui::components::{Button, checkbox, field, section_label, truncated_with_tooltip};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::can::CanSendForm;
use crate::model::live::Live;

/// A CAN client's adapter, rates, DBC and the controller's state.
pub fn session_card(
    spec: &CanClientSpec,
    live: Option<&Live>,
    cx: &Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let row = |label: &'static str, value: String| {
        div()
            .flex()
            .justify_between()
            .gap(SPACE_4)
            .text_size(FONT_SMALL)
            .child(div().flex_none().text_color(theme.fg_muted).child(label))
            .child(truncated_with_tooltip(label, value).font_family(MONO))
    };
    let dbc = match (&spec.dbc, live.and_then(|live| live.can.dbc.as_ref())) {
        (CanDbc::None, _) => "None".to_owned(),
        (dbc, Some(info)) => format!("{} · {} messages", dbc.name(), info.messages.len()),
        (dbc, None) => dbc.name().to_owned(),
    };
    div()
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .child(section_label("CAN", cx))
        .child(row("Adapter", spec.adapter.kind_name().to_owned()))
        .when(spec.adapter.has_bitrate(), |this| {
            this.child(row(
                "Bit rate",
                match spec.data_bitrate {
                    Some(data) => format!(
                        "{} / {}",
                        vt_protocol::can_rate_text(spec.bitrate),
                        vt_protocol::can_rate_text(data)
                    ),
                    None => vt_protocol::can_rate_text(spec.bitrate),
                },
            ))
        })
        .when(spec.listen_only, |this| {
            this.child(row("Mode", "Listen only".to_owned()))
        })
        .child(row("DBC", dbc))
        .when_some(live.and_then(|live| live.can.bus.clone()), |this, state| {
            this.child(row("Controller", state))
        })
        .into_any_element()
}

/// Send any frame, or a DBC message from signal values.
pub fn send_card(
    live: &Live,
    form: &CanSendForm,
    listen_only: bool,
    cx: &Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let running = live.session.is_some();
    let (extended, fd) = (form.extended, form.fd);
    let result = live.can.sent.clone();
    let shortcuts = live.can.shortcuts(&live.points);
    let has_dbc = live.can.dbc.is_some();

    div()
        .flex()
        .flex_col()
        .gap(SPACE_5)
        .child(section_label("Send", cx))
        .child(field(
            if has_dbc {
                "Identifier (hex) or DBC message"
            } else {
                "Identifier (hex)"
            },
            form.id.clone(),
            cx,
        ))
        .child(field(
            if has_dbc {
                "Data bytes (hex) or Signal=value, …"
            } else {
                "Data bytes (hex)"
            },
            form.data.clone(),
            cx,
        ))
        .when(!shortcuts.is_empty(), |this| {
            this.child(
                div().flex().flex_wrap().gap(SPACE_3).children(
                    shortcuts
                        .into_iter()
                        .enumerate()
                        .map(|(index, (message, signals))| {
                            let label = message.clone();
                            Button::new(
                                ElementId::NamedInteger("can-shortcut".into(), index as u64),
                                label,
                            )
                            .compact()
                            .tooltip(format!("{message}: {signals}"))
                            .on_click(cx.listener(
                                move |model, _, _, cx| {
                                    model.fill_can_message(message.clone(), signals.clone(), cx);
                                },
                            ))
                        }),
                ),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_5)
                .child(checkbox(
                    "can-send-extended",
                    extended,
                    "29-bit",
                    cx.listener(|model, _, _, cx| model.toggle_can_extended(cx)),
                    cx,
                ))
                .child(checkbox(
                    "can-send-fd",
                    fd,
                    "CAN FD",
                    cx.listener(|model, _, _, cx| model.toggle_can_fd(cx)),
                    cx,
                ))
                .child(div().flex_1())
                .child(
                    Button::new("can-send", "Send")
                        .icon(Icon::Send)
                        .primary()
                        .disabled(!running || listen_only)
                        .on_click(cx.listener(|model, _, window, cx| {
                            model.send_can(window, cx);
                        })),
                ),
        )
        .when(!running || listen_only, |this| {
            this.child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .child(if listen_only {
                        "This connection listens only; edit it to send."
                    } else {
                        "Connect to send frames."
                    }),
            )
        })
        .when_some(result, |this, result| {
            let (glyph, color, text): (Icon, gpui::Hsla, SharedString) = match result {
                Ok(frame) => (
                    Icon::CircleCheck,
                    theme.success,
                    format!("Sent {frame}").into(),
                ),
                Err(error) => (Icon::CircleAlert, theme.danger, error.into()),
            };
            this.child(
                div()
                    .flex()
                    .items_start()
                    .gap(SPACE_3)
                    .text_size(FONT_SMALL)
                    .text_color(color)
                    .child(vt_ui::icon(glyph, ICON_MD, color))
                    .child(div().flex_1().min_w_0().child(text)),
            )
        })
        .into_any_element()
}
