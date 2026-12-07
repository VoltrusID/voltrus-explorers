//! The review sheet: one row per proposed item (a new connection, a point,
//! a device summary), with its confidence, where it came from, and a tick.
//! Nothing is saved until Apply.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, Hsla, MouseButton, SharedString, div, px};
use vt_assist::proposal::{Change, Confidence, Item, PointDraft, Proposal};
use vt_assist::{DocKind, apply};
use vt_ui::Icon;
use vt_ui::components::{Button, checkbox, pill};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::assistant::Review;

/// Three dots, filled for the confidence; the word as a tooltip would be.
pub fn confidence_dots(confidence: Confidence, theme: &Theme) -> impl IntoElement {
    let color = match confidence {
        Confidence::High => theme.success,
        Confidence::Medium => theme.warning,
        Confidence::Low => theme.danger,
    };
    div()
        .flex()
        .flex_none()
        .gap(px(2.0))
        .children((0..3).map(move |index| {
            div()
                .size(px(6.0))
                .rounded_full()
                .when(index < confidence.dots(), |this| this.bg(color))
                .when(index >= confidence.dots(), |this| {
                    this.border_1().border_color(theme.border_strong)
                })
        }))
}

fn protocol_name(proposal: &Proposal) -> &'static str {
    match proposal.sources.first().map(|source| source.kind) {
        Some(kind) => kind.name(),
        None => DocKind::Unknown.name(),
    }
}

fn column(width: f32) -> gpui::Div {
    div().flex_none().w(px(width)).min_w_0().overflow_hidden()
}

fn row_shell(id: ElementId, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_start()
        .gap(SPACE_5)
        .px(SPACE_7)
        .py(SPACE_3)
        .border_b_1()
        .border_color(theme.border)
}

fn citation_line(item: &Item, proposal: &Proposal, theme: &Theme) -> Option<AnyElement> {
    let citation = item.citations.first()?;
    let file = proposal
        .sources
        .get(citation.doc)
        .map(|source| source.name.as_str())
        .unwrap_or_default();
    let text: SharedString = if proposal.sources.len() > 1 {
        format!("{file} {}: {}", citation.at, citation.quote).into()
    } else {
        format!("{}: {}", citation.at, citation.quote).into()
    };
    Some(
        div()
            .text_size(FONT_CAPTION)
            .font_family(MONO)
            .text_color(theme.fg_dim)
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(text)
            .into_any_element(),
    )
}

fn note_line(text: String, color: Hsla) -> AnyElement {
    div()
        .text_size(FONT_CAPTION)
        .text_color(color)
        .child(text)
        .into_any_element()
}

fn point_row(
    item: &Item,
    point: &PointDraft,
    proposal: &Proposal,
    review: &Review,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let id = item.id;
    let selected = item.is_selected();
    let editing = review
        .editing
        .as_ref()
        .filter(|(editing, _, _)| *editing == id)
        .map(|(_, input, _)| input.clone());
    let name: AnyElement = match editing {
        Some(input) => div().w_full().child(input).into_any_element(),
        None => div()
            .id(ElementId::NamedInteger(
                "review-name".into(),
                u64::from(id.0),
            ))
            .flex()
            .items_center()
            .gap(SPACE_3)
            .cursor_text()
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(point.name()),
            )
            .when(item.decision == vt_assist::Decision::Edited, |this| {
                this.child(pill("edited", theme.info))
            })
            .on_click(cx.listener(move |model, _, window, cx| {
                model.edit_review_item(id, window, cx);
            }))
            .into_any_element(),
    };
    let mut notes = Vec::new();
    if let Some(why) = &item.unsupported {
        notes.push(note_line(why.clone(), theme.warning));
    }
    if let Some(note) = &item.note {
        notes.push(note_line(note.clone(), theme.fg_muted));
    }
    row_shell(
        ElementId::NamedInteger("review-row".into(), u64::from(id.0)),
        &theme,
    )
    .when(!selected, |this| this.opacity(0.7))
    .child(div().pt(px(2.0)).child(checkbox(
        ElementId::NamedInteger("review-tick".into(), u64::from(id.0)),
        selected,
        "",
        cx.listener(move |model, _, _, cx| model.toggle_review_item(id, cx)),
        cx,
    )))
    .child(
        column(150.0)
            .flex()
            .flex_col()
            .font_family(MONO)
            .text_size(FONT_SMALL)
            .whitespace_nowrap()
            .child(point.address())
            .children(printed_address(point).map(|printed| {
                div()
                    .text_size(FONT_CAPTION)
                    .text_color(theme.fg_dim)
                    .child(format!("printed {printed}"))
            })),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(1.0))
            .child(name)
            .children(citation_line(item, proposal, &theme))
            .children(notes),
    )
    .child(
        column(70.0)
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(point.data_type().unwrap_or_default()),
    )
    .child(
        column(44.0)
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(point.unit().to_owned()),
    )
    .child(
        div()
            .pt(px(4.0))
            .child(confidence_dots(item.confidence, &theme)),
    )
    .into_any_element()
}

