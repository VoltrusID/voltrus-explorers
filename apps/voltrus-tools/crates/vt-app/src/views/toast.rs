//! The toast: one short message in the window's bottom-right corner, above
//! the status bar, with an optional button for the step it leads to.
//!
//! It always fits inside the window: at most [`MAX_WIDTH`] wide (less when
//! the window is narrower), its text wraps to at most [`MAX_LINES`] lines,
//! and a long quoted name or path in it is shortened in the middle, so one
//! long word can't push the text past the border.

use gpui::prelude::*;
use gpui::{Context, Pixels, Window, div, px};
use vt_ui::Icon;
use vt_ui::components::Button;
use vt_ui::theme::*;

use crate::model::AppModel;

/// The widest a toast gets.
pub const MAX_WIDTH: Pixels = px(420.0);
/// Its gap to the window's edges and to the status bar.
pub const MARGIN: Pixels = SPACE_7;
/// Lines of text before the rest is cut with an ellipsis.
pub const MAX_LINES: usize = 3;
/// The text's line height: the icon sits centred on the first line.
const LINE_HEIGHT: Pixels = px(18.0);
/// A quoted name longer than this (in characters) is shortened in the
/// middle.
const MAX_NAME: usize = 32;
/// Any other word (a path, a URL) longer than this is shortened in the
/// middle.
const MAX_WORD: usize = 44;

pub fn render(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> impl IntoElement {
    let Some(toast) = model.toast.as_ref() else {
        return div().into_any_element();
    };
    let theme = theme(cx);
    let color = if toast.error {
        theme.danger
    } else {
        theme.success
    };
    let viewport = window.viewport_size();
    let width = MAX_WIDTH.min(viewport.width - MARGIN * 2.0).max(px(0.0));
    div()
        .debug_selector(|| "toast".to_owned())
        .id("toast")
        .occlude()
        .absolute()
        .bottom(STATUS_BAR_HEIGHT + MARGIN)
        .right(MARGIN)
        .max_w(width)
        .flex()
        .items_start()
        .gap(SPACE_4)
        .px(SPACE_6)
        .py(SPACE_5)
        .rounded(RADIUS_LG)
        .bg(theme.elevated)
        .border_1()
        .border_color(color.alpha(0.4))
        .shadow(theme.shadow(Elevation::Popover))
        .child(
            div()
                .flex_none()
                .h(LINE_HEIGHT)
                .flex()
                .items_center()
                .child(vt_ui::icon(
                    if toast.error {
                        Icon::CircleAlert
                    } else {
                        Icon::CircleCheck
                    },
                    ICON_LG,
                    color,
                )),
        )
        .child(
            div()
                .debug_selector(|| "toast-message".to_owned())
                .flex_1()
                .min_w_0()
                .text_size(FONT_BODY)
                .line_height(LINE_HEIGHT)
                .text_color(theme.fg)
                .text_ellipsis()
                .line_clamp(MAX_LINES)
                .child(fit_message(&toast.message)),
        )
        .when_some(toast.action, |this, action| {
            this.child(
                Button::new("toast-action", action.label())
                    .primary()
                    .compact()
                    .on_click(cx.listener(|model, _, window, cx| {
                        model.run_toast_action(window, cx);
                    })),
            )
        })
        .into_any_element()
}

/// The message with each long quoted name, and each long word, shortened in
/// the middle ("eastron-sdm630-reg…-holding-registers").
pub fn fit_message(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    // Quoted names first: “…” and "…".
    while let Some((start, open, close)) = next_quote(rest) {
        let after_open = &rest[start + open.len_utf8()..];
        let Some(end) = after_open.find(close) else {
            break;
        };
        out.push_str(&rest[..start + open.len_utf8()]);
        out.push_str(&middle_ellipsis(&after_open[..end], MAX_NAME));
        out.push(close);
        rest = &after_open[end + close.len_utf8()..];
    }
    out.push_str(rest);
    // Then every word left too long to wrap.
    let mut fitted = String::with_capacity(out.len());
    let mut word = String::new();
    for c in out.chars() {
        if c.is_whitespace() {
            fitted.push_str(&middle_ellipsis(&word, MAX_WORD));
            word.clear();
            fitted.push(c);
        } else {
            word.push(c);
        }
    }
    fitted.push_str(&middle_ellipsis(&word, MAX_WORD));
    fitted
}

fn next_quote(text: &str) -> Option<(usize, char, char)> {
    text.char_indices().find_map(|(at, c)| match c {
        '“' => Some((at, '“', '”')),
        '"' => Some((at, '"', '"')),
        _ => None,
    })
}

/// `text` cut to `max` characters, keeping its start and end around an
/// ellipsis.
pub fn middle_ellipsis(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max || max < 3 {
        return text.to_owned();
    }
    let keep = max - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let mut out: String = text.chars().take(head).collect();
    out.push('…');
    out.extend(text.chars().skip(count - tail));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_messages_are_kept() {
        let message = "Added “eastron-sdm630-registers” with 14 points.";
        assert_eq!(fit_message(message), message);
    }

    #[test]
    fn long_quoted_names_are_shortened_in_the_middle() {
        let name = "eastron-sdm630-three-phase-energy-meter-holding-registers";
        let fitted = fit_message(&format!("Added “{name}” with 14 points."));
        assert!(fitted.starts_with("Added “eastron-sdm630-t"));
        assert!(fitted.ends_with("-registers” with 14 points."));
        assert!(fitted.contains('…'));
        let inner = fitted.split('“').nth(1).unwrap().split('”').next().unwrap();
        assert_eq!(inner.chars().count(), MAX_NAME);
    }

    #[test]
    fn long_words_are_shortened_in_the_middle() {
        let path = format!("/Users/someone/{}/points.csv", "deep-folder/".repeat(6));
        let fitted = fit_message(&format!("Saved the point list to {path}."));
        let last = fitted.split(' ').next_back().unwrap();
        assert_eq!(last.chars().count(), MAX_WORD);
        assert!(last.starts_with("/Users/"));
        assert!(last.ends_with("points.csv."));
    }

    #[test]
    fn unclosed_quotes_and_multibyte_text_are_safe() {
        assert_eq!(fit_message("“open"), "“open");
        assert_eq!(middle_ellipsis("ééééé", 4), "éé…é");
    }
}
