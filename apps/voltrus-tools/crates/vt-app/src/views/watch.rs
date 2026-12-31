//! The watch list, docked under the panes: points pinned from any session in
//! one live table, with their quality, when they last changed, their range
//! since pinned, and "stale since" once a row stops updating.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, div, px};
use vt_app_core::ConnectionId;
use vt_app_core::watch::{STALE_CHOICES, WatchId, WatchTrack};
use vt_protocol::{Protocol, SessionState};
use vt_ui::Icon;
use vt_ui::chart::format_value;
use vt_ui::components::{
    Button, IconButton, Segment, pill, segmented, truncated, truncated_with_tooltip,
};
use vt_ui::theme::*;

use super::protocol_icon;
use crate::model::live::Live;
use crate::model::report::{Format, Source};
use crate::model::watch::now;
use crate::model::{AppModel, Drag};

const HEADER: f32 = 52.0;
const ROW: f32 = 52.0;
const QUALITY: f32 = 150.0;
const VALUE: f32 = 140.0;
/// The unit beside a value, so the digits line up.
const UNIT: f32 = 44.0;
const TIME: f32 = 72.0;
const RANGE: f32 = 72.0;
const REMOVE: f32 = 24.0;

/// How a row stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Updating, good quality.
    Live,
    /// Updating, but the last read failed.
    Bad,
    /// No update for the threshold, since this time.
    Stale(u64),
    /// Nothing arrived yet.
    Waiting,
    /// Nothing arrived yet: the session is still connecting (or reconnecting).
    Connecting,
}

/// One row as the list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: WatchId,
    pub connection: ConnectionId,
    pub protocol: Option<Protocol>,
    pub device: String,
    pub name: String,
    pub address: String,
    pub value: String,
    pub unit: String,
    pub status: Status,
    /// When it last changed, local `HH:MM:SS`.
    pub changed: String,
    pub min: String,
    pub max: String,
}

impl Row {
    /// What the quality column says.
    pub fn status_text(&self) -> String {
        match self.status {
            Status::Live => "Good".into(),
            Status::Bad => "Bad".into(),
            Status::Stale(since) => format!("Stale since {}", local_time(since, false)),
            Status::Waiting => "Waiting".into(),
            Status::Connecting => "Connecting…".into(),
        }
    }
}

/// Every row at `now_ms`, in the order they were pinned.
pub fn rows(model: &AppModel, now_ms: u64) -> Vec<Row> {
    model
        .workspace
        .watch
        .entries
        .iter()
        .map(|entry| {
            let saved = model.workspace.connection(entry.connection);
            let live = model.live.get(&entry.connection);
            let track = model.watch.tracks.get(&entry.id);
            let info = model
                .watch_point(entry.id)
                .and_then(|point| live.and_then(|live| live.point(point)))
                .map(|(info, _)| info);
            let value = match track {
                Some(track) if track.seen() && track.good => match &track.text {
                    Some(text) if !track.value.is_finite() => {
                        text.lines().next().unwrap_or_default().to_owned()
                    }
                    _ => match info {
                        Some(info) if info.boolean => {
                            if track.value == 0.0 { "OFF" } else { "ON" }.to_owned()
                        }
                        Some(info) => info
                            .state_name(track.value)
                            .map_or_else(|| format_value(track.value), str::to_owned),
                        None => format_value(track.value),
                    },
                },
                _ => "—".to_owned(),
            };
            let seen = track.is_some_and(WatchTrack::seen);
            let status = match (model.stale_since(entry, now_ms), track) {
                _ if !seen && starting(model, entry.id, live) => Status::Connecting,
                (Some(since), _) => Status::Stale(since),
                (None, Some(track)) if track.seen() && !track.good => Status::Bad,
                (None, Some(track)) if track.seen() => Status::Live,
                (None, _) => Status::Waiting,
            };
            let range = |value: Option<f64>| value.map_or_else(|| "—".to_owned(), format_value);
            Row {
                id: entry.id,
                connection: entry.connection,
                protocol: saved.map(|saved| saved.spec.protocol()),
                device: saved.map_or_else(|| "Deleted".to_owned(), |saved| saved.name.clone()),
                name: entry.name.clone(),
                address: entry.address.clone(),
                value,
                unit: info.map(|info| info.unit.clone()).unwrap_or_default(),
                status,
                changed: track
                    .and_then(|track| track.changed_ms)
                    .map_or_else(|| "—".to_owned(), |at| local_time(at, true)),
                min: range(track.and_then(|track| track.min)),
                max: range(track.and_then(|track| track.max)),
            }
        })
        .collect()
}