/// The address as the document prints it, when it differs from the Modbus
/// address Tools will read.
fn printed_address(point: &PointDraft) -> Option<String> {
    match point {
        PointDraft::Modbus {
            block,
            documented_address: Some(printed),
            ..
        } if printed.trim() != block.start.to_string() => Some(printed.trim().to_owned()),
        _ => None,
    }
}

/// "Addresses in this document start at 0 | 1", when the document leaves it
/// open, and how much of its table was read.
fn numbering_bar(proposal: &Proposal, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let theme = theme(cx).clone();
    let coverage = proposal.coverage.as_ref();
    if proposal.address_base.is_none() && coverage.is_none() {
        return None;
    }
    let base = proposal.address_base;
    let choice = |value: u16, cx: &mut Context<AppModel>| {
        let button = Button::new(
            ElementId::NamedInteger("review-base".into(), u64::from(value)),
            if value == 0 {
                "0 (as printed)"
            } else {
                "1 (subtract 1)"
            },
        )
        .compact()
        .on_click(cx.listener(move |model, _, _, cx| model.set_review_base(value, cx)));
        if base == Some(value) {
            button.primary()
        } else {
            button.ghost()
        }
    };
    Some(
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(SPACE_5)
            .px(SPACE_7)
            .py(SPACE_4)
            .border_b_1()
            .border_color(theme.border)
            .text_size(FONT_SMALL)
            .when(base.is_some(), |this| {
                this.child(
                    div()
                        .text_color(theme.fg_muted)
                        .child("Addresses in this document start at"),
                )
                .child(choice(0, cx))
                .child(choice(1, cx))
            })
            .child(div().flex_1())
            .children(coverage.map(|coverage| {
                let text = if coverage.unread.is_empty() {
                    format!("{} of {} rows read", coverage.read, coverage.rows)
                } else {
                    let rows: Vec<String> =
                        coverage.unread.iter().take(8).map(u32::to_string).collect();
                    format!(
                        "{} of {} rows read · not read: row {}{}",
                        coverage.read,
                        coverage.rows,
                        rows.join(", "),
                        if coverage.unread.len() > 8 { "…" } else { "" }
                    )
                };
                div().text_color(theme.fg_muted).child(text)
            }))
            .into_any_element(),
    )
}

fn connection_row(
    item: &Item,
    proposal: &Proposal,
    review: &Review,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let Change::NewConnection {
        spec,
        document_host,
        ..
    } = &item.change
    else {
        return div().into_any_element();
    };
    let id = item.id;
    let name = review
        .names
        .iter()
        .find(|(item, _)| *item == id)
        .map(|(_, input)| input.clone());
    let address = review
        .addresses
        .iter()
        .find(|(item, _)| *item == id)
        .map(|(_, input)| input.clone());
    let label = apply::address_field(spec).map(|(label, _)| label);
    let protocol = spec.protocol();
    row_shell(
        ElementId::NamedInteger("review-row".into(), u64::from(id.0)),
        &theme,
    )
    .bg(theme.surface)
    .child(div().pt(px(6.0)).child(checkbox(
        ElementId::NamedInteger("review-tick".into(), u64::from(id.0)),
        item.is_selected(),
        "",
        cx.listener(move |model, _, _, cx| model.toggle_review_item(id, cx)),
        cx,
    )))
    .child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(SPACE_3)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .child(vt_ui::icon(
                        super::protocol_icon(protocol),
                        ICON_MD,
                        theme.accent,
                    ))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("New {} client", protocol.name())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(SPACE_5)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACE_2)
                            .w(px(220.0))
                            .child(caption("Name", &theme))
                            .children(name),
                    )
                    .when_some(address.zip(label), |this, (input, label)| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACE_2)
                                .flex_1()
                                .min_w_0()
                                .child(caption(label, &theme))
                                .child(input)
                                .when(document_host.is_some(), |this| {
                                    this.child(note_line(
                                        "From the document: check it".into(),
                                        theme.warning,
                                    ))
                                }),
                        )
                    }),
            )
            .children(citation_line(item, proposal, &theme))
            .children(
                item.note
                    .clone()
                    .map(|note| note_line(note, theme.fg_muted)),
            ),
    )
    .child(
        div()
            .pt(px(6.0))
            .child(confidence_dots(item.confidence, &theme)),
    )
    .into_any_element()
}

