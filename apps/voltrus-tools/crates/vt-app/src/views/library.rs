//! The register library panel inside the Modbus editor: search, preview a
//! map with its source and checked status, then add it.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, SharedString, div, px};
use vt_app_core::library::{DeviceMap, IndexEntry, MapRegister, Status};
use vt_ui::Icon;
use vt_ui::components::{Button, checkbox, field, pill};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::library::{LibraryPanel, Target};

pub const TITLE: &str = "Register library";
pub const SUBTITLE: &str = "Modbus maps from voltrus.id/registers, each read against the \
     manufacturer's manual. Preview a map, then add it: nothing is kept until you save.";

fn status_pill(status: Status, cx: &Context<AppModel>) -> AnyElement {
    let theme = theme(cx);
    let color = match status {
        Status::Checked => theme.success,
        Status::Community => theme.warning,
        Status::Simulator => theme.info,
    };
    pill(status.label().to_uppercase(), color).into_any_element()
}

fn callout(
    glyph: Icon,
    color: gpui::Hsla,
    text: impl Into<SharedString>,
    cx: &Context<AppModel>,
) -> gpui::Div {
    let theme = theme(cx);
    div()
        .flex()
        .items_start()
        .gap(SPACE_4)
        .px(SPACE_6)
        .py(SPACE_4)
        .rounded(RADIUS_MD)
        .bg(color.alpha(0.08))
        .border_1()
        .border_color(color.alpha(0.25))
        .text_size(FONT_SMALL)
        .text_color(theme.fg)
        .child(vt_ui::icon(glyph, ICON_MD, color))
        .child(div().flex_1().min_w_0().child(text.into()))
}

/// Community: what the library does and what adding needs.
fn lock_note(cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    callout(
        Icon::Lock,
        theme.warning,
        "Searching and previewing is free; adding a map needs an active Pro subscription or the trial.",
        cx,
    )
    .child(
        // The subscribe page; store builds open the Pro sheet instead.
        Button::new("library-see-plans", "See plans")
            .ghost()
            .on_click(cx.listener(|model, _, _, cx| model.see_plans(cx))),
    )
    .into_any_element()
}

fn result_row(index: usize, entry: &IndexEntry, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let id = entry.id.clone();
    let detail = match &entry.series {
        Some(series) if !series.is_empty() => format!("{series} · {}", entry.protocol),
        _ => entry.protocol.clone(),
    };
    div()
        .id(ElementId::NamedInteger(
            "library-result".into(),
            index as u64,
        ))
        // Interaction tests find the row by this (a no-op outside them).
        .debug_selector(move || format!("library-result-{index}"))
        .flex()
        .items_center()
        .gap(SPACE_5)
        .px(SPACE_5)
        .py(SPACE_4)
        .border_b_1()
        .border_color(theme.border)
        .cursor_pointer()
        .hover(|style| style.bg(theme.hover))
        .on_click(cx.listener(move |model, _, _, cx| model.library_select(&id, cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .flex()
                        .gap(SPACE_3)
                        .text_size(FONT_BODY)
                        .child(
                            div()
                                .text_color(theme.fg_muted)
                                .child(entry.manufacturer.clone()),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .child(entry.model.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_dim)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(detail),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(format!("{} registers", entry.registers)),
        )
        .child(div().flex_none().child(status_pill(entry.status, cx)))
        .child(vt_ui::icon(Icon::ChevronRight, ICON_SM, theme.fg_dim))
        .into_any_element()
}

fn results(model: &AppModel, panel: &LibraryPanel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let library = model.library_view();
    let query = panel.query(cx);
    let hits = library.search(&query);
    let count = hits.len();
    let rows = hits
        .into_iter()
        .enumerate()
        .map(|(index, entry)| result_row(index, entry, cx))
        .collect::<Vec<_>>();
    div()
        .flex()
        .flex_col()
        .gap(SPACE_5)
        .child(field("Device", panel.search.clone(), cx))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(if query.trim().is_empty() {
                    format!("{} maps", library.index.devices.len())
                } else {
                    format!("{count} of {} maps match", library.index.devices.len())
                })
                .when(model.library.refreshing, |this| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACE_2)
                            .child(vt_ui::icon(Icon::RefreshCw, ICON_SM, theme.fg_dim))
                            .child("Checking voltrus.id for new maps…"),
                    )
                }),
        )
        .child(if count == 0 {
            callout(
                Icon::Info,
                theme.info,
                "No map for that device yet. Try the manufacturer alone, or paste its register \
                 table with Find register map, or import a point list.",
                cx,
            )
            .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .rounded(RADIUS_LG)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .children(rows)
                .into_any_element()
        })
        .into_any_element()
}

/// "×0.1 −40 V", "×0.01 Hz", "V" or "".
fn scale_unit(register: &MapRegister) -> String {
    match register.area() {
        Some(area) => vt_app_core::forms::scale_label(
            area,
            register.scale,
            register.offset,
            register.unit.as_deref().unwrap_or_default(),
        ),
        None => String::new(),
    }
}

