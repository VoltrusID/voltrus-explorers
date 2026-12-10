//! The assistant panel, docked at the window's right edge (⌘L): what to
//! drop and what happens, the transcript with its cards (documents read,
//! writes waiting for you), and the message field.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, Hsla, SharedString, div, px};
use vt_ui::Icon;
use vt_ui::components::{Button, pill};
use vt_ui::theme::*;

use crate::model::AppModel;
use crate::model::assistant::{AiGating, AiWork, AssistantPlan, Entry, Tone};

fn step(
    number: &'static str,
    title: &'static str,
    body: &'static str,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .gap(SPACE_5)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.0))
                .rounded_full()
                .bg(theme.accent_soft)
                .text_color(theme.accent)
                .text_size(FONT_CAPTION)
                .font_weight(FontWeight::SEMIBOLD)
                .child(number),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(body),
                ),
        )
}

/// What the panel shows before anything happened: the three steps, the drop
/// zone, the sample, and the lookup by model.
fn empty_state(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let plan = model.assistant_plan();
    div()
        .flex()
        .flex_col()
        .gap(SPACE_7)
        .p(SPACE_7)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(
                    div()
                        .text_size(FONT_TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Map a device from its manual"),
                )
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child("Its connection and points, ready to check, without typing a register."),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_6)
                .child(step(
                    "1",
                    "Drop the register list or manual",
                    "Here or anywhere in the window: a CSV or Excel register list, a PDF manual, or a DBC, EDS, NodeSet, EDE or GSDML file.",
                    &theme,
                ))
                .child(step(
                    "2",
                    "Review the mapped points",
                    "Each shows where in the file it came from and how sure Tools is. Untick what you don't want.",
                    &theme,
                ))
                .child(step(
                    "3",
                    "Apply",
                    "The connection opens in a tab, ready to connect. Nothing connects or writes on its own.",
                    &theme,
                )),
        )
        .child(
            div()
                .id("assistant-drop")
                .flex()
                .flex_col()
                .items_center()
                .gap(SPACE_5)
                .p(SPACE_8)
                .rounded(RADIUS_LG)
                .border_1()
                .border_dashed()
                .border_color(theme.border_strong)
                .bg(theme.surface)
                .child(vt_ui::icon(Icon::Upload, px(22.0), theme.accent))
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child("Drop a file here"),
                )
                .child(
                    div()
                        .flex()
                        .gap(SPACE_4)
                        .child(
                            Button::new("assistant-choose", "Choose file…")
                                .icon(Icon::Folder)
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.choose_document(window, cx);
                                })),
                        )
                        .child(
                            Button::new("assistant-sample", "Try with a sample")
                                .icon(Icon::Sparkles)
                                .primary()
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.try_sample(window, cx);
                                })),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(
                    "CSV, Excel and device files are read on this computer: free in every plan, \
                     and offline.",
                )
                .child(match model.free_imports_line() {
                    Some(line) => format!(
                        "PDF manuals are read with AI by the assistant service ({line})."
                    ),
                    None => "PDF manuals are read with AI by the assistant service; a Voltrus \
                             account gets 3 free AI imports."
                        .to_owned(),
                })
                .child(
                    div()
                        .id("assistant-lookup")
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .text_color(theme.accent)
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .on_click(cx.listener(|model, _, window, cx| {
                            model.find_register_map_here(window, cx);
                        }))
                        .child("Or look the device up by manufacturer and model…"),
                ),
        )
        .children(
            plan.offer(model.ai_gating())
                .map(|offer| offer_card(plan, model.ai_gating(), offer, cx)),
        )
        .into_any_element()
}

