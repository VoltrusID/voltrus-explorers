//! IPC-CFX views: the line (each station's state and OEE above the message stream, with the picked message's
//! envelope, problems and JSON beside it), and the inspector's request card.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, Hsla, SharedString, div, px, uniform_list};
use vt_app_core::ConnectionId;
use vt_protocol::{CfxMessage, CfxRequestKind, CfxSeverity, CfxStation, Direction};
use vt_ui::Icon;
use vt_ui::components::{
    Button, Segment, empty_state, field, pill, section_label, segmented, truncated,
};
use vt_ui::theme::*;

use super::clock;
use crate::model::AppModel;
use crate::model::cfx::{Filter, Reply};
use crate::model::live::Live;

/// From this pane width the detail sits beside the stream; below it, under it.
const SIDE_BY_SIDE: f32 = 900.0;
const STATION_WIDTH: f32 = 236.0;
const ROW: f32 = 24.0;
/// Lines of JSON the detail shows.
const JSON_LINES: usize = 600;

fn short_handle(handle: &str) -> &str {
    handle.rsplit_once('.').map_or(handle, |(_, last)| last)
}

/// The colour of a SEMI E10 state group.
fn group_color(group: &str, theme: &Theme) -> Hsla {
    match group {
        "PRD" => theme.success,
        "SBY" => theme.info,
        "ENG" => theme.accent,
        "SDT" => theme.warning,
        "USD" => theme.danger,
        _ => theme.fg_dim,
    }
}

fn severity_color(severity: CfxSeverity, theme: &Theme) -> Hsla {
    match severity {
        CfxSeverity::Error => theme.danger,
        CfxSeverity::Warning => theme.warning,
        CfxSeverity::Note => theme.info,
    }
}

fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "—".to_owned(), |v| format!("{:.1} %", v * 100.0))
}

fn short_percent(value: Option<f64>) -> String {
    value.map_or_else(|| "—".to_owned(), |v| format!("{:.0} %", v * 100.0))
}