const ADDRESS: f32 = 104.0;
const TYPE: f32 = 76.0;
const SCALE: f32 = 92.0;

fn register_row(
    index: usize,
    register: &MapRegister,
    chosen: bool,
    printed_differs: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let readable = register.readable();
    let area = register.area();
    let type_text = match (area, register.tools_type()) {
        (Some(area), _) if area.is_bit() => "Bool".to_owned(),
        (_, Some(data_type)) => data_type.name().to_owned(),
        _ => register.data_type.clone(),
    };
    div()
        .flex()
        .items_start()
        .gap(SPACE_5)
        .py(SPACE_3)
        .px(SPACE_5)
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .when(!readable, |this| this.opacity(0.55))
        .child(div().pt(px(1.0)).child(if readable {
            checkbox(
                ElementId::NamedInteger("library-choose".into(), index as u64),
                chosen,
                "",
                cx.listener(move |model, _, _, cx| model.library_choose(Some(index), cx)),
                cx,
            )
            .into_any_element()
        } else {
            div().w(px(16.0)).into_any_element()
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .font_family(MONO)
                        .text_color(theme.fg)
                        .child(register.name.clone()),
                )
                .when(!register.description.is_empty(), |this| {
                    this.child(
                        div()
                            .text_color(theme.fg_muted)
                            .child(register.description.clone()),
                    )
                })
                .when(!readable, |this| {
                    this.child(
                        div()
                            .text_size(FONT_CAPTION)
                            .text_color(theme.fg_dim)
                            .child("Voltrus Tools can't read this type yet: left out"),
                    )
                }),
        )
        .child(
            div()
                .w(px(ADDRESS))
                .flex_none()
                .flex()
                .flex_col()
                .font_family(MONO)
                .child(match area {
                    Some(area) => format!("{} {}", area.short(), register.address),
                    None => register.address.to_string(),
                })
                .when(printed_differs, |this| {
                    this.child(
                        div()
                            .text_size(FONT_CAPTION)
                            .text_color(theme.fg_dim)
                            .child(format!("manual {}", register.printed)),
                    )
                }),
        )
        .child(div().w(px(TYPE)).flex_none().child(type_text))
        .child(
            div()
                .w(px(SCALE))
                .flex_none()
                .text_color(theme.fg_muted)
                .child(scale_unit(register)),
        )
        .into_any_element()
}

fn fact(label: &'static str, value: impl Into<SharedString>, cx: &Context<AppModel>) -> gpui::Div {
    let theme = theme(cx);
    div()
        .flex()
        .gap(SPACE_4)
        .text_size(FONT_SMALL)
        .child(
            div()
                .w(px(104.0))
                .flex_none()
                .text_color(theme.fg_dim)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme.fg)
                .child(value.into()),
        )
}

fn link(id: &'static str, text: String, url: String, cx: &Context<AppModel>) -> AnyElement {
    let theme = theme(cx);
    div()
        .id(id)
        .text_color(theme.accent)
        .cursor_pointer()
        .child(text)
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element()
}