/// Whether a row nothing arrived for yet waits on its session starting:
/// the session connects (or reconnects), hasn't read anything yet, or
/// hasn't listed the row's point yet ("Try demo"'s rows, pinned before
/// their sessions start). Such a row says "Connecting…" until its first
/// value, not "Waiting" or "Stale since".
fn starting(model: &AppModel, id: WatchId, live: Option<&Live>) -> bool {
    let Some(live) = live else {
        return false;
    };
    match live.state {
        SessionState::Connecting | SessionState::Reconnecting { .. } => true,
        SessionState::Closed { .. } => false,
        _ => live.last_frame_ms == 0 || model.watch_pending(id),
    }
}

/// The demo's scripted fault, said plainly so nobody takes the quiet
/// gateway for a real bug: when it stops (or that it stopped), with
/// "Restore gateway" once it did and a way to turn it off.
fn demo_fault(model: &AppModel, theme: &Theme, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let label = model.demo_fault_label()?;
    let fired = matches!(
        model.demo_fault.state,
        crate::model::tour::Fault::Fired { .. }
    );
    Some(
        div()
            .id("watch-demo-fault")
            .debug_selector(|| "watch-demo-fault".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_4)
            .min_h(px(38.0))
            .px(SPACE_7)
            .bg(theme.warning.alpha(0.12))
            .border_b_1()
            .border_color(theme.border)
            .text_size(FONT_SMALL)
            .child(vt_ui::icon(Icon::CircleAlert, ICON_SM, theme.warning))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(truncated_with_tooltip("watch-demo-fault-label", label)),
            )
            .when(fired, |this| {
                this.child(
                    Button::new("watch-demo-fault-restore", "Restore gateway")
                        .icon(Icon::Play)
                        .compact()
                        .tooltip("The gateway publishes the topic again")
                        .on_click(cx.listener(|model, _, _, cx| {
                            model.restore_demo_gateway(cx);
                        })),
                )
            })
            .child(
                Button::new("watch-demo-fault-off", "Turn off fault")
                    .compact()
                    .ghost()
                    .tooltip(format!(
                        "Run the demo without its scripted fault ({} ▸ Turn on the demo's \
                         scripted fault brings it back)",
                        vt_ui::shortcut("⌘K")
                    ))
                    .on_click(cx.listener(|model, _, _, cx| {
                        model.set_demo_fault(false, cx);
                    })),
            )
            .into_any_element(),
    )
}

/// A Unix-epoch millisecond time on this computer's clock: `HH:MM:SS`, or
/// `HH:MM` without seconds.
pub fn local_time(at_ms: u64, seconds: bool) -> String {
    use chrono::TimeZone as _;
    let Ok(at) = i64::try_from(at_ms) else {
        return String::new();
    };
    match chrono::Local.timestamp_millis_opt(at).single() {
        Some(time) if seconds => time.format("%H:%M:%S").to_string(),
        Some(time) => time.format("%H:%M").to_string(),
        None => String::new(),
    }
}