/// The line: stations, then the stream and the picked message.
pub fn line(
    model: &AppModel,
    connection: ConnectionId,
    live: &Live,
    width: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let _ = model;
    let theme = theme(cx).clone();
    let cfx = &live.cfx;
    let cards: Vec<AnyElement> = cfx
        .stations
        .iter()
        .map(|station| station_card(station, cx).into_any_element())
        .collect();
    let stations = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .gap(SPACE_5)
        .px(SPACE_7)
        .py(SPACE_6)
        .border_b_1()
        .border_color(theme.border)
        .map(|this| {
            if cards.is_empty() {
                this.child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim)
                        .child("No station heard from yet: each endpoint that sends a valid message appears here with its state and OEE."),
                )
            } else {
                this.children(cards)
            }
        });

    let shown = cfx.shown();
    let count = shown.len();
    let filter = cfx.filter;
    let paused = cfx.paused;
    let following = cfx.selected.is_none();
    let toolbar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(38.0))
        .px(SPACE_7)
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .text_color(theme.fg_muted)
        .child(format!("{} messages", cfx.total))
        .when(cfx.with_errors > 0, |this| {
            this.child(
                div()
                    .text_color(theme.danger)
                    .child(format!("✗ {} with errors", cfx.with_errors)),
            )
        })
        .when(cfx.with_warnings > 0, |this| {
            this.child(
                div()
                    .text_color(theme.warning)
                    .child(format!("! {} with warnings", cfx.with_warnings)),
            )
        })
        .when(paused, |this| this.child(pill("PAUSED", theme.warning)))
        .child(div().flex_1())
        .child(segmented(
            ElementId::NamedInteger("cfx-filter".into(), connection.0),
            vec![
                Segment::new(
                    "All",
                    filter == Filter::All,
                    cx.listener(move |model, _, _, cx| {
                        model.cfx_filter(connection, Filter::All, cx)
                    }),
                ),
                Segment::new(
                    "Problems",
                    filter == Filter::Problems,
                    cx.listener(move |model, _, _, cx| {
                        model.cfx_filter(connection, Filter::Problems, cx)
                    }),
                )
                .icon(Icon::CircleAlert),
            ],
            cx,
        ))
        .when(!following, |this| {
            this.child(
                Button::new(
                    ElementId::NamedInteger("cfx-follow".into(), connection.0),
                    "Newest",
                )
                .icon(Icon::ChevronUp)
                .compact()
                .tooltip("Show the newest message as it arrives")
                .on_click(
                    cx.listener(move |model, _, _, cx| model.cfx_select(connection, None, cx)),
                ),
            )
        })
        .child(
            Button::new(
                ElementId::NamedInteger("cfx-pause".into(), connection.0),
                if paused { "Resume" } else { "Pause" },
            )
            .icon(if paused { Icon::Play } else { Icon::Pause })
            .compact()
            .on_click(cx.listener(move |model, _, _, cx| model.cfx_toggle_pause(connection, cx))),
        )
        .child(
            Button::new(
                ElementId::NamedInteger("cfx-clear".into(), connection.0),
                "Clear",
            )
            .icon(Icon::Trash)
            .compact()
            .ghost()
            .on_click(cx.listener(move |model, _, _, cx| model.cfx_clear(connection, cx))),
        );

    let current = cfx.current().map(|(seq, _)| *seq);
    let list: AnyElement = if count == 0 {
        empty_state(
            Icon::CircuitBoard,
            if filter == Filter::Problems { "No problems" } else { "No messages yet" },
            if filter == Filter::Problems {
                "Messages with an error or a warning appear here."
            } else {
                "CFX messages appear here as they arrive, newest first, each checked field by field."
            },
            Vec::new(),
            cx,
        )
        .into_any_element()
    } else {
        uniform_list(
            ElementId::NamedInteger("cfx-stream".into(), connection.0),
            count,
            cx.processor(
                move |model: &mut AppModel, range: std::ops::Range<usize>, _, cx| {
                    let theme = vt_ui::theme::theme(cx).clone();
                    let Some(live) = model.live.get(&connection) else {
                        return Vec::new();
                    };
                    let shown = live.cfx.shown();
                    range
                        .filter_map(|row| {
                            // Newest first.
                            let index = *shown.get(shown.len().checked_sub(row + 1)?)?;
                            let (seq, message) = live.cfx.messages.get(index)?;
                            Some(stream_row(
                                connection,
                                *seq,
                                message,
                                Some(*seq) == current,
                                &theme,
                                cx,
                            ))
                        })
                        .collect::<Vec<_>>()
                },
            ),
        )
        .flex_1()
        .into_any_element()
    };

    let detail = match cfx.current() {
        Some((_, message)) => detail(message, cx).into_any_element(),
        None => div().into_any_element(),
    };
    let side_by_side = width >= SIDE_BY_SIDE;
    let body = if side_by_side {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px((width * 0.44).max(360.0)))
                    .flex_none()
                    .border_r_1()
                    .border_color(theme.border)
                    .child(list),
            )
            .child(div().flex_1().min_w_0().child(detail))
    } else {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .h(px(220.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(list),
            )
            .child(div().flex_1().min_h_0().child(detail))
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .child(stations)
        .child(toolbar)
        .child(body)
        .into_any_element()
}

fn station_card(station: &CfxStation, cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    let color = group_color(&station.group, &theme);
    let handle = station.handle.clone();
    let state = match station.state {
        Some(code) => format!("{code} {}", station.state_name),
        None => "State not heard yet".to_owned(),
    };
    let faults = station.faults.first().map(|fault| {
        format!(
            "{} {}{}",
            fault.code,
            fault.description,
            if station.faults.len() > 1 {
                format!(" (+{})", station.faults.len() - 1)
            } else {
                String::new()
            }
        )
    });
    let cycle = station.last_cycle_ms.map_or_else(
        || "—".to_owned(),
        |ms| format!("{:.2} s", ms as f64 / 1000.0),
    );
    div()
        .id(SharedString::from(format!(
            "cfx-station-{}",
            station.handle
        )))
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .w(px(STATION_WIDTH))
        .p(SPACE_5)
        .rounded(RADIUS_LG)
        .bg(theme.surface)
        .border_1()
        .border_color(if station.faults.is_empty() {
            theme.border
        } else {
            theme.danger.alpha(0.6)
        })
        .cursor_pointer()
        .hover(|style| style.border_color(theme.border_strong))
        .on_click(
            cx.listener(move |model, _, window, cx| model.cfx_pick_station(&handle, window, cx)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(FONT_EMPHASIS)
                        .text_color(theme.fg)
                        .child(truncated(short_handle(&station.handle).to_owned())),
                )
                .when(!station.online, |this| {
                    this.child(pill("OFFLINE", theme.fg_dim))
                })
                .child(pill(
                    if station.group.is_empty() {
                        "?".to_owned()
                    } else {
                        station.group.clone()
                    },
                    color,
                )),
        )
        .child(
            div()
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(truncated(state)),
        )
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(SPACE_3)
                .child(
                    div()
                        .text_size(FONT_DISPLAY)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if station.oee.is_some() {
                            theme.fg
                        } else {
                            theme.fg_dim
                        })
                        .child(percent(station.oee)),
                )
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child("OEE"),
                ),
        )
        .child(
            div()
                .font_family(MONO)
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_muted)
                .child(format!(
                    "A {} · P {} · Q {}",
                    short_percent(station.availability),
                    short_percent(station.performance),
                    short_percent(station.quality)
                )),
        )
        .child(
            div()
                .font_family(MONO)
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_muted)
                .child(format!(
                    "done {} · failed {} · cycle {cycle}",
                    station.work_completed, station.work_failed
                )),
        )
        .children(faults.map(|text| {
            div()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .text_size(FONT_CAPTION)
                .text_color(theme.danger)
                .child(vt_ui::icon(Icon::CircleAlert, ICON_SM, theme.danger))
                .child(div().flex_1().min_w_0().child(truncated(text)))
        }))
}