fn preview(map: &DeviceMap, panel: &LibraryPanel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let all = panel
        .chosen
        .iter()
        .zip(&map.registers)
        .filter(|(_, r)| r.readable())
        .all(|(c, _)| *c);
    let rows = map
        .registers
        .iter()
        .enumerate()
        .map(|(index, register)| {
            register_row(
                index,
                register,
                panel.chosen.get(index).copied().unwrap_or(false),
                register.printed != register.address,
                cx,
            )
        })
        .collect::<Vec<_>>();
    let heading = |width: Option<f32>, text: &'static str| {
        div()
            .whitespace_nowrap()
            .map(|this| match width {
                Some(width) => this.w(px(width)).flex_none(),
                None => this.flex_1().min_w_0(),
            })
            .child(text)
    };
    let order = map.word_order();
    let source = &map.source;
    let source_text = match &source.pages {
        Some(pages) => format!("{} ({pages})", source.document),
        None => source.document.clone(),
    };
    div()
        .flex()
        .flex_col()
        .gap(SPACE_6)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_4)
                        .child(
                            div()
                                .text_size(FONT_TITLE)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(map.title()),
                        )
                        .child(status_pill(map.status, cx)),
                )
                .when(!map.summary.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(map.summary.clone()),
                    )
                })
                .child(
                    div()
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_dim)
                        .child(map.status.meaning()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .p(SPACE_6)
                .rounded(RADIUS_LG)
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(fact("Connection", map.connection_line(), cx))
                .when_some(map.defaults.clone(), |this, defaults| {
                    this.child(fact("Manual says", defaults, cx))
                })
                .child(fact(
                    "Word order",
                    match order {
                        Some(order) => format!(
                            "{}{}",
                            order.name(),
                            map.word_order_note
                                .as_deref()
                                .map(|note| format!(". {note}"))
                                .unwrap_or_default()
                        ),
                        None => "Not stated in the manual: AB CD is set. Check a 32-bit value \
                                 with Decode in all orders in the inspector."
                            .to_owned(),
                    },
                    cx,
                ))
                .child(fact("Addresses", map.addressing.note.clone(), cx))
                .child(fact(
                    match map.status {
                        Status::Simulator => "Source",
                        _ => "Checked against",
                    },
                    source_text,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(SPACE_5)
                        .pl(px(104.0 + 8.0))
                        .text_size(FONT_SMALL)
                        .child(link(
                            "library-source",
                            "Manufacturer's document".to_owned(),
                            source.url.clone(),
                            cx,
                        ))
                        .child(link(
                            "library-page",
                            "Map on voltrus.id".to_owned(),
                            map.page.clone(),
                            cx,
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(RADIUS_LG)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_5)
                        .h(px(30.0))
                        .px(SPACE_5)
                        .bg(theme.surface)
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(FONT_CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_dim)
                        .child(checkbox(
                            "library-choose-all",
                            all,
                            "",
                            cx.listener(|model, _, _, cx| model.library_choose(None, cx)),
                            cx,
                        ))
                        .child(heading(None, "REGISTER"))
                        .child(heading(Some(ADDRESS), "ADDRESS"))
                        .child(heading(Some(TYPE), "TYPE"))
                        .child(heading(Some(SCALE), "SCALE, UNIT")),
                )
                .children(rows),
        )
        .when(map.skipped() > 0, |this| {
            this.child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(format!(
                        "{} {} Voltrus Tools can't read yet (text strings) {} left out.",
                        map.skipped(),
                        if map.skipped() == 1 {
                            "register"
                        } else {
                            "registers"
                        },
                        if map.skipped() == 1 { "is" } else { "are" },
                    )),
            )
        })
        .into_any_element()
}

/// The panel's body, in place of the Modbus form.
pub fn body(model: &AppModel, panel: &LibraryPanel, cx: &mut Context<AppModel>) -> AnyElement {
    let allowed = model.library_allowed();
    let map = panel
        .selected
        .as_deref()
        .and_then(|id| model.library_view().map(id));
    div()
        .flex()
        .flex_col()
        .gap(SPACE_6)
        .when(!allowed, |this| this.child(lock_note(cx)))
        .child(match map {
            Some(map) => preview(map, panel, cx),
            None => results(model, panel, cx),
        })
        .into_any_element()
}

/// The panel's buttons: back, then add.
pub fn footer(model: &AppModel, panel: &LibraryPanel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let allowed = model.library_allowed();
    let map = panel
        .selected
        .as_deref()
        .and_then(|id| model.library_view().map(id));
    let bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_4)
        .px(SPACE_8)
        .py(SPACE_6)
        .border_t_1()
        .border_color(theme.border);
    let Some(map) = map else {
        return bar
            .child(
                Button::new("library-back", "Back")
                    .ghost()
                    .icon(Icon::ChevronLeft)
                    .on_click(
                        cx.listener(|model, _, window, cx| {
                            model.close_register_library(window, cx)
                        }),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .child("Choose a device to preview its map"),
            )
            .into_any_element();
    };
    let points = panel.chosen_count(map);
    let points_label = if points == 1 {
        "1 point".to_owned()
    } else {
        format!("{points} points")
    };
    let as_connection = Button::new(
        "library-add-connection",
        match panel.target {
            Target::NewConnection => format!("Add as connection ({points_label})"),
            Target::ThisConnection => "Add as new connection".to_owned(),
        },
    )
    .icon(Icon::Plus)
    .disabled(points == 0)
    .on_click(cx.listener(|model, _, window, cx| model.add_library_as_connection(window, cx)));
    bar.child(
        Button::new("library-back", "Back")
            .ghost()
            .icon(Icon::ChevronLeft)
            .on_click(
                cx.listener(|model, _, window, cx| model.library_back_to_results(window, cx)),
            ),
    )
    .child(div().flex_1())
    .when(!allowed, |this| {
        this.child(super::licence::pro_badge("library-footer-pro", cx))
    })
    .map(|this| match panel.target {
        Target::NewConnection => this.child(as_connection.primary()),
        Target::ThisConnection => this.child(as_connection).child(
            Button::new("library-add-points", format!("Add {points_label}"))
                .primary()
                .icon(Icon::Plus)
                .disabled(points == 0)
                .on_click(cx.listener(|model, _, window, cx| model.add_library_points(window, cx))),
        ),
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_and_unit_read_like_the_editor() {
        let library = vt_app_core::library::Library::bundled();
        let map = library.map("eastron/sdm630").unwrap();
        assert_eq!(scale_unit(&map.registers[0]), "V");
    }
}
