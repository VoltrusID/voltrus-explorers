//! The AI register-map panel inside the Modbus editor, and the "Find
//! register map…" button that opens it.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, SharedString, div, px};
use vt_store::ai::{AiBlock, Confidence, RegisterMap};
use vt_ui::Icon;
use vt_ui::components::{Button, checkbox, field, pill, section_label};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::register_map::{AiAccess, Lookup, RegisterMapPanel, common_word_order};

pub const TITLE: &str = "Find register map";
pub const SUBTITLE: &str = "Look up a device's Modbus registers with AI by manufacturer and model. \
     Have the register list (CSV or Excel) or manual? Drop it anywhere in the window instead (⌘L \
     shows how). You review every block, with where it came from, before anything is added.";

/// What running AI register mapping needs here, beside its entry points:
/// the Pro badge (Community, the trial), "Sign in to use", "Renew to use" or
/// "Not available right now". Nothing when it runs.
pub fn access_note(
    id: &'static str,
    access: AiAccess,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let note = access.note()?;
    if access == AiAccess::Upsell {
        return Some(super::licence::pro_badge((id, 0usize), cx).into_any_element());
    }
    let theme = theme(cx);
    Some(
        div()
            .flex_none()
            .text_size(FONT_CAPTION)
            .text_color(if access == AiAccess::Renew {
                theme.warning
            } else {
                theme.fg_dim
            })
            .child(note)
            .into_any_element(),
    )
}

/// "Find register map…", with "Renew to use", "Pro" or "Not available right
/// now" beside it when it can't run. `None` when this copy has no cloud
/// services.
pub fn button(
    id: &'static str,
    access: AiAccess,
    on_click: impl Fn(&mut AppModel, &mut gpui::Window, &mut Context<AppModel>) + 'static,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    if access == AiAccess::Hidden {
        return None;
    }
    let theme = theme(cx).clone();
    let unavailable = access == AiAccess::Unavailable;
    Some(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_3)
            .h(CONTROL_SM)
            .px(SPACE_4)
            .rounded(RADIUS_SM)
            .text_size(FONT_SMALL)
            .whitespace_nowrap()
            .text_color(if access == AiAccess::Ready {
                theme.fg
            } else {
                theme.fg_muted
            })
            .when(!unavailable, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(theme.hover))
                    .on_click(cx.listener(move |model, _, window, cx| on_click(model, window, cx)))
            })
            .child(vt_ui::icon(
                Icon::Sparkles,
                ICON_SM,
                if access == AiAccess::Ready {
                    theme.accent
                } else {
                    theme.fg_dim
                },
            ))
            .child("Find register map…")
            .children(access_note(id, access, cx))
            .into_any_element(),
    )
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

fn consent(cx: &Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let line = |text: &'static str| {
        div()
            .flex()
            .gap(SPACE_3)
            .child(div().flex_none().text_color(theme.fg_dim).child("•"))
            .child(div().flex_1().min_w_0().child(text))
    };
    div()
        .flex()
        .flex_col()
        .gap(SPACE_5)
        .text_size(FONT_BODY)
        .child(div().child(
            "The register map is found by an AI model run by Cloudflare Workers AI. Each time \
             you look up a device, Voltrus Tools sends your request through Voltrus to \
             Cloudflare so the model can answer.",
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_2)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("What is sent, only when you ask:"),
                )
                .child(line("the manufacturer and model you type"))
                .child(line("the register table you paste from the manual, if any")),
        )
        .child(div().text_color(theme.fg_muted).child(
            "Nothing else leaves this computer: no addresses, connection settings or values. \
             Voltrus keeps neither your request nor the answer; it only counts requests for \
             the monthly limit. Cloudflare does not train models on it.",
        ))
        .child(div().text_color(theme.fg_muted).child(
            "The assistant only reads and suggests. It never writes to a device, and nothing \
             is added to the connection until you choose the blocks and save.",
        ))
        .into_any_element()
}

fn confidence(level: Confidence, cx: &Context<AppModel>) -> AnyElement {
    let theme = theme(cx);
    let color = match level {
        Confidence::High => theme.success,
        Confidence::Medium => theme.warning,
        Confidence::Low => theme.danger,
    };
    pill(level.name(), color).into_any_element()
}