fn stream_row(
    connection: ConnectionId,
    seq: u64,
    message: &CfxMessage,
    selected: bool,
    theme: &Theme,
    cx: &mut Context<AppModel>,
) -> gpui::Stateful<gpui::Div> {
    let tx = message.direction == Direction::Tx;
    let errors = message.count(CfxSeverity::Error);
    let warnings = message.count(CfxSeverity::Warning);
    let (mark, mark_color) = if errors > 0 {
        (format!("✗ {errors}"), theme.danger)
    } else if warnings > 0 {
        (format!("! {warnings}"), theme.warning)
    } else {
        ("✓".to_owned(), theme.success.alpha(0.7))
    };
    let hover = theme.hover;
    div()
        .id(ElementId::NamedInteger(
            SharedString::from(format!("cfx-row-{}", connection.0)),
            seq,
        ))
        .flex()
        .w_full()
        .items_center()
        .gap(SPACE_4)
        .h(px(ROW))
        .px(SPACE_7)
        .font_family(MONO)
        .text_size(FONT_SMALL)
        .whitespace_nowrap()
        .cursor_pointer()
        .when(selected, |this| this.bg(theme.selected))
        .when(!selected, |this| this.hover(move |style| style.bg(hover)))
        .on_click(cx.listener(move |model, _, _, cx| model.cfx_select(connection, Some(seq), cx)))
        .child(
            div()
                .w(px(92.0))
                .flex_none()
                .text_color(theme.fg_dim)
                .child(clock(message.at_ms)),
        )
        .child(
            div()
                .w(px(22.0))
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if tx { theme.info } else { theme.success })
                .child(if tx { "TX" } else { "RX" }),
        )
        .child(
            div()
                .w(px(84.0))
                .flex_none()
                .overflow_hidden()
                .text_color(theme.fg_muted)
                .child(truncated(short_handle(&message.source).to_owned())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_color(if message.valid {
                    theme.fg
                } else {
                    theme.danger
                })
                .child(truncated(message.short_name().to_owned())),
        )
        .child(
            div()
                .w(px(36.0))
                .flex_none()
                .flex()
                .justify_end()
                .text_color(mark_color)
                .child(mark),
        )
}

fn envelope_field(label: &'static str, value: &str, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .gap(SPACE_4)
        .min_w_0()
        .text_size(FONT_SMALL)
        .child(
            div()
                .w(px(84.0))
                .flex_none()
                .text_color(theme.fg_dim)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(MONO)
                .text_color(if value.is_empty() {
                    theme.fg_dim
                } else {
                    theme.fg
                })
                .child(truncated(if value.is_empty() {
                    "—".to_owned()
                } else {
                    value.to_owned()
                })),
        )
}

