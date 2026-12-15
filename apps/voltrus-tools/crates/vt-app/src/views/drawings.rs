//! The drawing I/O list sheet: the points a drawing gives, with the sheet and device they are
//! drawn at, and (Pro) how they compare with a connection's tags or a PLC tag table.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, Hsla, SharedString, div, px, uniform_list};
use vt_app_core::drawings::{DrawingPoint, DriftKind};
use vt_ui::Icon;
use vt_ui::components::{Button, Segment, checkbox, pill, segmented, truncated};
use vt_ui::theme::*;

use super::opcua_inventory::sheet;
use super::scan::notice;
use crate::model::drawings::{Source, Tab};
use crate::model::{AppModel, Overlay};

const ROW: f32 = 28.0;
const LIST_HEIGHT: f32 = 380.0;

/// Column widths of the points list: tag, type, address, (description), panel, sheet, device.
const POINT_COLUMNS: [f32; 6] = [150.0, 44.0, 104.0, 80.0, 150.0, 190.0];
/// Compare list: status, drawing tag, address, PLC tag, PLC address, value, (note).
const COMPARE_COLUMNS: [f32; 6] = [134.0, 130.0, 92.0, 140.0, 92.0, 64.0];

fn kind_color(kind: DriftKind, theme: &Theme) -> Hsla {
    match kind {
        DriftKind::Same => theme.success,
        DriftKind::NameDiffers | DriftKind::AddressDiffers | DriftKind::Ambiguous => theme.warning,
        DriftKind::TypeDiffers | DriftKind::OnlyInDrawing => theme.danger,
        DriftKind::OnlyInPlc => theme.info,
    }
}

fn cell(width: f32, text: impl Into<SharedString>, mono: bool, color: Hsla) -> gpui::Div {
    div()
        .w(px(width))
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .pr(SPACE_4)
        .text_color(color)
        .when(mono, |this| this.font_family(MONO))
        .child(truncated(text))
}

fn flex_cell(text: impl Into<SharedString>, color: Hsla) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .pr(SPACE_4)
        .text_color(color)
        .child(truncated(text))
}

fn header_row(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(ROW))
        .px(SPACE_6)
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_CAPTION)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg_muted)
}