/// "×0.01 Hz", "V", or "".
fn scale_unit(block: &AiBlock) -> String {
    let scale = block
        .scale
        .filter(|scale| (*scale - 1.0).abs() > f64::EPSILON && !block.area.is_bit())
        .map(|scale| format!("×{scale}"));
    let unit = block.unit.clone().filter(|unit| !unit.trim().is_empty());
    match (scale, unit) {
        (Some(scale), Some(unit)) => format!("{scale} {unit}"),
        (Some(text), None) | (None, Some(text)) => text,
        (None, None) => String::new(),
    }
}

const ADDRESS: f32 = 104.0;
const TYPE: f32 = 96.0;
const SCALE: f32 = 84.0;
const LEVEL: f32 = 64.0;

fn row(index: usize, block: &AiBlock, chosen: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let area = match block.area {
        vt_store::ai::AiArea::Holding => vt_protocol::Area::Holding,
        vt_store::ai::AiArea::Input => vt_protocol::Area::Input,
        vt_store::ai::AiArea::Coil => vt_protocol::Area::Coil,
        vt_store::ai::AiArea::Discrete => vt_protocol::Area::Discrete,
    };
    let values = block.values();
    let type_text = if block.area.is_bit() {
        format!("Bool × {values}")
    } else if values == 1 {
        block.data_type.name().to_owned()
    } else {
        format!("{} × {values}", block.data_type.name())
    };
    let printed = block
        .documented_address
        .as_ref()
        .filter(|printed| **printed != block.address.to_string());
    let source = block.source.clone();
    div()
        .flex()
        .items_start()
        .gap(SPACE_5)
        .py(SPACE_4)
        .px(SPACE_5)
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .child(div().pt(px(1.0)).child(checkbox(
            ElementId::NamedInteger("map-choose".into(), index as u64),
            chosen,
            "",
            cx.listener(move |model, _, _, cx| model.choose_mapped(Some(index), cx)),
            cx,
        )))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(SPACE_1)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .child(block.name.clone()),
                )
                .when_some(block.note.clone(), |this, note| {
                    this.child(div().text_color(theme.fg_muted).child(note))
                })
                .when_some(source, |this, source| {
                    let url = source.url.clone();
                    this.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .text_size(FONT_CAPTION)
                            .text_color(theme.fg_dim)
                            .child(
                                div()
                                    .id(ElementId::NamedInteger("map-source".into(), index as u64))
                                    .flex()
                                    .gap(SPACE_2)
                                    .child("Source:")
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_color(if url.is_some() {
                                                theme.accent
                                            } else {
                                                theme.fg_muted
                                            })
                                            .child(source.label()),
                                    )
                                    .when_some(url, |this, url| {
                                        this.cursor_pointer()
                                            .on_click(move |_, _, cx| cx.open_url(&url))
                                    }),
                            )
                            .when(!source.quote.is_empty(), |this| {
                                this.child(
                                    div().font_family(MONO).child(format!("“{}”", source.quote)),
                                )
                            }),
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
                .child(format!("{} {}", area.short(), block.address))
                .when_some(printed, |this, printed| {
                    this.child(
                        div()
                            .text_size(FONT_CAPTION)
                            .text_color(theme.fg_dim)
                            .child(format!("manual {printed}")),
                    )
                }),
        )
        .child(div().w(px(TYPE)).flex_none().child(type_text))
        .child(
            div()
                .w(px(SCALE))
                .flex_none()
                .text_color(theme.fg_muted)
                .child(scale_unit(block)),
        )
        .child(
            div()
                .w(px(LEVEL))
                .flex_none()
                .flex()
                .justify_end()
                .child(confidence(block.confidence, cx)),
        )
        .into_any_element()
}

