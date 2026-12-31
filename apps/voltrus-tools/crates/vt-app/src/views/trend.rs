//! A live multi-series trend of the chosen points.

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, FontWeight, SharedString, canvas, div, px};
use vt_app_core::ConnectionId;
use vt_ui::Icon;
use vt_ui::chart::{ChartOptions, Series, format_value, needs_lanes, trend_chart_with};
use vt_ui::components::{Segment, empty_state, segmented, truncated};
use vt_ui::theme::*;

use super::now_ms;
use crate::model::AppModel;
use crate::model::live::Live;

pub(crate) const WINDOWS: [(&str, f64); 4] = [
    ("30 s", 30_000.0),
    ("1 min", 60_000.0),
    ("5 min", 300_000.0),
    ("15 min", 900_000.0),
];

/// Below this pane width the footer hint is dropped.
const ROOMY: f32 = 560.0;

pub fn render(
    connection: ConnectionId,
    live: &Live,
    pane_width: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let points = live.trend_points();
    if points.is_empty() {
        return empty_state(
            Icon::ChartLine,
            "Nothing to trend yet",
            "Values appear here once the session reports its points.",
            Vec::new(),
            cx,
        )
        .into_any_element();
    }

    // Live sessions scroll every frame; stopped ones freeze at their last
    // sample. The frame request comes from this pane's cached view (see
    // `views::cached`), so only this pane and the window shell redraw.
    let live_now = live.state.is_live();
    #[allow(clippy::cast_precision_loss)]
    let now = if live_now {
        now_ms()
    } else {
        live.last_frame_ms as f64
    };
    let ticker = canvas(
        move |_, window, _| {
            if live_now {
                window.request_animation_frame();
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .w(px(0.0))
    .h(px(0.0));

    // Lanes carry their own names and values; a shared axis needs a legend.
    let since = now - live.trend_window_ms;
    let ranges: Vec<(f64, f64)> = points
        .iter()
        .filter_map(|point| live.history(*point)?.range(since))
        .collect();
    let lanes = points.len() == 1 || needs_lanes(&ranges);

    let series: Vec<Series> = points
        .iter()
        .enumerate()
        .filter_map(|(index, point)| {
            let (info, _) = live.point(*point)?;
            let history = live.history(*point)?.clone();
            let latest = history
                .latest()
                .map_or_else(|| "—".to_owned(), |(_, value)| format_value(value));
            // Lanes put the unit beside the value; a shared axis names it.
            let label = if lanes || info.unit.is_empty() {
                info.name.clone()
            } else {
                format!("{} ({})", info.name, info.unit)
            };
            let series = Series::new(label, theme.series(index), history).stepped(info.boolean);
            Some(if lanes {
                series.reading(latest, info.unit.clone())
            } else {
                series
            })
        })
        .collect();

    let legend = series.iter().map(|series| {
        let latest = series
            .history
            .latest()
            .map(|(_, value)| format_value(value))
            .unwrap_or_else(|| "—".into());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_3)
            .px(SPACE_4)
            .h(px(24.0))
            .rounded(RADIUS_MD)
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .whitespace_nowrap()
            .child(div().size(px(8.0)).rounded_full().bg(series.color))
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(series.label.clone()),
            )
            .child(
                div()
                    .font_family(MONO)
                    .text_size(FONT_SMALL)
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(latest)),
            )
    });

    let windows = WINDOWS
        .into_iter()
        .map(|(label, span)| {
            Segment::new(
                label,
                (live.trend_window_ms - span).abs() < 1.0,
                cx.listener(move |model, _, _, cx| model.set_trend_window(connection, span, cx)),
            )
        })
        .collect();

    let count = series.len();
    let toolbar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_4)
        .h(px(48.0))
        .px(SPACE_7)
        .text_size(FONT_SMALL)
        .text_color(theme.fg_muted)
        .whitespace_nowrap()
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .child(truncated(if count == 1 {
                    "1 point".to_owned()
                } else {
                    format!("{count} points")
                })),
        )
        .child(div().flex_1())
        .child(segmented(
            ElementId::NamedInteger("trend-window".into(), connection.0),
            windows,
            cx,
        ));

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .child(ticker)
        .child(toolbar)
        .when(!lanes, |this| {
            this.child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .gap(SPACE_3)
                    .px(SPACE_7)
                    .pt(SPACE_6)
                    .children(legend),
            )
        })
        .child(
            div()
                .flex_1()
                .min_h_0()
                .px(SPACE_7)
                .py(SPACE_6)
                .child(trend_chart_with(
                    series,
                    now,
                    live.trend_window_ms,
                    ChartOptions {
                        stacked: lanes,
                        ..ChartOptions::default()
                    },
                    cx,
                )),
        )
        .when(pane_width >= ROOMY, |this| {
            this.child(
                div()
                    .flex_none()
                    .px(SPACE_7)
                    .pb(SPACE_5)
                    .text_size(FONT_CAPTION)
                    .text_color(theme.fg_dim)
                    .child("Pick what is drawn with the chart button on a point."),
            )
        })
        .into_any_element()
}