/// The one-line explanation of what AI adds, and what unlocks it.
fn offer_card(
    plan: AssistantPlan,
    gating: AiGating,
    offer: String,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let ai_plus = plan == AssistantPlan::Upsell && gating == AiGating::AiPlus;
    let button = match plan {
        AssistantPlan::Upsell if ai_plus => Some("Get AI Plus…"),
        AssistantPlan::Upsell => Some("See Voltrus Tools Pro"),
        AssistantPlan::SignIn => Some("Sign in"),
        AssistantPlan::Renew => Some("Renew"),
        AssistantPlan::Ready | AssistantPlan::Unavailable => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .p(SPACE_6)
        .rounded(RADIUS_LG)
        .bg(theme.warning.alpha(0.08))
        .border_1()
        .border_color(theme.warning.alpha(0.3))
        .child(
            div()
                .flex()
                .items_start()
                .gap(SPACE_4)
                .child(vt_ui::icon(Icon::Sparkles, ICON_MD, theme.warning))
                .child(div().text_size(FONT_SMALL).child(offer)),
        )
        .children(button.map(|label| {
            Button::new("assistant-offer", label)
                .compact()
                .on_click(cx.listener(move |model, _, _, cx| {
                    if ai_plus {
                        model.see_ai_plus(cx);
                    } else {
                        model.open_licence_sheet(crate::model::licence::Sheet::Unlock, cx);
                    }
                }))
                .into_any_element()
        }))
        .into_any_element()
}

fn card(id: ElementId, accent: Hsla, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(SPACE_4)
        .p(SPACE_6)
        .rounded(RADIUS_LG)
        .bg(theme.surface)
        .border_1()
        .border_color(accent.alpha(0.35))
}

fn entry(model: &AppModel, index: usize, entry: &Entry, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    match entry {
        Entry::User(text) => div()
            .flex()
            .justify_end()
            .child(
                div()
                    .max_w(px(280.0))
                    .px(SPACE_6)
                    .py(SPACE_4)
                    .rounded(RADIUS_LG)
                    .bg(theme.accent_soft)
                    .text_size(FONT_SMALL)
                    .child(text.clone()),
            )
            .into_any_element(),
        Entry::Reply(text) => div()
            .max_w(px(320.0))
            .text_size(FONT_SMALL)
            .map(|this| {
                if model.assistant.streaming == Some(index) {
                    // Still arriving.
                    this.child(format!("{text} ▍"))
                } else {
                    this.child(text.clone())
                }
            })
            .into_any_element(),
        Entry::Tool { summary, ok } => div()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(vt_ui::icon(
                if *ok {
                    Icon::CircleCheck
                } else {
                    Icon::CircleX
                },
                ICON_SM,
                if *ok { theme.success } else { theme.danger },
            ))
            .child(summary.clone())
            .into_any_element(),
        Entry::Notice { text, tone } => {
            let (icon, color) = match tone {
                Tone::Info => (Icon::Info, theme.info),
                Tone::Warn => (Icon::CircleAlert, theme.warning),
                Tone::Upsell => (Icon::Sparkles, theme.warning),
            };
            div()
                .flex()
                .items_start()
                .gap(SPACE_4)
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(div().pt(px(1.0)).child(vt_ui::icon(icon, ICON_SM, color)))
                .child(div().flex_1().min_w_0().child(text.clone()))
                .into_any_element()
        }
        Entry::Proposal { id, file, done } => {
            let id = *id;
            let proposal = model.assistant.proposal(id);
            let tally = proposal.map(vt_assist::Proposal::tally);
            let kind = proposal
                .and_then(|proposal| proposal.sources.first())
                .map(|source| source.kind.name())
                .unwrap_or_default();
            card(
                ElementId::NamedInteger("assistant-card".into(), index as u64),
                theme.accent,
                &theme,
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .child(vt_ui::icon(Icon::File, ICON_MD, theme.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(file.clone()),
                    )
                    .child(pill(kind, theme.fg_muted)),
            )
            .children(tally.map(|tally| {
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(format!("{} items selected", tally.selected))
                    .child(dots_count(vt_assist::Confidence::High, tally.high, &theme))
                    .child(dots_count(
                        vt_assist::Confidence::Medium,
                        tally.medium,
                        &theme,
                    ))
                    .child(dots_count(vt_assist::Confidence::Low, tally.low, &theme))
            }))
            .map(|this| match done {
                Some(done) => this.child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.success)
                        .child(done.clone()),
                ),
                None => this.child(
                    div()
                        .flex()
                        .gap(SPACE_4)
                        .child(
                            Button::new(
                                ElementId::NamedInteger("assistant-review".into(), index as u64),
                                "Review",
                            )
                            .primary()
                            .compact()
                            .on_click(cx.listener(
                                move |model, _, window, cx| {
                                    model.open_review(id, window, cx);
                                },
                            )),
                        )
                        .child(
                            Button::new(
                                ElementId::NamedInteger("assistant-discard".into(), index as u64),
                                "Discard",
                            )
                            .ghost()
                            .compact()
                            .on_click(cx.listener(
                                move |model, _, window, cx| {
                                    model.dismiss_proposal(id, window, cx);
                                },
                            )),
                        ),
                ),
            })
            .into_any_element()
        }
        Entry::ColumnMap { id, file, done } => {
            column_map_card(model, index, *id, file, done.as_deref(), cx)
        }
        Entry::Consent { file, what } => {
            let live = *what == AiWork::LiveData;
            card(
                ElementId::NamedInteger("assistant-card".into(), index as u64),
                theme.accent,
                &theme,
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .child(vt_ui::icon(Icon::Sparkles, ICON_MD, theme.accent))
                    .child(div().font_weight(FontWeight::MEDIUM).child(match what {
                        AiWork::Pdf => format!("Read “{file}” with AI?"),
                        AiWork::Columns => format!("Map the columns of “{file}” with AI?"),
                        AiWork::LiveData => "Let the assistant read live values?".to_owned(),
                    })),
            )
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(match what {
                        AiWork::Pdf => {
                            "Reading a PDF sends the file through Voltrus to an AI model run \
                         by Cloudflare Workers AI. Voltrus doesn't keep the file: only its \
                         fingerprint, the rows found and the cost. Device files and CSV or Excel \
                         lists are read on this computer."
                        }
                        AiWork::Columns => {
                            "Tools couldn't tell which column holds what. Mapping them \
                         sends the header row and the first 5 rows through Voltrus to an AI \
                         model run by Cloudflare Workers AI; the rest of the file stays on this \
                         computer, and every row is read here. Voltrus keeps only the cost. The \
                         mapping is remembered here for lists with the same header."
                        }
                        AiWork::LiveData => {
                            "To answer, the assistant wants to read your connections. What it \
                         reads (point names, addresses, live values and units, and log lines) \
                         goes with the chat through Voltrus to an AI model run by Cloudflare \
                         Workers AI, with host names and IP addresses masked. Voltrus doesn't \
                         keep the chat, only the cost. Change this any time in Settings › \
                         Privacy."
                        }
                    }),
            )
            .children(
                (*what != AiWork::LiveData)
                    .then(|| model.free_imports_line())
                    .flatten()
                    .map(|line| {
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.fg_muted)
                            .child(format!("This uses one AI import ({line})."))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(SPACE_4)
                    .child(
                        Button::new(
                            "assistant-consent-agree",
                            match what {
                                AiWork::Pdf => "Agree and read",
                                AiWork::Columns => "Agree and map",
                                AiWork::LiveData => "Allow",
                            },
                        )
                        .primary()
                        .compact()
                        .on_click(cx.listener(
                            move |model, _, window, cx| {
                                if live {
                                    model.allow_live_data(window, cx);
                                } else {
                                    model.agree_and_read(cx);
                                }
                            },
                        )),
                    )
                    .child(
                        Button::new("assistant-consent-decline", "Not now")
                            .ghost()
                            .compact()
                            .on_click(cx.listener(move |model, _, window, cx| {
                                if live {
                                    model.decline_live_data(window, cx);
                                } else {
                                    model.decline_pdf(cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
        }
        Entry::Pending { id, summary, done } => {
            let id = *id;
            card(
                ElementId::NamedInteger("assistant-card".into(), index as u64),
                theme.warning,
                &theme,
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .child(vt_ui::icon(Icon::CircleAlert, ICON_MD, theme.warning))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Write requested: waiting for you"),
                    ),
            )
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .font_family(MONO)
                    .child(summary.clone()),
            )
            .map(|this| match done {
                Some(done) => this.child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(done.clone()),
                ),
                None => this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_4)
                        .child(
                            Button::new(
                                ElementId::NamedInteger("assistant-pending".into(), index as u64),
                                "Review…",
                            )
                            .compact()
                            .on_click(cx.listener(
                                move |model, _, _, cx| {
                                    model.open_confirm(id, cx);
                                },
                            )),
                        )
                        .child(
                            div()
                                .text_size(FONT_CAPTION)
                                .text_color(theme.fg_dim)
                                .child("Nothing is sent until you confirm"),
                        ),
                ),
            })
            .into_any_element()
        }
    }
}

fn dots_count(confidence: vt_assist::Confidence, count: usize, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(SPACE_2)
        .child(super::review::confidence_dots(confidence, theme))
        .child(count.to_string())
}

/// The assistant's mapping of a register list's columns: each field, the
/// column it was found in and a sample value; then use it or discard it.
fn column_map_card(
    model: &AppModel,
    index: usize,
    id: u64,
    file: &str,
    done: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let review = model.column_review(id);
    card(
        ElementId::NamedInteger("assistant-card".into(), index as u64),
        theme.accent,
        &theme,
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(SPACE_4)
            .child(vt_ui::icon(Icon::Sparkles, ICON_MD, theme.accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(format!("Columns of {file}")),
            )
            .child(pill(
                if review.is_some_and(|review| review.remembered) {
                    "Remembered"
                } else {
                    "AI"
                },
                theme.fg_muted,
            )),
    )
    .children(review.map(|review| {
        let lines = review.mapping.lines(&review.table);
        div()
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .text_size(FONT_SMALL)
            .children(lines.into_iter().map(|(field, header, example)| {
                div()
                    .flex()
                    .gap(SPACE_4)
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_none()
                            .text_color(theme.fg_muted)
                            .child(field),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(format!("“{header}”")),
                    )
                    .child(
                        div()
                            .max_w(px(96.0))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .font_family(MONO)
                            .text_color(theme.fg_dim)
                            .child(example),
                    )
            }))
            .child(div().pt(SPACE_2).text_color(theme.fg_muted).child(
                match review.mapping.numbering {
                    vt_assist::parse::table::AiNumbering::OneBased => {
                        "Register numbers start at 1."
                    }
                    vt_assist::parse::table::AiNumbering::ZeroBased => {
                        "Register numbers are protocol addresses (start at 0)."
                    }
                    vt_assist::parse::table::AiNumbering::Unknown => {
                        "The list doesn't say whether register numbers start at 0 or 1."
                    }
                },
            ))
            .when(!review.mapping.notes.is_empty(), |this| {
                this.child(
                    div()
                        .text_color(theme.fg_muted)
                        .child(review.mapping.notes.clone()),
                )
            })
            .when(review.remembered, |this| {
                this.child(
                    div()
                        .text_color(theme.fg_dim)
                        .child("Mapped before for this header: nothing was sent."),
                )
            })
    }))
    .map(|this| match done {
        Some(done) => this.child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.success)
                .child(done.to_owned()),
        ),
        None => this.child(
            div()
                .flex()
                .gap(SPACE_4)
                .child(
                    Button::new(
                        ElementId::NamedInteger("assistant-columns-use".into(), index as u64),
                        "Use these columns",
                    )
                    .primary()
                    .compact()
                    .on_click(cx.listener(move |model, _, window, cx| {
                        model.use_column_map(id, window, cx);
                    })),
                )
                .child(
                    Button::new(
                        ElementId::NamedInteger("assistant-columns-discard".into(), index as u64),
                        "Discard",
                    )
                    .ghost()
                    .compact()
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.discard_column_map(id, cx);
                    })),
                ),
        ),
    })
    .into_any_element()
}