fn results(map: &RegisterMap, panel: &RegisterMapPanel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    if map.needs_manual {
        return callout(
            Icon::Info,
            theme.info,
            format!(
                "{} Paste the register table from the manual, then find registers again: \
                 each block will quote the line it came from.",
                map.notes.clone().unwrap_or_else(|| {
                    "No register map is stored for this model yet.".to_owned()
                })
            ),
            cx,
        )
        .into_any_element();
    }
    if map.blocks.is_empty() {
        return callout(
            Icon::Info,
            theme.info,
            map.notes.clone().unwrap_or_else(|| {
                "No register table with sources was found for this device. Paste the table \
                 from its manual and try again."
                    .to_owned()
            }),
            cx,
        )
        .into_any_element();
    }
    let all = panel.chosen.iter().all(|chosen| *chosen);
    let heading = |width: Option<f32>, text: &'static str| {
        div()
            .whitespace_nowrap()
            .map(|this| match width {
                Some(width) => this.w(px(width)).flex_none(),
                None => this.flex_1().min_w_0(),
            })
            .child(text)
    };
    let rows = map
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            row(
                index,
                block,
                panel.chosen.get(index).copied().unwrap_or(false),
                cx,
            )
        })
        .collect::<Vec<_>>();
    let chosen = panel.chosen_blocks();
    let order = common_word_order(&chosen);
    div()
        .flex()
        .flex_col()
        .gap(SPACE_5)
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
                            "map-choose-all",
                            all,
                            "",
                            cx.listener(|model, _, _, cx| model.choose_mapped(None, cx)),
                            cx,
                        ))
                        .child(heading(None, "BLOCK AND SOURCE"))
                        .child(heading(Some(ADDRESS), "ADDRESS"))
                        .child(heading(Some(TYPE), "TYPE"))
                        .child(heading(Some(SCALE), "SCALE, UNIT"))
                        .child(heading(Some(LEVEL), "CONFIDENCE").text_right()),
                )
                .children(rows),
        )
        .when(map.skipped > 0, |this| {
            this.child(div().text_size(FONT_SMALL).text_color(theme.fg_muted).child(format!(
                "{} more {} could not be read by Voltrus Tools (for example 64-bit integers) and {} left out.",
                map.skipped,
                if map.skipped == 1 { "block" } else { "blocks" },
                if map.skipped == 1 { "is" } else { "are" },
            )))
        })
        .when_some(map.notes.clone(), |this, notes| {
            this.child(div().text_size(FONT_SMALL).text_color(theme.fg_muted).child(notes))
        })
        .when(!map.sources.is_empty(), |this| {
            this.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_2)
                    .text_size(FONT_SMALL)
                    .child(section_label("Sources", cx))
                    .children(map.sources.iter().enumerate().map(|(index, source)| {
                        let title = if source.title.is_empty() {
                            "Untitled document".to_owned()
                        } else {
                            source.title.clone()
                        };
                        let vendor = source.vendor;
                        let url = source.url.clone();
                        div()
                            .id(ElementId::NamedInteger("map-doc".into(), index as u64))
                            .flex()
                            .flex_wrap()
                            .gap(SPACE_3)
                            .child(div().text_color(theme.fg).child(title))
                            .when(vendor, |this| this.child(pill("manufacturer", theme.success)))
                            .when_some(url, |this, url| {
                                let open = url.clone();
                                this.child(
                                    div()
                                        .text_color(theme.accent)
                                        .cursor_pointer()
                                        .child(url),
                                )
                                .on_click(move |_, _, cx| cx.open_url(&open))
                            })
                    })),
            )
        })
        .when_some(order, |this, order| {
            this.when(order != vt_protocol::WordOrder::Big, |this| {
                this.child(callout(
                    Icon::Info,
                    theme.info,
                    format!(
                        "These registers use word order {}: it is set on the connection when \
                         you add them.",
                        order.name()
                    ),
                    cx,
                ))
            })
        })
        .into_any_element()
}