/// The picked message: what it is, its envelope, every problem and its JSON.
fn detail(message: &CfxMessage, cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    let errors = message.count(CfxSeverity::Error);
    let warnings = message.count(CfxSeverity::Warning);
    let verdict = if errors > 0 {
        pill(
            format!("{errors} ERROR{}", if errors == 1 { "" } else { "S" }),
            theme.danger,
        )
        .into_any_element()
    } else if warnings > 0 {
        pill(
            format!("{warnings} WARNING{}", if warnings == 1 { "" } else { "S" }),
            theme.warning,
        )
        .into_any_element()
    } else {
        pill("VALID", theme.success).into_any_element()
    };
    let lines: Vec<&str> = message.json.lines().collect();
    let more = lines.len().saturating_sub(JSON_LINES);
    let size = if message.bytes >= 1000 {
        format!("{:.1} kB", f64::from(message.bytes) / 1000.0)
    } else {
        format!("{} B", message.bytes)
    };
    let transport = [
        message.subject.as_str(),
        message.encoding.as_str(),
        if message.bytes > 0 { size.as_str() } else { "" },
    ]
    .iter()
    .filter(|part| !part.is_empty())
    .copied()
    .collect::<Vec<_>>()
    .join(" · ");
    div()
        .id("cfx-detail")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_7)
                .p(SPACE_7)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_4)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(FONT_TITLE)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .child(truncated(message.short_name().to_owned())),
                                )
                                .child(
                                    div()
                                        .font_family(MONO)
                                        .text_size(FONT_CAPTION)
                                        .text_color(theme.fg_dim)
                                        .child(truncated(if message.name.is_empty() {
                                            "no MessageName".to_owned()
                                        } else {
                                            message.name.clone()
                                        })),
                                ),
                        )
                        .child(verdict),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_2)
                        .child(section_label("Envelope", cx))
                        .child(envelope_field("Source", &message.source, &theme))
                        .child(envelope_field("Target", &message.target, &theme))
                        .child(envelope_field("Time stamp", &message.time_stamp, &theme))
                        .child(envelope_field("Unique ID", &message.unique_id, &theme))
                        .child(envelope_field("Request ID", &message.request_id, &theme))
                        .child(envelope_field(
                            if message.direction == Direction::Tx { "Sent to" } else { "From" },
                            &message.address,
                            &theme,
                        ))
                        .child(envelope_field("AMQP", &transport, &theme)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .child(section_label("Validation", cx))
                        .map(|this| {
                            if message.issues.is_empty() {
                                this.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACE_3)
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.success)
                                        .child(vt_ui::icon(Icon::CircleCheck, ICON_MD, theme.success))
                                        .child("Every field is as CFX 2.1 defines it: the SDK reads it as sent."),
                                )
                            } else {
                                this.children(message.issues.iter().map(|issue| {
                                    let color = severity_color(issue.severity, &theme);
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap(SPACE_4)
                                        .p(SPACE_4)
                                        .rounded(RADIUS_MD)
                                        .bg(color.alpha(0.08))
                                        .border_1()
                                        .border_color(color.alpha(0.35))
                                        .child(
                                            div()
                                                .w(px(64.0))
                                                .flex_none()
                                                .child(pill(
                                                    match issue.severity {
                                                        CfxSeverity::Error => "ERROR",
                                                        CfxSeverity::Warning => "WARNING",
                                                        CfxSeverity::Note => "NOTE",
                                                    },
                                                    color,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(SPACE_1)
                                                .when(!issue.path.is_empty(), |this| {
                                                    this.child(
                                                        div()
                                                            .font_family(MONO)
                                                            .text_size(FONT_SMALL)
                                                            .text_color(theme.fg)
                                                            .child(issue.path.clone()),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .text_size(FONT_SMALL)
                                                        .text_color(theme.fg_muted)
                                                        .child(issue.message.clone()),
                                                ),
                                        )
                                }))
                            }
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACE_3)
                        .child(section_label("JSON", cx))
                        .child(
                            div()
                                .px(SPACE_5)
                                .py(SPACE_4)
                                .rounded(RADIUS_MD)
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.border)
                                .font_family(MONO)
                                .text_size(FONT_SMALL)
                                .text_color(theme.fg_muted)
                                .children(
                                    lines
                                        .iter()
                                        .take(JSON_LINES)
                                        .map(|line| div().min_h(px(15.0)).whitespace_nowrap().child((*line).to_owned())),
                                )
                                .when(more > 0, |this| {
                                    this.child(div().text_color(theme.fg_dim).child(format!("… {more} more lines")))
                                }),
                        ),
                ),
        )
}