fn points_list(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Some(sheet) = model.drawings.sheet.as_ref() else {
        return div().into_any_element();
    };
    let [tag, kind, address, panel, page, device] = POINT_COLUMNS;
    let header = header_row(&theme)
        .child(cell(tag, "Tag", false, theme.fg_muted))
        .child(cell(kind, "Type", false, theme.fg_muted))
        .child(cell(address, "Address", false, theme.fg_muted))
        .child(flex_cell("Description", theme.fg_muted))
        .child(cell(panel, "Panel", false, theme.fg_muted))
        .child(cell(page, "Sheet", false, theme.fg_muted))
        .child(cell(device, "Device / terminal", false, theme.fg_muted));
    let list = uniform_list(
        "drawing-points",
        sheet.result.points.len(),
        cx.processor(move |model: &mut AppModel, range: Range<usize>, _, cx| {
            let theme = vt_ui::theme::theme(cx).clone();
            let Some(sheet) = model.drawings.sheet.as_ref() else {
                return Vec::new();
            };
            range
                .filter_map(|index| {
                    let p: &DrawingPoint = sheet.result.points.get(index)?;
                    Some(
                        div()
                            .id(ElementId::NamedInteger(
                                "drawing-point".into(),
                                index as u64,
                            ))
                            .flex()
                            .w_full()
                            .items_center()
                            .h(px(ROW))
                            .px(SPACE_6)
                            .text_size(FONT_SMALL)
                            .border_b_1()
                            .border_color(theme.border.alpha(0.5))
                            .child(
                                cell(tag, p.tag.clone(), false, theme.fg)
                                    .font_weight(FontWeight::MEDIUM),
                            )
                            .child(cell(kind, p.point_type.as_str(), true, theme.fg_muted))
                            .child(cell(address, p.address.clone(), true, theme.fg))
                            .child(flex_cell(p.description.clone(), theme.fg))
                            .child(cell(panel, p.panel.clone(), false, theme.fg_muted))
                            .child(cell(page, p.reference.page.clone(), false, theme.fg_muted))
                            .child(cell(
                                device,
                                p.reference.device.clone(),
                                true,
                                theme.fg_muted,
                            ))
                            .into_any_element(),
                    )
                })
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(sheet.scroll.clone())
    .flex_1();
    div()
        .flex()
        .flex_col()
        .h(px(LIST_HEIGHT))
        .rounded(RADIUS_MD)
        .border_1()
        .border_color(theme.border)
        .child(header)
        .child(list)
        .into_any_element()
}

fn compare_targets(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let locked = model.drawing_drift_locked();
    let targets = model.drawing_compare_targets();
    let mut buttons = div().flex().flex_wrap().gap(SPACE_4);
    for (index, (connection, name)) in targets.into_iter().take(8).enumerate() {
        buttons = buttons.child(
            Button::new(
                ElementId::NamedInteger("drawing-compare-with".into(), index as u64),
                name,
            )
            .icon(Icon::Plug)
            .on_click(cx.listener(move |model, _, _, cx| {
                model.compare_drawing_with(connection, cx);
            })),
        );
    }
    buttons = buttons.child(
        Button::new("drawing-compare-file", "PLC tag table file…")
            .icon(Icon::File)
            .on_click(cx.listener(|model, _, _, cx| model.choose_drawing_tag_table(cx))),
    );
    div()
        .flex()
        .flex_col()
        .gap(SPACE_6)
        .h(px(LIST_HEIGHT))
        .child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(
                    "Compare the drawing with what the PLC has: a connection's tags (live values \
                     while it runs) or a PLC tag table exported from the engineering software \
                     (Siemens PLC tag table as XML, XLSX or CSV, or any list this sheet reads). \
                     Matched by address first, then by name.",
                ),
        )
        .when(locked && model.licensing.sells(), |this| {
            this.child(notice(
                "drawing-compare-pro",
                Icon::Lock,
                theme.warning,
                "Comparing with the PLC is part of Voltrus Tools Pro. The point list and its CSV \
                 stay free.",
                &theme,
            ))
        })
        .child(buttons)
        .into_any_element()
}

fn compare_list(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Some(sheet) = model.drawings.sheet.as_ref() else {
        return div().into_any_element();
    };
    let Some(compare) = sheet.compare.as_ref() else {
        return compare_targets(model, cx);
    };
    let rows: Rc<Vec<usize>> = Rc::new(sheet.compare_rows());
    let drift = &compare.drift;
    let chip = |kind: DriftKind| {
        let count = drift.count(kind);
        (count > 0).then(|| {
            div()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .child(pill(count.to_string(), kind_color(kind, &theme)))
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(kind.label()),
                )
        })
    };
    let source = match &compare.source {
        Source::Connection(_) if compare.from_settings => format!(
            "Compared with {}'s saved tags. Connect it to see live values.",
            compare.name
        ),
        Source::Connection(_) => format!("Compared with {}, live.", compare.name),
        Source::File(_) => format!("Compared with the tag table {}.", compare.name),
    };
    let summary = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(SPACE_6)
        .children(
            [
                DriftKind::Same,
                DriftKind::NameDiffers,
                DriftKind::AddressDiffers,
                DriftKind::TypeDiffers,
                DriftKind::OnlyInDrawing,
                DriftKind::OnlyInPlc,
                DriftKind::Ambiguous,
            ]
            .into_iter()
            .filter_map(chip),
        )
        .when(drift.not_io > 0, |this| {
            this.child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .child(format!("{} PLC tags not on I/O left out", drift.not_io)),
            )
        });
    let [status, dtag, daddr, ptag, paddr, value] = COMPARE_COLUMNS;
    let header = header_row(&theme)
        .child(cell(status, "Status", false, theme.fg_muted))
        .child(cell(dtag, "Drawing", false, theme.fg_muted))
        .child(cell(daddr, "Address", false, theme.fg_muted))
        .child(cell(ptag, "PLC tag", false, theme.fg_muted))
        .child(cell(paddr, "PLC address", false, theme.fg_muted))
        .child(cell(value, "Value", false, theme.fg_muted))
        .child(flex_cell("What differs", theme.fg_muted));
    let list_rows = rows.clone();
    let list = uniform_list(
        "drawing-compare",
        rows.len(),
        cx.processor(move |model: &mut AppModel, range: Range<usize>, _, cx| {
            let theme = vt_ui::theme::theme(cx).clone();
            let Some(sheet) = model.drawings.sheet.as_ref() else {
                return Vec::new();
            };
            let Some(compare) = sheet.compare.as_ref() else {
                return Vec::new();
            };
            range
                .filter_map(|index| {
                    let row = compare.drift.rows.get(*list_rows.get(index)?)?;
                    let point = row.drawing.and_then(|i| sheet.result.points.get(i));
                    let tag = row.plc.and_then(|i| compare.tags.get(i));
                    let live = row
                        .plc
                        .and_then(|i| model.drawing_live_value(compare, i))
                        .unwrap_or_default();
                    let color = kind_color(row.kind, &theme);
                    Some(
                        div()
                            .id(ElementId::NamedInteger(
                                "drawing-drift".into(),
                                index as u64,
                            ))
                            .flex()
                            .w_full()
                            .items_center()
                            .h(px(ROW))
                            .px(SPACE_6)
                            .text_size(FONT_SMALL)
                            .border_b_1()
                            .border_color(theme.border.alpha(0.5))
                            .child(
                                div()
                                    .w(px(status))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(SPACE_3)
                                    .child(div().size(px(8.0)).rounded_full().bg(color))
                                    .child(
                                        div()
                                            .flex_none()
                                            .whitespace_nowrap()
                                            .text_color(theme.fg)
                                            .child(row.kind.label()),
                                    ),
                            )
                            .child(
                                cell(
                                    dtag,
                                    point.map(|p| p.tag.clone()).unwrap_or_default(),
                                    false,
                                    theme.fg,
                                )
                                .font_weight(FontWeight::MEDIUM),
                            )
                            .child(cell(
                                daddr,
                                point.map(|p| p.address.clone()).unwrap_or_default(),
                                true,
                                theme.fg,
                            ))
                            .child(cell(
                                ptag,
                                tag.map(|t| t.name.clone()).unwrap_or_default(),
                                false,
                                theme.fg,
                            ))
                            .child(cell(
                                paddr,
                                tag.map(|t| t.address.clone()).unwrap_or_default(),
                                true,
                                theme.fg,
                            ))
                            .child(cell(value, live, true, theme.fg))
                            .child(flex_cell(row.note.clone(), theme.fg_muted))
                            .into_any_element(),
                    )
                })
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(sheet.scroll.clone())
    .flex_1();
    div()
        .flex()
        .flex_col()
        .gap(SPACE_5)
        .h(px(LIST_HEIGHT))
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_5)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(source),
                )
                .child(checkbox(
                    "drawing-only-differences",
                    sheet.only_differences,
                    "Differences only",
                    cx.listener(|model, _, _, cx| model.toggle_drawing_differences(cx)),
                    cx,
                ))
                .child(
                    Button::new("drawing-compare-refresh", "Compare again")
                        .icon(Icon::RefreshCw)
                        .on_click(cx.listener(|model, _, _, cx| {
                            model.refresh_drawing_compare(cx);
                        })),
                )
                .child(
                    Button::new("drawing-compare-other", "Other source").on_click(cx.listener(
                        |model, _, _, cx| {
                            if let Some(sheet) = model.drawings.sheet.as_mut() {
                                sheet.compare = None;
                            }
                            cx.notify();
                        },
                    )),
                ),
        )
        .child(summary)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .rounded(RADIUS_MD)
                .border_1()
                .border_color(theme.border)
                .child(header)
                .child(list),
        )
        .into_any_element()
}

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    if !matches!(model.overlay, Overlay::Drawings) {
        return div().into_any_element();
    }
    let Some(sheet) = model.drawings.sheet.as_ref() else {
        return div().into_any_element();
    };
    let theme = theme(cx).clone();
    let result = &sheet.result;
    let mut subtitle = format!(
        "{} · {} {}",
        result.format.label(),
        result.points.len(),
        if result.points.len() == 1 {
            "point"
        } else {
            "points"
        }
    );
    if result.spares > 0 {
        subtitle.push_str(&format!(" · {} spare or unwired left out", result.spares));
    }
    let issues = result.errors.len() + result.warnings.len();
    let locked = model.drawing_drift_locked() && model.licensing.sells();
    let tabs = segmented(
        "drawing-tabs",
        vec![
            Segment::new(
                format!("Points ({})", result.points.len()),
                sheet.tab == Tab::Points,
                cx.listener(|model, _, _, cx| model.set_drawing_tab(Tab::Points, cx)),
            )
            .icon(Icon::List),
            Segment::new(
                "Compare with PLC",
                sheet.tab == Tab::Compare,
                cx.listener(|model, _, _, cx| model.set_drawing_tab(Tab::Compare, cx)),
            )
            .icon(Icon::Columns),
        ],
        cx,
    );
    let issue_lines = sheet.show_issues.then(|| {
        div()
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .max_h(px(120.0))
            .overflow_hidden()
            .text_size(FONT_SMALL)
            .children(
                result
                    .errors
                    .iter()
                    .map(|e| (true, e))
                    .chain(result.warnings.iter().map(|w| (false, w)))
                    .take(8)
                    .map(|(error, issue)| {
                        let row = if issue.row == 0 {
                            String::new()
                        } else {
                            format!("Row {}: ", issue.row)
                        };
                        div()
                            .text_color(if error { theme.danger } else { theme.fg_muted })
                            .child(truncated(format!("{row}{}", issue.message)))
                    }),
            )
    });
    let body = div()
        .id("drawing-body")
        .flex()
        .flex_col()
        .gap(SPACE_6)
        .p(SPACE_8)
        .min_h_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_5)
                .child(tabs)
                .when(locked, |this| {
                    this.child(super::licence::pro_badge("drawing-compare-badge", cx))
                })
                .child(div().flex_1())
                .when(issues > 0, |this| {
                    this.child(
                        Button::new(
                            "drawing-issues",
                            format!("{issues} {}", if issues == 1 { "note" } else { "notes" }),
                        )
                        .icon(if result.errors.is_empty() {
                            Icon::Info
                        } else {
                            Icon::CircleAlert
                        })
                        .on_click(cx.listener(|model, _, _, cx| model.toggle_drawing_issues(cx))),
                    )
                }),
        )
        .children(issue_lines)
        .child(match sheet.tab {
            Tab::Points => points_list(model, cx),
            Tab::Compare => compare_list(model, cx),
        })
        .into_any_element();
    let add = model.drawing_points_to_add();
    let footer = div()
        .flex()
        .flex_1()
        .items_center()
        .gap(SPACE_4)
        .child(
            Button::new("drawing-open", "Open other files…")
                .icon(Icon::Folder)
                .on_click(cx.listener(|model, _, _, cx| model.choose_drawing_files(cx))),
        )
        .child(div().flex_1())
        .when_some(add, |this, (name, count)| {
            this.child(
                Button::new("drawing-add", format!("Add {count} missing to {name}"))
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.add_drawing_points_to_connection(cx);
                    })),
            )
        })
        .child(
            Button::new(
                "drawing-export",
                if sheet.tab == Tab::Compare && sheet.compare.is_some() {
                    "Export comparison CSV…"
                } else {
                    "Export CSV…"
                },
            )
            .icon(Icon::Download)
            .primary()
            .on_click(cx.listener(|model, _, _, cx| model.export_drawing_csv(cx))),
        )
        .into_any_element();
    sheet_frame(sheet.title(), subtitle, body, footer, cx)
}

fn sheet_frame(
    title: String,
    subtitle: String,
    body: AnyElement,
    footer: AnyElement,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    sheet(
        "drawing-sheet",
        Icon::Table,
        title.into(),
        subtitle.into(),
        1080.0,
        body,
        footer,
        cx,
    )
}