/// The panel's body, in place of the Modbus form.
pub fn body(panel: &RegisterMapPanel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    if panel.asking_consent {
        return consent(cx);
    }
    let manual_lines = panel.manual.lines().count();
    let preview: String = panel.manual.lines().take(5).collect::<Vec<_>>().join("\n");
    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .child(
            div()
                .flex()
                .gap(SPACE_6)
                .child(
                    div()
                        .flex_1()
                        .child(field("Manufacturer", panel.manufacturer.clone(), cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .child(field("Model", panel.model.clone(), cx)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(section_label(
                            "Register table from the manual (optional)",
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .gap(SPACE_3)
                                .when(!panel.manual.is_empty(), |this| {
                                    this.child(
                                        Button::new("map-clear-manual", "Clear")
                                            .ghost()
                                            .compact()
                                            .on_click(cx.listener(|model, _, _, cx| {
                                                model.clear_manual(cx);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("map-paste-manual", "Paste register table")
                                        .icon(Icon::Copy)
                                        .compact()
                                        .on_click(cx.listener(|model, _, _, cx| {
                                            model.paste_manual(cx);
                                        })),
                                ),
                        ),
                )
                .child(if panel.manual.is_empty() {
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(
                            "Known devices are answered at once. For others, copy the register \
                             table from the manual (PDF or web page) and paste it here: every \
                             block quotes the line it came from.",
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_2)
                        .p(SPACE_5)
                        .rounded(RADIUS_MD)
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border)
                        .text_size(FONT_CAPTION)
                        .child(
                            div()
                                .font_family(MONO)
                                .text_color(theme.fg_muted)
                                .whitespace_normal()
                                .child(preview),
                        )
                        .child(div().text_color(theme.fg_dim).child(format!(
                            "{manual_lines} {}, {} characters pasted",
                            if manual_lines == 1 { "line" } else { "lines" },
                            panel.manual.chars().count()
                        )))
                        .into_any_element()
                }),
        )
        .child(match &panel.lookup {
            Lookup::Idle => div().into_any_element(),
            Lookup::Running => div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(vt_ui::icon(Icon::RefreshCw, ICON_SM, theme.fg_dim))
                .child("Looking up the register map…")
                .into_any_element(),
            Lookup::Failed(message) => {
                callout(Icon::CircleAlert, theme.warning, message.clone(), cx).into_any_element()
            }
            Lookup::Answer(map) => results(map, panel, cx),
        })
        .when_some(panel.quota.as_ref(), |this, quota| {
            this.child(
                div()
                    .text_size(FONT_CAPTION)
                    .text_color(theme.fg_dim)
                    .child(quota.line()),
            )
        })
        .into_any_element()
}

/// The panel's buttons: back to the form, then look up or add.
pub fn footer(panel: &RegisterMapPanel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_4)
        .px(SPACE_8)
        .py(SPACE_6)
        .border_t_1()
        .border_color(theme.border);
    if panel.asking_consent {
        return bar
            .child(div().flex_1())
            .child(
                Button::new("map-not-now", "Not now").ghost().on_click(
                    cx.listener(|model, _, window, cx| model.close_register_map(window, cx)),
                ),
            )
            .child(
                Button::new("map-agree", "Agree and continue")
                    .primary()
                    .icon(Icon::Check)
                    .on_click(cx.listener(|model, _, window, cx| model.agree_to_ai(window, cx))),
            )
            .into_any_element();
    }
    let answer = match &panel.lookup {
        Lookup::Answer(map) if !map.blocks.is_empty() => Some(map),
        _ => None,
    };
    let chosen = panel.chosen_blocks();
    let points: usize = chosen.iter().map(|block| usize::from(block.values())).sum();
    bar.child(
        Button::new("map-back", "Back")
            .ghost()
            .icon(Icon::ChevronLeft)
            .on_click(cx.listener(|model, _, window, cx| model.close_register_map(window, cx))),
    )
    .child(div().flex_1())
    .child({
        let find = Button::new(
            "map-find",
            if panel.running() {
                "Looking up…"
            } else {
                "Find registers"
            },
        )
        .icon(Icon::Search)
        .disabled(panel.running())
        .on_click(cx.listener(|model, _, _, cx| model.run_register_map(cx)));
        if answer.is_some() {
            find
        } else {
            find.primary()
        }
    })
    .when(answer.is_some(), |this| {
        this.child(
            Button::new(
                "map-add",
                if points == 1 {
                    "Add 1 point".to_owned()
                } else {
                    format!("Add {points} points")
                },
            )
            .primary()
            .icon(Icon::Plus)
            .disabled(points == 0)
            .on_click(cx.listener(|model, _, window, cx| model.add_mapped_points(window, cx))),
        )
    })
    .into_any_element()
}