/// The inspector's CFX card: requests to an endpoint (clients), the line's handles (simulators).
pub fn card(
    model: &AppModel,
    connection: ConnectionId,
    live: &Live,
    client: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    if !client {
        let handles: Vec<String> = live
            .cfx
            .stations
            .iter()
            .map(|station| station.handle.clone())
            .collect();
        return div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(section_label("Endpoints", cx))
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child("Requests to these handles are answered here (GetEndpointInformation, AreYouThere, IdentifyUnits on the AOI); anything else gets NotSupportedResponse, as from the SDK."),
            )
            .children(handles.into_iter().map(|handle| {
                div()
                    .font_family(MONO)
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg)
                    .child(handle)
            }))
            .into_any_element();
    }
    let running = live.session.is_some();
    let waiting = matches!(live.cfx.reply, Some(Reply::Waiting { .. }));
    let button = |kind: CfxRequestKind, primary: bool, cx: &mut Context<AppModel>| {
        Button::new(
            ElementId::NamedInteger(
                SharedString::from(format!("cfx-request-{}", kind.name())),
                connection.0,
            ),
            kind.name(),
        )
        .compact()
        .when(primary, Button::primary)
        .disabled(!running || waiting)
        .on_click(cx.listener(move |model, _, _, cx| model.cfx_request(connection, kind, cx)))
    };
    let mut card = div()
        .flex()
        .flex_col()
        .gap(SPACE_5)
        .child(section_label("Request an endpoint", cx))
        .child(field("Endpoint (CFX handle)", model.cfx.target.clone(), cx))
        .child(field("Request URI", model.cfx.uri.clone(), cx))
        .child(div().w(px(120.0)).child(field("Timeout (ms)", model.cfx.timeout.clone(), cx)))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(SPACE_3)
                .child(button(CfxRequestKind::GetEndpointInformation, true, cx))
                .child(button(CfxRequestKind::AreYouThere, false, cx))
                .child(button(CfxRequestKind::IdentifyUnits, false, cx)),
        )
        .child(
            div()
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child("Point to point, as the CFX SDK sends them: to where the endpoint said it takes requests, else to this connection's address. Click a station on the line view to ask it."),
        );
    if !running {
        card = card.child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_dim)
                .child("Connect to send requests."),
        );
    }
    let note = |icon: Icon, color: Hsla, text: String| {
        div()
            .flex()
            .items_start()
            .gap(SPACE_3)
            .text_size(FONT_SMALL)
            .text_color(color)
            .child(vt_ui::icon(icon, ICON_MD, color))
            .child(div().flex_1().min_w_0().child(text))
    };
    match &live.cfx.reply {
        Some(Reply::Waiting { target, kind }) => {
            card = card.child(note(
                Icon::Clock,
                theme.fg_muted,
                format!("Waiting for {target} to answer {}…", kind.name()),
            ));
        }
        Some(Reply::Done {
            target,
            kind,
            result: Ok(reply),
        }) => {
            let response = &reply.response;
            let errors = response.count(CfxSeverity::Error);
            card = card
                .child(note(
                    if errors > 0 {
                        Icon::CircleAlert
                    } else {
                        Icon::CircleCheck
                    },
                    if errors > 0 {
                        theme.danger
                    } else {
                        theme.success
                    },
                    format!(
                        "{target} answered {} with {} in {:.1} ms{}",
                        kind.name(),
                        response.short_name(),
                        reply.round_trip_us as f64 / 1000.0,
                        if errors > 0 {
                            format!(" ({errors} errors)")
                        } else {
                            String::new()
                        }
                    ),
                ))
                .child(
                    div()
                        .id("cfx-reply")
                        .max_h(px(260.0))
                        .overflow_y_scroll()
                        .px(SPACE_5)
                        .py(SPACE_4)
                        .rounded(RADIUS_MD)
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border)
                        .font_family(MONO)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .children(response.json.lines().take(200).map(|line| {
                            div()
                                .min_h(px(14.0))
                                .whitespace_nowrap()
                                .child(line.to_owned())
                        })),
                );
        }
        Some(Reply::Done {
            target,
            kind,
            result: Err(error),
        }) => {
            card = card.child(note(
                Icon::CircleAlert,
                theme.danger,
                format!("{} to {target}: {error}", kind.name()),
            ));
        }
        None => {}
    }
    card.into_any_element()
}
