//! The command palette and theme picker overlay.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, MouseButton, div, hsla, px, uniform_list};
use vt_ui::components::kbd;
use vt_ui::theme::*;

use crate::actions::PALETTE;
use crate::model::palette::{self, Command, Mode, Needs, Row};
use crate::model::{AppModel, Overlay};

/// Height of every palette line, entries and section labels alike (the list
/// is uniform).
const ROW: gpui::Pixels = px(32.0);

/// Longest hint, in characters, shown beside an entry; about what fits the
/// hint column at caption size.
const HINT_CHARS: usize = 40;

/// `text` cut at a word boundary to at most `limit` characters, with an
/// ellipsis, so a hint never ends mid-word.
fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let cut: String = text.chars().take(limit.saturating_sub(1)).collect();
    let kept = match cut.rfind(' ') {
        Some(space) if space > limit / 2 => &cut[..space],
        _ => cut.as_str(),
    };
    format!("{}…", kept.trim_end_matches([' ', ',', '·', ':']))
}

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Overlay::Palette(state) = &model.overlay else {
        return div().into_any_element();
    };
    let mode = state.mode;
    let query = state.query(cx);
    let entries = palette::entries(model, mode, &query);
    let count = entries.len();
    let row_count = palette::rows(&entries, mode, &query).len();
    let scope = match mode {
        Mode::Commands => "Commands",
        Mode::Open => "New tab",
        Mode::Themes => "Themes",
    };

    let list = uniform_list(
        "palette-entries",
        row_count,
        cx.processor(
            move |model: &mut AppModel, range: std::ops::Range<usize>, _, cx| {
                let theme = vt_ui::theme::theme(cx).clone();
                let Overlay::Palette(state) = &model.overlay else {
                    return Vec::new();
                };
                let selected = state.selected;
                let query = state.query(cx);
                let entries = palette::entries(model, mode, &query);
                let rows = palette::rows(&entries, mode, &query);
                let catalog = model.catalog.clone();
                rows[range.start.min(rows.len())..range.end.min(rows.len())]
                    .iter()
                    .enumerate()
                    .map(|(offset, row)| {
                        let row_index = range.start + offset;
                        let index = match *row {
                            Row::Header(section) => {
                                return div()
                                    .id(("palette-section", row_index))
                                    .flex()
                                    .items_end()
                                    .h(ROW)
                                    .px(SPACE_5)
                                    .pb(SPACE_2)
                                    .text_size(FONT_CAPTION)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg_dim)
                                    .child(section.label())
                                    .into_any_element();
                            }
                            Row::Entry(index) => index,
                        };
                        let entry = &entries[index];
                        let active = index == selected;
                        let swatch = match &entry.command {
                            Command::Theme(name) => catalog.get(name),
                            _ => None,
                        };
                        div()
                            .id(("palette-entry", index))
                            .relative()
                            .flex()
                            .items_center()
                            .gap(SPACE_5)
                            .h(ROW)
                            .w_full()
                            .px(SPACE_5)
                            .rounded(RADIUS_MD)
                            .cursor_pointer()
                            .when(active, |this| {
                                this.bg(theme.hover).child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(8.0))
                                        .bottom(px(8.0))
                                        .w(px(2.0))
                                        .rounded(px(1.0))
                                        .bg(theme.accent),
                                )
                            })
                            .when(!active, |this| {
                                this.hover(|style| style.bg(theme.hover.opacity(0.5)))
                            })
                            .on_click(cx.listener(move |model, _, window, cx| {
                                model.run_palette_entry(index, window, cx);
                            }))
                            .map(|this| match swatch {
                                Some(preview) => {
                                    this.child(
                                        div()
                                            .flex()
                                            .flex_none()
                                            .size(px(18.0))
                                            .rounded(RADIUS_SM)
                                            .overflow_hidden()
                                            .border_1()
                                            .border_color(theme.border_strong)
                                            .bg(preview.bg)
                                            .items_end()
                                            .children(
                                                preview.series.iter().take(4).map(|color| {
                                                    div().flex_1().h(px(6.0)).bg(*color)
                                                }),
                                            ),
                                    )
                                }
                                None => this.child(vt_ui::icon(
                                    entry.icon,
                                    ICON_MD,
                                    if active { theme.accent } else { theme.fg_dim },
                                )),
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(if active { theme.fg } else { theme.fg_muted })
                                    .when(active, |this| this.font_weight(FontWeight::MEDIUM))
                                    .child(entry.title.clone()),
                            )
                            .when(
                                match entry.command.needs() {
                                    Some(Needs::Session(protocol, role)) => {
                                        super::licence::badge_protocol(model, protocol, role)
                                    }
                                    Some(Needs::Demo) => super::licence::badge_demo(model),
                                    Some(Needs::Scan) => super::licence::badge_scan(model),
                                    None => false,
                                },
                                |this| {
                                    this.child(super::licence::pro_badge(
                                        ElementId::NamedInteger("palette-pro".into(), index as u64),
                                        cx,
                                    ))
                                },
                            )
                            // What AI register mapping needs here: Pro, a sign-in, a renewal.
                            .when(entry.command == Command::FindRegisterMap, |this| {
                                this.children(super::register_map::access_note(
                                    "palette-ai",
                                    model.ai_access(),
                                    cx,
                                ))
                            })
                            .when(!entry.detail.is_empty(), |this| {
                                this.child(
                                    div()
                                        .flex_shrink()
                                        .min_w_0()
                                        .max_w(px(220.0))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .text_size(FONT_CAPTION)
                                        .text_color(theme.fg_dim.opacity(if active {
                                            1.0
                                        } else {
                                            0.75
                                        }))
                                        .child(shorten(&entry.detail, HINT_CHARS)),
                                )
                            })
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            },
        ),
    )
    .track_scroll(state.scroll.clone())
    .px(SPACE_3)
    .size_full();

    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .justify_center()
        .pt(px(96.0))
        .pb(SPACE_8)
        .bg(hsla(0.0, 0.0, 0.0, if theme.dark { 0.45 } else { 0.2 }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, _, window, cx| model.close_overlay(window, cx)),
        )
        .child(
            div()
                .id("palette")
                .key_context(PALETTE)
                .flex()
                .flex_col()
                .w(px(600.0))
                .h(px(470.0))
                // A short window shortens the list rather than cut it off.
                .max_h_full()
                .rounded(RADIUS_XL)
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow(theme.shadow(Elevation::Modal))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_5)
                        .h(px(52.0))
                        .px(SPACE_7)
                        .border_b_1()
                        .border_color(theme.border.alpha(0.6))
                        .child(vt_ui::icon(vt_ui::Icon::Search, ICON_LG, theme.fg_dim))
                        .child(div().flex_1().min_w_0().child(state.input.clone()))
                        .child(
                            div()
                                .flex_none()
                                .px(SPACE_3)
                                .py(px(1.0))
                                .rounded(RADIUS_SM)
                                .bg(theme.hover)
                                .text_size(FONT_CAPTION)
                                .text_color(theme.fg_dim)
                                .child(scope),
                        ),
                )
                .child(div().flex_1().min_h_0().py(SPACE_2).map(|this| {
                    if count == 0 && !query.trim().is_empty() {
                        this.child(
                            div()
                                .id("palette-no-results")
                                .flex()
                                .items_center()
                                .h(ROW)
                                .px(SPACE_8)
                                .text_color(theme.fg_dim)
                                .child(format!("No results for “{}”", query.trim())),
                        )
                    } else {
                        this.child(list)
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_6)
                        .px(SPACE_6)
                        .h(px(30.0))
                        .border_t_1()
                        .border_color(theme.border.alpha(0.6))
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_dim.opacity(0.8))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_2)
                                .child(kbd("↑↓", cx))
                                .child("Move"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_2)
                                .child(kbd("↵", cx))
                                .child(if mode == Mode::Themes {
                                    "Use theme"
                                } else {
                                    "Run"
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACE_2)
                                .child(kbd("esc", cx))
                                .child("Close"),
                        )
                        .child(div().flex_1())
                        .child(match count {
                            1 => "1 result".to_owned(),
                            count => format!("{count} results"),
                        }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::shorten;

    #[test]
    fn hints_are_cut_between_words() {
        assert_eq!(shorten("Connection settings", 40), "Connection settings");
        let long = "Subscribe to a broker's topics and publish to it";
        let short = shorten(long, 40);
        assert!(short.chars().count() <= 40, "{short}");
        assert_eq!(short, "Subscribe to a broker's topics and…");
    }
}