pub fn render(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let theme = theme(cx).clone();
    let height = model.workspace.ui.watch_height;
    let mut rows = rows(model, now());
    // What stopped updating comes first; the rest keep their order.
    rows.sort_by_key(|row| !matches!(row.status, Status::Stale(_)));
    let stale = rows
        .iter()
        .filter(|row| matches!(row.status, Status::Stale(_)))
        .count();
    let threshold = model.workspace.watch.stale_after_s;

    let choices = STALE_CHOICES
        .iter()
        .map(|seconds| {
            let seconds = *seconds;
            Segment::new(
                if seconds < 60 {
                    format!("{seconds} s")
                } else {
                    format!("{} min", seconds / 60)
                },
                threshold == seconds,
                cx.listener(move |model, _, _, cx| model.set_stale_after(seconds, cx)),
            )
        })
        .collect();

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(HEADER))
        .px(SPACE_7)
        .child(
            div()
                .text_size(FONT_TITLE)
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child("Watch list"),
        )
        .child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .whitespace_nowrap()
                .child(match rows.len() {
                    1 => "1 point".to_owned(),
                    count => format!("{count} points"),
                }),
        )
        .when(stale > 0, |this| {
            this.child(pill(format!("{stale} stale"), theme.warning))
        })
        .child(div().flex_1())
        .child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .whitespace_nowrap()
                .child("Stale after"),
        )
        .child(segmented("watch-stale", choices, cx))
        .child(
            Button::new("watch-export-html", "Report")
                .compact()
                .disabled(rows.is_empty())
                .tooltip(
                    "Save the list with its values over time as an HTML report (prints to PDF)",
                )
                .on_click(cx.listener(|model, _, _, cx| {
                    model.export_report(Source::WatchList, Format::Html, cx);
                })),
        )
        .child(
            Button::new("watch-export-csv", "CSV")
                .compact()
                .disabled(rows.is_empty())
                .tooltip("Save every value with its time as CSV")
                .on_click(cx.listener(|model, _, _, cx| {
                    model.export_report(Source::WatchList, Format::Csv, cx);
                })),
        )
        .child(
            Button::new("watch-close", "Hide")
                .compact()
                .tooltip("Hide the watch list")
                .on_click(cx.listener(|model, _, _, cx| model.toggle_watch_list(cx))),
        );

    let heading = |width: Option<f32>, text: &'static str| {
        div()
            .whitespace_nowrap()
            .overflow_hidden()
            .map(|this| match width {
                Some(width) => this.w(px(width)).flex_none(),
                None => this.flex_1().min_w_0(),
            })
            .child(truncated(text))
    };
    let columns = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(28.0))
        .mx(SPACE_4)
        .px(SPACE_4)
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg_dim)
        .child(heading(None, "Device"))
        .child(heading(None, "Point"))
        .child(
            heading(Some(VALUE), "Value")
                .text_right()
                .pr(px(UNIT) + SPACE_3),
        )
        .child(heading(Some(QUALITY), "Quality"))
        .child(heading(Some(TIME), "Changed"))
        .child(heading(Some(RANGE), "Min").text_right())
        .child(heading(Some(RANGE), "Max").text_right())
        .child(div().w(px(REMOVE)).flex_none());

    let body = if rows.is_empty() {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p(SPACE_7)
            .text_size(FONT_SMALL)
            .text_color(theme.fg_muted)
            .child(format!(
                "Pin points from any connection with the eye button in its points table or \
                 inspector, or {} ▸ Add to watch list.",
                vt_ui::shortcut("⌘K")
            ))
            .into_any_element()
    } else {
        div()
            .id("watch-rows")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, row)| row_element(index, row, &theme, cx)),
            )
            .into_any_element()
    };

    div()
        .id("watch-list")
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .h(px(height))
        .bg(theme.bg)
        .px(SPACE_6)
        .pb(SPACE_6)
        .child(
            div()
                .flex()
                .flex_col()
                .size_full()
                .rounded(RADIUS_XL)
                .overflow_hidden()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .child(header)
                .children(demo_fault(model, &theme, cx))
                .child(columns)
                .child(body),
        )
        .child(
            div()
                .id("watch-resize")
                .absolute()
                .left_0()
                .right_0()
                .top(px(-3.0))
                .h(px(6.0))
                .cursor(gpui::CursorStyle::ResizeUpDown)
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |model, event: &gpui::MouseDownEvent, _, _| {
                        model.begin_drag(Drag::Watch {
                            start_y: event.position.y,
                            start_height: height,
                        });
                    }),
                ),
        )
        .into_any_element()
}