fn caption(text: &'static str, theme: &Theme) -> impl IntoElement {
    div()
        .text_size(FONT_CAPTION)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg_muted)
        .child(text)
}

fn summary_row(item: &Item, proposal: &Proposal, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let Change::DeviceSummary(summary) = &item.change else {
        return div().into_any_element();
    };
    row_shell(
        ElementId::NamedInteger("review-row".into(), u64::from(item.id.0)),
        &theme,
    )
    .child(
        div()
            .pt(px(2.0))
            .child(vt_ui::icon(Icon::Info, ICON_MD, theme.info)),
    )
    .child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(SPACE_3)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(summary.title.clone()),
                    )
                    .child(pill("Read only", theme.fg_muted)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(SPACE_8)
                    .gap_y(SPACE_2)
                    .children(summary.facts.iter().map(|(label, value)| {
                        div()
                            .flex()
                            .gap(SPACE_3)
                            .text_size(FONT_SMALL)
                            .child(div().text_color(theme.fg_muted).child(label.clone()))
                            .child(div().child(value.clone()))
                    })),
            )
            .children(summary.lines.iter().map(|line| {
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(format!("• {line}"))
            }))
            .children(citation_line(item, proposal, &theme)),
    )
    .into_any_element()
}

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let (Some(review), Some(proposal)) =
        (model.assistant.review.as_ref(), model.assistant.reviewed())
    else {
        return div().into_any_element();
    };
    let theme = theme(cx).clone();
    let source = proposal
        .sources
        .first()
        .map(|source| source.name.clone())
        .unwrap_or_default();
    let tally = proposal.tally();
    let points = apply::point_count(proposal);
    let connections = apply::connections(proposal).len();
    let selectable = proposal
        .items()
        .filter(|item| item.change.applies() && item.unsupported.is_none())
        .count();
    let all = selectable > 0 && tally.selected == selectable;
    let read_only = selectable == 0;

    let mut rows: Vec<AnyElement> = Vec::new();
    for group in &proposal.groups {
        rows.push(
            div()
                .px(SPACE_7)
                .pt(SPACE_6)
                .pb(SPACE_3)
                .flex()
                .items_center()
                .gap(SPACE_4)
                .text_size(FONT_SMALL)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted)
                .child(group.title.to_uppercase())
                .into_any_element(),
        );
        for item in &group.items {
            rows.push(match &item.change {
                Change::NewConnection { .. } => connection_row(item, proposal, review, cx),
                Change::Point { point, .. } => point_row(item, point, proposal, review, cx),
                Change::DeviceSummary(_) => summary_row(item, proposal, cx),
                Change::NewSimulator { name, .. } => row_shell(
                    ElementId::NamedInteger("review-row".into(), u64::from(item.id.0)),
                    &theme,
                )
                .child(format!("Simulator {name}"))
                .into_any_element(),
            });
        }
    }

    let apply_label: SharedString = match (connections, points) {
        (0, _) => "Apply".into(),
        (1, 0) => "Add connection".into(),
        (1, 1) => "Add connection with 1 point".into(),
        (1, n) => format!("Add connection with {n} points").into(),
        (c, n) => format!("Add {c} connections with {n} points").into(),
    };
    let tally_text = format!(
        "{} high · {} medium · {} low{}",
        tally.high,
        tally.medium,
        tally.low,
        if tally.unsupported > 0 {
            format!(" · {} Tools can't read", tally.unsupported)
        } else {
            String::new()
        }
    );
    let orphaned = proposal.orphaned();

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
            if theme.dark { 0.5 } else { 0.25 },
        ))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id("review-sheet")
                .flex()
                .flex_col()
                .w(px(860.0))
                .max_w_full()
                .h_full()
                .max_h(px(760.0))
                .rounded(RADIUS_XL)
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow(theme.shadow(Elevation::Modal))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(SPACE_5)
                        .px(SPACE_7)
                        .pt(SPACE_7)
                        .pb(SPACE_5)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(vt_ui::icon(Icon::File, ICON_LG, theme.accent))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(SPACE_2)
                                .child(
                                    div()
                                        .text_size(FONT_TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(format!("Review {source}")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(SPACE_4)
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_muted)
                                        .child(protocol_name(proposal))
                                        .child("·")
                                        .child(match &proposal.origin {
                                            vt_assist::ProposalOrigin::Parser => {
                                                "Read on this computer, no AI"
                                            }
                                            vt_assist::ProposalOrigin::Model { call }
                                                if call == "assist_map_columns" =>
                                            {
                                                "Columns mapped with AI, every row read here"
                                            }
                                            _ => "Read with AI, checked against the pages here",
                                        })
                                        .child("·")
                                        .child(tally_text),
                                ),
                        )
                        .child(
                            Button::new("review-close", "")
                                .icon(Icon::CircleX)
                                .ghost()
                                .compact()
                                .tooltip("Close (Esc)")
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.close_review(window, cx);
                                })),
                        ),
                )
                .when(!proposal.notes.is_empty(), |this| {
                    this.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACE_2)
                            .px(SPACE_7)
                            .py(SPACE_4)
                            .bg(theme.info.alpha(0.06))
                            .border_b_1()
                            .border_color(theme.border)
                            .children(proposal.notes.iter().map(|note| {
                                div()
                                    .text_size(FONT_SMALL)
                                    .text_color(theme.fg_muted)
                                    .child(note.clone())
                            })),
                    )
                })
                .children(numbering_bar(proposal, cx))
                .when(!read_only, |this| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACE_5)
                            .px(SPACE_7)
                            .py(SPACE_3)
                            .border_b_1()
                            .border_color(theme.border)
                            .text_size(FONT_CAPTION)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_dim)
                            .child(checkbox(
                                "review-all",
                                all,
                                "",
                                cx.listener(|model, _, _, cx| model.toggle_review_all(cx)),
                                cx,
                            ))
                            .child(column(150.0).child("ADDRESS"))
                            .child(
                                div()
                                    .flex_1()
                                    .child("NAME AND SOURCE (click a name to rename)"),
                            )
                            .child(column(70.0).child("TYPE"))
                            .child(column(44.0).child("UNIT"))
                            .child(column(26.0).child("")),
                    )
                })
                .child(
                    div()
                        .id("review-rows")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(rows),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_5)
                        .px(SPACE_7)
                        .py(SPACE_5)
                        .border_t_1()
                        .border_color(theme.border)
                        .child(div().flex_1().min_w_0().text_size(FONT_SMALL).map(|this| {
                            match (&review.error, orphaned) {
                                (Some(error), _) => {
                                    this.text_color(theme.danger).child(error.clone())
                                }
                                (None, n) if n > 0 => this.text_color(theme.warning).child(
                                    format!("{n} points left out: their connection isn't selected"),
                                ),
                                (None, _) if read_only => this.text_color(theme.fg_muted).child(
                                    "Nothing here to add: this file describes the device only.",
                                ),
                                (None, _) => this.text_color(theme.fg_muted).child(
                                    "Nothing is saved until you add it, and nothing connects.",
                                ),
                            }
                        }))
                        .child(
                            Button::new(
                                "review-dismiss",
                                if read_only { "Close" } else { "Discard" },
                            )
                            .ghost()
                            .on_click(cx.listener(
                                move |model, _, window, cx| {
                                    if let Some(id) =
                                        model.assistant.review.as_ref().map(|r| r.proposal)
                                    {
                                        model.dismiss_proposal(id, window, cx);
                                    }
                                },
                            )),
                        )
                        .when(!read_only, |this| {
                            this.child(
                                Button::new("review-apply", apply_label)
                                    .primary()
                                    .disabled(connections == 0)
                                    .on_click(cx.listener(|model, _, window, cx| {
                                        model.apply_review(window, cx);
                                    })),
                            )
                        }),
                ),
        )
        .into_any_element()
}