fn status_line(model: &AppModel) -> SharedString {
    if model.assistant.thinking {
        return if model.assistant.streaming.is_some() {
            "Answering…".into()
        } else {
            "Thinking…".into()
        };
    }
    let chat = model
        .assistant
        .status
        .as_ref()
        .is_some_and(vt_store::ai::AiStatus::may_chat)
        || model.assistant.service.is_some();
    match (model.assistant_plan(), model.free_imports_line()) {
        _ if chat => "Ask about your connections, or drop a manual.".into(),
        (AssistantPlan::Ready, Some(line)) => {
            format!("{line}. Chat that works in the app needs AI Plus.").into()
        }
        (AssistantPlan::Ready, None) => "Ask about your connections, or drop a manual.".into(),
        (plan, _) => plan.offer(model.ai_gating()).unwrap_or_default().into(),
    }
}

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let plan_pill = match model.assistant_plan() {
        AssistantPlan::Ready => None,
        AssistantPlan::Upsell if model.ai_gating() == AiGating::AiPlus => {
            Some(("AI Plus", theme.warning))
        }
        AssistantPlan::Upsell => Some(("Pro", theme.warning)),
        AssistantPlan::SignIn => Some(("Sign in", theme.warning)),
        AssistantPlan::Renew => Some(("Renew", theme.warning)),
        AssistantPlan::Unavailable => Some(("Off", theme.fg_muted)),
    };
    let entries: Vec<AnyElement> = model
        .assistant
        .transcript
        .iter()
        .enumerate()
        .map(|(index, item)| entry(model, index, item, cx))
        .collect();
    let empty = entries.is_empty();
    div()
        .id("assistant-panel")
        .flex()
        .flex_col()
        .flex_none()
        .w(px(model.workspace.ui.assistant_width))
        .h_full()
        .bg(theme.chrome)
        .border_l_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(SPACE_4)
                .h(TITLE_BAR_HEIGHT)
                .px(SPACE_6)
                .border_b_1()
                .border_color(theme.border)
                .child(vt_ui::icon(Icon::Sparkles, ICON_MD, theme.accent))
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Assistant"))
                .children(plan_pill.map(|(text, color)| pill(text, color)))
                .child(div().flex_1())
                .when(!empty, |this| {
                    this.child(
                        Button::new("assistant-import", "")
                            .icon(Icon::Upload)
                            .ghost()
                            .compact()
                            .tooltip("Import a file…")
                            .on_click(cx.listener(|model, _, window, cx| {
                                model.choose_document(window, cx);
                            })),
                    )
                })
                .child(
                    Button::new("assistant-close", "")
                        .icon(Icon::PanelRight)
                        .ghost()
                        .compact()
                        .tooltip(crate::actions::tip(
                            "Hide the assistant",
                            &crate::actions::ToggleAssistant,
                        ))
                        .on_click(cx.listener(|model, _, window, cx| {
                            model.toggle_assistant(window, cx);
                        })),
                ),
        )
        .child(
            div()
                .id("assistant-transcript")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&model.assistant.scroll)
                .map(|this| {
                    if empty {
                        this.child(empty_state(model, cx))
                    } else {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACE_6)
                                .p(SPACE_6)
                                .children(entries),
                        )
                    }
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(SPACE_3)
                .p(SPACE_6)
                .border_t_1()
                .border_color(theme.border)
                .children(model.assistant.reading.as_ref().map(|file| {
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .text_size(FONT_SMALL)
                        .text_color(theme.accent)
                        .child(vt_ui::icon(Icon::RefreshCw, ICON_SM, theme.accent))
                        .child(format!("Reading {file}…"))
                }))
                .children(model.assistant.input.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_4)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(FONT_CAPTION)
                                .text_color(theme.fg_dim)
                                .child(status_line(model)),
                        )
                        .when(model.assistant.thinking, |this| {
                            this.child(
                                Button::new("assistant-stop", "Stop")
                                    .icon(Icon::Square)
                                    .ghost()
                                    .compact()
                                    .tooltip(
                                        "Stop the answer: what arrived stays, nothing more runs",
                                    )
                                    .on_click(cx.listener(|model, _, _, cx| {
                                        model.stop_turn(cx);
                                    })),
                            )
                        }),
                ),
        )
        .into_any_element()
}