fn row_element(index: usize, row: Row, theme: &Theme, cx: &mut Context<AppModel>) -> AnyElement {
    let stale = matches!(row.status, Status::Stale(_));
    let (status_color, status_icon) = match row.status {
        Status::Live => (theme.success, Icon::CircleCheck),
        Status::Bad => (theme.danger, Icon::CircleAlert),
        Status::Stale(_) => (theme.warning, Icon::Clock),
        Status::Waiting | Status::Connecting => (theme.fg_dim, Icon::Circle),
    };
    let status = row.status_text();
    let id = row.id;
    let hover = theme.hover;
    let index = u64::try_from(index).unwrap_or(0);
    div()
        .id(ElementId::NamedInteger("watch-row".into(), index))
        .debug_selector(move || format!("watch-row-{index}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(ROW))
        .mx(SPACE_4)
        .px(SPACE_4)
        .border_b_1()
        .border_color(theme.border.alpha(0.7))
        .when(stale, |this| {
            this.rounded(RADIUS_LG).bg(theme.warning.alpha(0.14))
        })
        .when(!stale, |this| this.hover(move |style| style.bg(hover)))
        .cursor_pointer()
        .on_click(cx.listener(move |model, _, _, cx| model.reveal_watched(id, cx)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(SPACE_3)
                .when_some(row.protocol, |this, protocol| {
                    this.child(vt_ui::icon(
                        protocol_icon(protocol),
                        ICON_MD,
                        if stale { theme.warning } else { theme.fg_dim },
                    ))
                })
                .child(
                    truncated_with_tooltip("device", row.device)
                        .min_w_0()
                        .text_color(theme.fg_muted),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(truncated_with_tooltip("name", row.name).font_weight(FontWeight::MEDIUM))
                .child(
                    truncated_with_tooltip("address", row.address)
                        .font_family(MONO)
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_dim),
                ),
        )
        .child(
            div()
                .w(px(VALUE))
                .flex_none()
                .flex()
                .justify_end()
                .items_baseline()
                .gap(SPACE_2)
                .overflow_hidden()
                .whitespace_nowrap()
                .child(
                    div()
                        .font_family(MONO)
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if stale { theme.warning } else { theme.fg })
                        .child(truncated(row.value)),
                )
                .child(
                    div()
                        .w(px(UNIT))
                        .flex_none()
                        .pl(SPACE_1)
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim)
                        .relative()
                        .top(px(-1.0))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(row.unit),
                ),
        )
        .child(
            div()
                .id(ElementId::NamedInteger("watch-status".into(), index))
                .w(px(QUALITY))
                .flex_none()
                .flex()
                .items_center()
                .gap(SPACE_2)
                .overflow_hidden()
                .text_size(FONT_SMALL)
                .text_color(if matches!(row.status, Status::Live) {
                    theme.fg_muted
                } else {
                    status_color
                })
                .when(stale, |this| this.font_weight(FontWeight::SEMIBOLD))
                .child(vt_ui::icon(status_icon, ICON_MD, status_color))
                .child(truncated(status)),
        )
        .child(
            div()
                .w(px(TIME))
                .flex_none()
                .font_family(MONO)
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(row.changed),
        )
        .child(
            div()
                .w(px(RANGE))
                .flex_none()
                .text_right()
                .font_family(MONO)
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(truncated(row.min)),
        )
        .child(
            div()
                .w(px(RANGE))
                .flex_none()
                .text_right()
                .font_family(MONO)
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(truncated(row.max)),
        )
        .child(
            div().w(px(REMOVE)).flex_none().child(
                IconButton::new(
                    ElementId::NamedInteger("watch-remove".into(), index),
                    Icon::X,
                )
                .size(px(22.0))
                .color(theme.fg_dim)
                .tooltip("Remove from the watch list")
                .on_click(cx.listener(move |model, _, _, cx| {
                    cx.stop_propagation();
                    model.unwatch(id, cx);
                })),
            ),
        )
        .into_any_element()
}
