//! Live charts painted straight to the GPU: a multi-series trend with grid and
//! labels, and an inline sparkline.
//!
//! Samples live in shared [`History`] buffers the app fills as values arrive,
//! so painting a frame never copies them.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ContentMask, FontWeight, Hsla, PathBuilder, Pixels, Point, ShapedLine,
    SharedString, TextRun, Window, canvas, fill, font, linear_color_stop, linear_gradient, point,
    px, size,
};

use crate::theme::*;

/// A bounded run of `(time ms, value)` samples, oldest first.
#[derive(Debug)]
pub struct History {
    samples: RefCell<VecDeque<(f64, f64)>>,
    capacity: Cell<usize>,
}

impl History {
    /// An empty history keeping at most `capacity` samples. Storage grows as
    /// samples arrive, so many idle histories cost next to nothing.
    pub fn new(capacity: usize) -> Rc<Self> {
        Rc::new(Self {
            samples: RefCell::new(VecDeque::new()),
            capacity: Cell::new(capacity.max(2)),
        })
    }

    /// Keep at most `capacity` samples from now on (dropping the oldest when it shrinks).
    pub fn set_capacity(&self, capacity: usize) {
        let capacity = capacity.max(2);
        self.capacity.set(capacity);
        let mut samples = self.samples.borrow_mut();
        while samples.len() > capacity {
            samples.pop_front();
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity.get()
    }

    /// Replace every sample (oldest first), keeping the newest `capacity`.
    pub fn replace(&self, samples: impl IntoIterator<Item = (f64, f64)>) {
        let mut buffer = self.samples.borrow_mut();
        buffer.clear();
        buffer.extend(samples);
        while buffer.len() > self.capacity.get() {
            buffer.pop_front();
        }
    }

    /// The samples in `[from_ms, to_ms]`, oldest first.
    pub fn between(&self, from_ms: f64, to_ms: f64) -> Vec<(f64, f64)> {
        self.samples
            .borrow()
            .iter()
            .filter(|(at, _)| *at >= from_ms && *at <= to_ms)
            .copied()
            .collect()
    }

    /// The value in force at `at_ms`: the newest sample at or before it.
    pub fn value_at(&self, at_ms: f64) -> Option<(f64, f64)> {
        let samples = self.samples.borrow();
        let index = samples.partition_point(|(at, _)| *at <= at_ms);
        index.checked_sub(1).and_then(|i| samples.get(i).copied())
    }

    /// Append a sample; non-finite values break the line instead of
    /// distorting the scale.
    pub fn push(&self, at_ms: f64, value: f64) {
        let mut samples = self.samples.borrow_mut();
        while samples.len() >= self.capacity.get() {
            samples.pop_front();
        }
        samples.push_back((at_ms, value));
    }

    pub fn clear(&self) {
        self.samples.borrow_mut().clear();
    }

    pub fn latest(&self) -> Option<(f64, f64)> {
        self.samples.borrow().back().copied()
    }

    pub fn len(&self) -> usize {
        self.samples.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.borrow().is_empty()
    }

    /// Smallest and largest finite value at or after `since_ms`.
    pub fn range(&self, since_ms: f64) -> Option<(f64, f64)> {
        self.samples
            .borrow()
            .iter()
            .filter(|(at, value)| *at >= since_ms && value.is_finite())
            .fold(None, |range, (_, value)| match range {
                None => Some((*value, *value)),
                Some((low, high)) => Some((low.min(*value), high.max(*value))),
            })
    }

    /// Smallest and largest finite value in `[since_ms, until_ms]`.
    pub fn range_between(&self, since_ms: f64, until_ms: f64) -> Option<(f64, f64)> {
        self.samples
            .borrow()
            .iter()
            .filter(|(at, value)| *at >= since_ms && *at <= until_ms && value.is_finite())
            .fold(None, |range, (_, value)| match range {
                None => Some((*value, *value)),
                Some((low, high)) => Some((low.min(*value), high.max(*value))),
            })
    }

    /// Minimum, maximum, mean and count of the finite values at or after
    /// `since_ms`.
    pub fn summary(&self, since_ms: f64) -> Option<Summary> {
        let samples = self.samples.borrow();
        let mut summary: Option<Summary> = None;
        for (_, value) in samples
            .iter()
            .filter(|(at, value)| *at >= since_ms && value.is_finite())
        {
            let entry = summary.get_or_insert(Summary {
                min: *value,
                max: *value,
                mean: 0.0,
                count: 0,
            });
            entry.min = entry.min.min(*value);
            entry.max = entry.max.max(*value);
            entry.count += 1;
            // Running mean: no overflow on long sums.
            #[allow(clippy::cast_precision_loss)]
            let count = entry.count as f64;
            entry.mean += (value - entry.mean) / count;
        }
        summary
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub count: usize,
}

/// One line of a trend.
#[derive(Debug, Clone)]
pub struct Series {
    pub label: SharedString,
    pub color: Hsla,
    pub history: Rc<History>,
    /// Booleans draw as steps.
    pub stepped: bool,
    /// Drawn dashed (a live point compared with stored history).
    pub dashed: bool,
    /// Drawn as `value * scale + offset`, without copying the samples.
    pub scale: f64,
    pub offset: f64,
    /// Series with the same lane share one when the chart stacks lanes (a live point over the
    /// history it is compared with); `None` gets a lane of its own.
    pub lane: Option<u32>,
    /// Limits drawn as dashed lines where they fall inside the lane's scale (stacked lanes only).
    pub limits: Vec<(f64, Hsla)>,
    /// The latest value as it reads, unit included; else formatted from the samples.
    pub reading: Option<(SharedString, SharedString)>,
    /// A state, 0 or 1: its lane runs from Off to On instead of over numbers.
    pub on_off: bool,
}

impl Series {
    /// A solid, unscaled line.
    pub fn new(label: impl Into<SharedString>, color: Hsla, history: Rc<History>) -> Self {
        Self {
            label: label.into(),
            color,
            history,
            stepped: false,
            dashed: false,
            scale: 1.0,
            offset: 0.0,
            lane: None,
            limits: Vec::new(),
            reading: None,
            on_off: false,
        }
    }

    /// Steps between Off and On.
    pub fn on_off(mut self, on_off: bool) -> Self {
        self.on_off = on_off;
        self.stepped = on_off;
        self
    }

    pub fn limits(mut self, limits: Vec<(f64, Hsla)>) -> Self {
        self.limits = limits;
        self
    }

    /// The latest value and its unit, as the lane's header shows them.
    pub fn reading(
        mut self,
        value: impl Into<SharedString>,
        unit: impl Into<SharedString>,
    ) -> Self {
        self.reading = Some((value.into(), unit.into()));
        self
    }

    pub fn stepped(mut self, stepped: bool) -> Self {
        self.stepped = stepped;
        self
    }

    fn map(&self, value: f64) -> f64 {
        value * self.scale + self.offset
    }

    /// The drawn value range in `[since, until]`.
    fn range(&self, since: f64, until: f64) -> Option<(f64, f64)> {
        self.history.range_between(since, until).map(|(low, high)| {
            let (a, b) = (self.map(low), self.map(high));
            (a.min(b), a.max(b))
        })
    }

    /// The drawn value in force at `at`.
    pub fn value_at(&self, at: f64) -> Option<f64> {
        self.history
            .value_at(at)
            .map(|(_, value)| self.map(value))
            .filter(|value| value.is_finite())
    }
}

/// Labels for an absolute time axis: the text for a tick at `at_ms` when ticks are `step_ms` apart.
pub type TimeLabel = Rc<dyn Fn(f64, f64) -> String>;

/// What a trend over a fixed range draws beyond the lines.
#[derive(Clone, Default)]
pub struct ChartOptions {
    /// Absolute time labels at round ticks (else "-5 min … now").
    pub labels: Option<TimeLabel>,
    /// Ticks fall on round times of this zone (its offset from UTC, ms).
    pub zone_offset_ms: f64,
    /// A vertical cursor at this time, with each series' value there.
    pub cursor: Option<f64>,
    /// A shaded span being dragged to zoom.
    pub selection: Option<(f64, f64)>,
    /// Receives the plot area at each paint, for mapping the mouse to time.
    pub plot: Option<Rc<Cell<Option<Bounds<Pixels>>>>>,
    /// A lane for every series, whatever their sizes, in large type with the area under each
    /// line tinted and the cursor's values beside the lines.
    pub stacked: bool,
}

/// The value axis of a trend: padded around the data, never zero-height.
pub fn value_scale(low: f64, high: f64) -> (f64, f64) {
    if !low.is_finite() || !high.is_finite() {
        return (0.0, 1.0);
    }
    let span = high - low;
    if span.abs() < f64::EPSILON * high.abs().max(1.0) {
        let pad = (high.abs() * 0.05).max(1.0);
        return (low - pad, high + pad);
    }
    let pad = span * 0.08;
    (low - pad, high + pad)
}

/// Format an axis or value label with sensible precision.
pub fn format_value(value: f64) -> String {
    if !value.is_finite() {
        return "—".into();
    }
    let magnitude = value.abs();
    if magnitude >= 100_000.0 || (magnitude > 0.0 && magnitude < 0.001) {
        format!("{value:.3e}")
    } else if magnitude >= 1000.0 || value.fract() == 0.0 {
        format!("{value:.0}")
    } else if magnitude >= 10.0 {
        format!("{value:.2}")
    } else {
        format!("{value:.3}")
    }
}

/// A full trend, time running right to left from `now_ms` back `window_ms`.
///
/// Series of comparable size share one value axis. When their sizes differ by
/// more than [`LANE_RATIO`] (say watts beside hertz), one axis would flatten
/// all but the largest, so each series gets its own stacked lane with its own
/// scale, name and latest value: the usual industrial trend layout. When the
/// chart is too short for every lane to get [`MIN_LANE_HEIGHT`], the series
/// share one axis after all. Nothing paints outside the chart's bounds.
pub fn trend_chart(series: Vec<Series>, now_ms: f64, window_ms: f64, cx: &App) -> impl IntoElement {
    trend_chart_with(series, now_ms, window_ms, ChartOptions::default(), cx)
}

/// [`trend_chart`] with absolute time labels, a cursor, a zoom selection or a dashed series.
pub fn trend_chart_with(
    series: Vec<Series>,
    now_ms: f64,
    window_ms: f64,
    options: ChartOptions,
    cx: &App,
) -> impl IntoElement {
    let theme = theme(cx).clone();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let since = now_ms - window_ms;
            let ranges: Vec<Option<(f64, f64)>> = series
                .iter()
                .map(|series| series.range(since, now_ms))
                .collect();
            let known: Vec<(f64, f64)> = ranges.iter().flatten().copied().collect();
            let groups = lane_groups(&series);
            let group_ranges: Vec<Option<(f64, f64)>> = groups
                .iter()
                .map(|group| {
                    group
                        .iter()
                        .filter_map(|index| ranges[*index])
                        .reduce(|(low, high), (l, h)| (low.min(l), high.max(h)))
                })
                .collect();
            let grouped: Vec<(f64, f64)> = group_ranges.iter().flatten().copied().collect();
            let lanes = (options.stacked || needs_lanes(&grouped))
                && lanes_fit(groups.len(), f32::from(bounds.size.height));
            let spoken = lanes && options.stacked;
            let frame = Frame {
                now_ms,
                window_ms,
                options: &options,
            };
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let plot = if lanes {
                    paint_lanes(
                        &series,
                        &groups,
                        &group_ranges,
                        &frame,
                        &theme,
                        bounds,
                        window,
                        cx,
                    )
                } else {
                    paint_shared(&series, &known, &frame, &theme, bounds, window, cx)
                };
                if let Some(sink) = &options.plot {
                    sink.set(Some(plot));
                }
                if spoken {
                    paint_cursor_line(&frame, plot, &theme, window);
                } else {
                    paint_overlays(&series, &frame, plot, &theme, window, cx);
                }
            });
        },
    )
    .size_full()
}

/// The time span a chart paints and how.
struct Frame<'a> {
    now_ms: f64,
    window_ms: f64,
    options: &'a ChartOptions,
}

impl Frame<'_> {
    fn since(&self) -> f64 {
        self.now_ms - self.window_ms
    }
}

/// The cursor's line down every lane of a stacked chart; its values are in the lanes.
fn paint_cursor_line(frame: &Frame, plot: Bounds<Pixels>, theme: &Theme, window: &mut Window) {
    let Some(cursor) = frame.options.cursor else {
        return;
    };
    let share = (cursor - frame.since()) / frame.window_ms;
    if (0.0..=1.0).contains(&share) {
        let x = plot.left() + plot.size.width * share as f32;
        window.paint_quad(fill(
            Bounds::new(point(x, plot.top()), size(px(1.0), plot.size.height)),
            theme.fg_muted,
        ));
    }
}

/// The selection and the cursor over the whole plot (every lane), `plot` spanning them.
fn paint_overlays(
    series: &[Series],
    frame: &Frame,
    plot: Bounds<Pixels>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let since = frame.since();
    let x_of = |at: f64| {
        let x = ((at - since) / frame.window_ms).clamp(0.0, 1.0);
        plot.left() + plot.size.width * x as f32
    };
    if let Some((a, b)) = frame.options.selection {
        let (left, right) = (x_of(a.min(b)), x_of(a.max(b)));
        window.paint_quad(fill(
            Bounds::new(
                point(left, plot.top()),
                size((right - left).max(px(1.0)), plot.size.height),
            ),
            theme.accent.opacity(0.18),
        ));
    }
    let Some(cursor) = frame.options.cursor else {
        return;
    };
    if cursor < since || cursor > frame.now_ms {
        return;
    }
    let x = x_of(cursor);
    window.paint_quad(fill(
        Bounds::new(point(x, plot.top()), size(px(1.0), plot.size.height)),
        theme.fg_muted,
    ));
    // A card beside the cursor: the time, then each series' value there.
    let mut lines: Vec<(String, Hsla)> = Vec::new();
    if let Some(labels) = &frame.options.labels {
        lines.push((labels(cursor, 1000.0), theme.fg));
    }
    for line in series {
        let value = line
            .value_at(cursor)
            .map_or_else(|| "—".to_owned(), format_value);
        lines.push((format!("{value}  {}", line.label), line.color));
    }
    let shaped: Vec<ShapedLine> = lines
        .iter()
        .map(|(text, color)| shape(text, *color, MONO, window))
        .collect();
    let width = shaped
        .iter()
        .map(|line| line.width)
        .fold(px(0.0), |a, b| if b > a { b } else { a })
        + px(16.0);
    #[allow(clippy::cast_precision_loss)]
    let height = px(8.0 + 15.0 * shaped.len() as f32);
    let left = if x + px(8.0) + width > plot.right() {
        x - px(8.0) - width
    } else {
        x + px(8.0)
    };
    let card = Bounds::new(point(left, plot.top() + px(4.0)), size(width, height));
    window.paint_quad(
        fill(card, theme.elevated)
            .corner_radii(px(6.0))
            .border_widths(px(1.0))
            .border_color(theme.border_strong),
    );
    for (index, line) in shaped.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let y = card.top() + px(4.0 + 15.0 * index as f32);
        let _ = line.paint(point(card.left() + px(8.0), y), px(14.0), window, cx);
    }
}

/// How many times larger one series may be than another before they get
/// separate lanes.
pub const LANE_RATIO: f64 = 10.0;

/// The shortest lane worth drawing, header included, in pixels.
pub const MIN_LANE_HEIGHT: f32 = 36.0;

/// Whether series with these value ranges need one lane each instead of a
/// shared axis: true when the largest magnitude exceeds the smallest by more
/// than [`LANE_RATIO`].
pub fn needs_lanes(ranges: &[(f64, f64)]) -> bool {
    if ranges.len() < 2 {
        return false;
    }
    let magnitudes = ranges
        .iter()
        .map(|(low, high)| low.abs().max(high.abs()).max(high - low).max(1e-9));
    let (smallest, largest) = magnitudes.fold((f64::INFINITY, 0.0_f64), |(small, large), m| {
        (small.min(m), large.max(m))
    });
    largest > smallest * LANE_RATIO
}

const LABEL_GUTTER: f32 = 56.0;
/// Height of the time labels under the plot.
const TIME_STRIP: f32 = 18.0;
/// Space between stacked lanes.
const LANE_GAP: f32 = 12.0;

/// Whether `count` lanes, with their gaps and the time strip, fit in a chart
/// `height` pixels tall at [`MIN_LANE_HEIGHT`] each.
fn lanes_fit(count: usize, height: f32) -> bool {
    if count == 0 {
        return false;
    }
    #[allow(clippy::cast_precision_loss)]
    let lanes = count as f32;
    let usable = height - TIME_STRIP - LANE_GAP * (lanes - 1.0);
    usable >= MIN_LANE_HEIGHT * lanes
}

fn paint_shared(
    series: &[Series],
    ranges: &[(f64, f64)],
    frame: &Frame,
    theme: &Theme,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    let (now_ms, window_ms) = (frame.now_ms, frame.window_ms);
    let since = now_ms - window_ms;
    let range = ranges
        .iter()
        .copied()
        .reduce(|(low, high), (l, h)| (low.min(l), high.max(h)));
    let (low, high) = match range {
        Some((low, high)) => value_scale(low, high),
        None => (0.0, 1.0),
    };
    let plot = Bounds::new(
        point(bounds.left() + px(LABEL_GUTTER), bounds.top() + px(8.0)),
        size(
            (bounds.size.width - px(LABEL_GUTTER + 8.0)).max(px(10.0)),
            (bounds.size.height - px(8.0 + TIME_STRIP)).max(px(10.0)),
        ),
    );
    paint_grid(plot, low, high, 4, theme, bounds.left(), window, cx);
    paint_time_labels(plot, frame, theme, window, cx);
    let to_point = |at: f64, value: f64| -> Point<Pixels> {
        let x = ((at - since) / window_ms).clamp(0.0, 1.0);
        let y = ((value - low) / (high - low)).clamp(0.0, 1.0);
        point(
            plot.left() + plot.size.width * x as f32,
            plot.bottom() - plot.size.height * y as f32,
        )
    };
    for line in series {
        stroke(line, since, now_ms, &to_point, px(1.75), window);
    }
    plot
}

/// The series of each lane, in order: those sharing a [`Series::lane`] together.
fn lane_groups(series: &[Series]) -> Vec<Vec<usize>> {
    let mut groups: Vec<(Option<u32>, Vec<usize>)> = Vec::new();
    for (index, line) in series.iter().enumerate() {
        match groups
            .iter_mut()
            .find(|(lane, _)| lane.is_some() && *lane == line.lane)
        {
            Some((_, members)) => members.push(index),
            None => groups.push((line.lane, vec![index])),
        }
    }
    groups.into_iter().map(|(_, members)| members).collect()
}

#[allow(clippy::too_many_arguments)]
fn paint_lanes(
    series: &[Series],
    groups: &[Vec<usize>],
    ranges: &[Option<(f64, f64)>],
    frame: &Frame,
    theme: &Theme,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    let (now_ms, window_ms) = (frame.now_ms, frame.window_ms);
    let stacked = frame.options.stacked;
    let header_height: f32 = if stacked { 34.0 } else { 18.0 };
    const GAP: f32 = LANE_GAP;
    let since = now_ms - window_ms;
    let count = groups.len().max(1);
    #[allow(clippy::cast_precision_loss)]
    let lanes = count as f32;
    let usable = bounds.size.height - px(TIME_STRIP + GAP * (lanes - 1.0));
    let lane_height = (usable * (1.0 / lanes)).max(px(header_height + 16.0));
    let plot_left = bounds.left() + px(LABEL_GUTTER);
    let plot_width = (bounds.size.width - px(LABEL_GUTTER + 8.0)).max(px(10.0));
    let mut last_plot = None;
    for (index, (group, range)) in groups.iter().zip(ranges).enumerate() {
        let Some(line) = group.first().and_then(|first| series.get(*first)) else {
            continue;
        };
        #[allow(clippy::cast_precision_loss)]
        let top = bounds.top() + (lane_height + px(GAP)) * index as f32;

        // Header: colour key and name on the left, latest value on the right.
        if stacked {
            paint_lane_header(
                line,
                now_ms,
                point(bounds.left(), top),
                plot_left + plot_width,
                theme,
                window,
                cx,
            );
        } else {
            window.paint_quad(
                fill(
                    Bounds::new(point(plot_left, top + px(5.0)), size(px(8.0), px(8.0))),
                    line.color,
                )
                .corner_radii(px(4.0)),
            );
            paint_text(
                &line.label,
                point(plot_left + px(14.0), top + px(2.0)),
                theme.fg_muted,
                SANS,
                window,
                cx,
            );
            let latest = line
                .value_at(now_ms)
                .map_or_else(|| "—".to_owned(), format_value);
            let shaped = shape(&latest, theme.fg, MONO, window);
            let _ = shaped.paint(
                point(plot_left + plot_width - shaped.width, top + px(2.0)),
                px(14.0),
                window,
                cx,
            );
        }

        let plot = Bounds::new(
            point(plot_left, top + px(header_height + 4.0)),
            size(
                plot_width,
                (lane_height - px(header_height + 8.0)).max(px(8.0)),
            ),
        );
        let states = stacked && line.on_off;
        let (low, high) = if states {
            (-0.08, 1.08)
        } else {
            range.map_or((0.0, 1.0), |(low, high)| value_scale(low, high))
        };
        if states {
            for (word, y) in [("On", plot.top()), ("Off", plot.bottom())] {
                window.paint_quad(fill(
                    Bounds::new(point(plot.left(), y), size(plot.size.width, px(1.0))),
                    theme.border,
                ));
                let at = point(bounds.left() + px(4.0), y - px(7.0));
                paint_label(word, at, theme.fg_dim, window, cx);
            }
        } else {
            paint_grid(plot, low, high, 1, theme, bounds.left(), window, cx);
        }
        let to_point = |at: f64, value: f64| -> Point<Pixels> {
            let x = ((at - since) / window_ms).clamp(0.0, 1.0);
            let y = ((value - low) / (high - low)).clamp(0.0, 1.0);
            point(
                plot.left() + plot.size.width * x as f32,
                plot.bottom() - plot.size.height * y as f32,
            )
        };
        for member in group.iter().filter_map(|index| series.get(*index)) {
            if stacked {
                paint_limits(member, plot, (low, high), window);
                paint_area(member, since, now_ms, plot.bottom(), &to_point, window);
            }
            let width = px(if stacked { 2.0 } else { 1.75 });
            stroke(member, since, now_ms, &to_point, width, window);
        }
        if stacked {
            paint_lane_marks(line, frame, plot, &to_point, theme, window, cx);
        }
        last_plot = Some(plot);
    }
    if let Some(plot) = last_plot {
        paint_time_labels(plot, frame, theme, window, cx);
    }
    Bounds::new(
        point(plot_left, bounds.top()),
        size(
            plot_width,
            last_plot.map_or(bounds.size.height, |plot| plot.bottom() - bounds.top()),
        ),
    )
}

/// A stacked lane's header: the colour, the name, and the latest value in large type.
fn paint_lane_header(
    line: &Series,
    now_ms: f64,
    origin: Point<Pixels>,
    right: Pixels,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    window.paint_quad(
        fill(
            Bounds::new(
                point(origin.x, origin.y + px(14.0)),
                size(px(14.0), px(3.0)),
            ),
            line.color,
        )
        .corner_radii(px(1.5)),
    );
    let name = shape_at(&line.label, theme.fg, FONT_BODY, FontWeight::MEDIUM, window);
    let _ = name.paint(
        point(origin.x + px(24.0), origin.y + px(5.0)),
        px(20.0),
        window,
        cx,
    );
    let (value, unit) = line.reading.clone().unwrap_or_else(|| {
        let value = line
            .value_at(now_ms)
            .map_or_else(|| "—".to_owned(), format_value);
        (value.into(), SharedString::default())
    });
    let unit = shape_at(&unit, theme.fg_dim, FONT_SMALL, FontWeight::NORMAL, window);
    let value = shape_at(&value, theme.fg, px(20.0), FontWeight::BOLD, window);
    let gap = if unit.width > px(0.0) {
        px(5.0)
    } else {
        px(0.0)
    };
    let _ = unit.paint(
        point(right - unit.width, origin.y + px(8.0)),
        px(20.0),
        window,
        cx,
    );
    let _ = value.paint(
        point(right - unit.width - gap - value.width, origin.y + px(2.0)),
        px(26.0),
        window,
        cx,
    );
}

/// The limits inside the lane's scale, dashed.
fn paint_limits(line: &Series, plot: Bounds<Pixels>, (low, high): (f64, f64), window: &mut Window) {
    for (limit, color) in &line.limits {
        if *limit <= low || *limit >= high {
            continue;
        }
        let share = ((limit - low) / (high - low)) as f32;
        let y = plot.bottom() - plot.size.height * share;
        let mut path = PathBuilder::stroke(px(1.0)).dash_array(&[px(5.0), px(4.0)]);
        path.move_to(point(plot.left(), y));
        path.line_to(point(plot.right(), y));
        if let Ok(path) = path.build() {
            window.paint_path(path, *color);
        }
    }
}

/// The tint under a line, fading to nothing at the lane's foot. A gap in the samples is a gap
/// in the tint.
fn paint_area(
    series: &Series,
    since: f64,
    until: f64,
    bottom: Pixels,
    to_point: &impl Fn(f64, f64) -> Point<Pixels>,
    window: &mut Window,
) {
    let samples = series.history.samples.borrow();
    let inside: Vec<(f64, f64)> = samples
        .iter()
        .skip_while(|(at, _)| *at < since)
        .take_while(|(at, _)| *at <= until)
        .map(|(at, value)| (*at, series.map(*value)))
        .collect();
    let tint = linear_gradient(
        180.0,
        linear_color_stop(series.color.opacity(0.26), 0.0),
        linear_color_stop(series.color.opacity(0.0), 1.0),
    );
    for run in inside
        .split(|(_, value)| !value.is_finite())
        .filter(|run| run.len() > 1)
    {
        let mut path = PathBuilder::fill();
        let first = to_point(run[0].0, run[0].1);
        path.move_to(point(first.x, bottom));
        let mut previous = first;
        for (at, value) in run {
            let next = to_point(*at, *value);
            if series.stepped {
                path.line_to(point(next.x, previous.y));
            }
            path.line_to(next);
            previous = next;
        }
        path.line_to(point(previous.x, bottom));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, tint);
        }
    }
}

/// The dot at a line's newest value, and the value under the cursor beside it.
fn paint_lane_marks(
    line: &Series,
    frame: &Frame,
    plot: Bounds<Pixels>,
    to_point: &impl Fn(f64, f64) -> Point<Pixels>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    let dot = |at: Point<Pixels>, window: &mut Window| {
        window.paint_quad(
            fill(
                Bounds::new(
                    point(at.x - px(4.0), at.y - px(4.0)),
                    size(px(8.0), px(8.0)),
                ),
                line.color,
            )
            .corner_radii(px(4.0)),
        );
    };
    if let Some((at, value)) = line.history.latest()
        && value.is_finite()
        && at >= frame.since()
    {
        dot(to_point(at.min(frame.now_ms), line.map(value)), window);
    }
    let Some(cursor) = frame.options.cursor else {
        return;
    };
    let Some(value) = line.value_at(cursor).filter(|_| cursor >= frame.since()) else {
        return;
    };
    let at = to_point(cursor, value);
    dot(at, window);
    let text = shape_at(
        &if line.on_off {
            if value > 0.5 { "On" } else { "Off" }.to_owned()
        } else {
            format_value(value)
        },
        theme.fg,
        FONT_SMALL,
        FontWeight::BOLD,
        window,
    );
    let (width, height) = (text.width + px(16.0), px(22.0));
    let left = if at.x + px(10.0) + width > plot.right() {
        at.x - px(10.0) - width
    } else {
        at.x + px(10.0)
    };
    let top = (at.y - height * 0.5)
        .max(plot.top())
        .min((plot.bottom() - height).max(plot.top()));
    window.paint_quad(
        fill(
            Bounds::new(point(left, top), size(width, height)),
            theme.elevated,
        )
        .corner_radii(px(11.0))
        .border_widths(px(1.0))
        .border_color(theme.border_strong),
    );
    let _ = text.paint(point(left + px(8.0), top + px(2.0)), px(18.0), window, cx);
}

/// A line of the UI face at `size` and `weight`.
fn shape_at(
    text: &str,
    color: Hsla,
    size: Pixels,
    weight: FontWeight,
    window: &Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: gpui::Font {
            weight,
            ..font(SANS)
        },
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), size, &[run], None)
}

/// Horizontal grid lines with their values in the gutter left of the plot.
#[allow(clippy::too_many_arguments)]
fn paint_grid(
    plot: Bounds<Pixels>,
    low: f64,
    high: f64,
    rows: u32,
    theme: &Theme,
    gutter_left: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    for row in 0..=rows {
        let fraction = f64::from(row) / f64::from(rows);
        let y = plot.top() + plot.size.height * (1.0 - fraction as f32);
        window.paint_quad(fill(
            Bounds::new(point(plot.left(), y), size(plot.size.width, px(1.0))),
            if row == 0 {
                theme.border_strong
            } else {
                theme.border
            },
        ));
        let value = low + (high - low) * fraction;
        paint_label(
            &format_value(value),
            point(gutter_left + px(4.0), y - px(7.0)),
            theme.fg_dim,
            window,
            cx,
        );
    }
}

/// The time axis: the window's span at the left and "now" at the right, or with
/// [`ChartOptions::labels`] absolute times at round ticks.
fn paint_time_labels(
    plot: Bounds<Pixels>,
    frame: &Frame,
    theme: &Theme,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(labels) = &frame.options.labels {
        let width = f64::from(f32::from(plot.size.width));
        let step = tick_step(frame.window_ms, width);
        let offset = frame.options.zone_offset_ms;
        let since = frame.since();
        let mut at = ((since + offset) / step).ceil() * step - offset;
        let mut last_right = f32::NEG_INFINITY;
        while at <= frame.now_ms {
            let x = plot.left() + plot.size.width * ((at - since) / frame.window_ms) as f32;
            let text = shape(&labels(at, step), theme.fg_dim, MONO, window);
            let left = (x - text.width * 0.5)
                .max(plot.left())
                .min(plot.right() - text.width);
            if f32::from(left) > last_right + 8.0 {
                window.paint_quad(fill(
                    Bounds::new(point(x, plot.bottom()), size(px(1.0), px(3.0))),
                    theme.border_strong,
                ));
                let _ = text.paint(point(left, plot.bottom() + px(4.0)), px(14.0), window, cx);
                last_right = f32::from(left + text.width);
            }
            at += step;
        }
        return;
    }
    paint_label(
        &format_span(frame.window_ms),
        point(plot.left(), plot.bottom() + px(4.0)),
        theme.fg_dim,
        window,
        cx,
    );
    let now = shape("now", theme.fg_dim, MONO, window);
    let _ = now.paint(
        point(plot.right() - now.width, plot.bottom() + px(4.0)),
        px(14.0),
        window,
        cx,
    );
}

/// Round tick intervals for an absolute time axis, in ms.
const TICKS: [f64; 22] = [
    1e3, 2e3, 5e3, 1e4, 15e3, 3e4, 6e4, 12e4, 3e5, 6e5, 9e5, 18e5, 36e5, 72e5, 108e5, 216e5, 432e5,
    864e5, 1728e5, 6048e5, 12096e5, 2592e6,
];

/// The smallest round interval that keeps ticks about 110 px apart on a plot `width_px` wide.
pub fn tick_step(window_ms: f64, width_px: f64) -> f64 {
    let wanted = (width_px / 110.0).max(1.0);
    TICKS
        .into_iter()
        .find(|step| window_ms / step <= wanted)
        .unwrap_or(TICKS[TICKS.len() - 1])
}

fn stroke(
    series: &Series,
    since: f64,
    until: f64,
    to_point: &impl Fn(f64, f64) -> Point<Pixels>,
    width: Pixels,
    window: &mut Window,
) {
    let samples = series.history.samples.borrow();
    let mut builder = PathBuilder::stroke(width);
    let mut dashes = Dashes::new(series.dashed);
    let mut drawing = false;
    let mut segments = 0;
    let mut previous: Option<Point<Pixels>> = None;
    for (at, value) in samples
        .iter()
        .skip_while(|(at, _)| *at < since)
        .take_while(|(at, _)| *at <= until)
    {
        let value = series.map(*value);
        if !value.is_finite() {
            drawing = false;
            continue;
        }
        let next = to_point(*at, value);
        if drawing && let Some(previous) = previous {
            if series.stepped {
                let corner = point(next.x, previous.y);
                dashes.line(&mut builder, previous, corner);
                dashes.line(&mut builder, corner, next);
            } else {
                dashes.line(&mut builder, previous, next);
            }
            segments += 1;
        } else {
            builder.move_to(next);
            dashes.start();
            drawing = true;
        }
        previous = Some(next);
    }
    if segments == 0 {
        // A lone sample still shows where the value is.
        if let Some(previous) = previous {
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(previous.x - px(2.0), previous.y - px(2.0)),
                        size(px(4.0), px(4.0)),
                    ),
                    series.color,
                )
                .corner_radii(px(2.0)),
            );
        }
        return;
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, series.color);
    }
}

/// Draws lines solid, or dashed (5 px on, 4 px off) across segments.
struct Dashes {
    dashed: bool,
    /// Distance into the current dash pattern.
    phase: f32,
}

impl Dashes {
    const ON: f32 = 5.0;
    const PERIOD: f32 = 9.0;

    fn new(dashed: bool) -> Self {
        Self { dashed, phase: 0.0 }
    }

    fn start(&mut self) {
        self.phase = 0.0;
    }

    fn line(&mut self, builder: &mut PathBuilder, from: Point<Pixels>, to: Point<Pixels>) {
        if !self.dashed {
            builder.line_to(to);
            return;
        }
        let (dx, dy) = (f32::from(to.x - from.x), f32::from(to.y - from.y));
        let length = dx.hypot(dy);
        if length <= f32::EPSILON {
            return;
        }
        let mut done = 0.0;
        while done < length {
            let on = self.phase < Self::ON;
            let left = if on {
                Self::ON - self.phase
            } else {
                Self::PERIOD - self.phase
            };
            let step = left.min(length - done);
            let end = done + step;
            let at = |d: f32| point(from.x + px(dx * d / length), from.y + px(dy * d / length));
            if on {
                builder.move_to(at(done));
                builder.line_to(at(end));
            }
            done = end;
            self.phase = (self.phase + step) % Self::PERIOD;
        }
        builder.move_to(to);
    }
}

fn shape(text: &str, color: Hsla, family: &'static str, window: &mut Window) -> ShapedLine {
    let text: SharedString = text.to_owned().into();
    let run = TextRun {
        len: text.len(),
        font: font(family),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, FONT_CAPTION, &[run], None)
}

fn paint_text(
    text: &str,
    origin: Point<Pixels>,
    color: Hsla,
    family: &'static str,
    window: &mut Window,
    cx: &mut App,
) {
    let line = shape(text, color, family, window);
    let _ = line.paint(origin, px(14.0), window, cx);
}

fn paint_label(text: &str, origin: Point<Pixels>, color: Hsla, window: &mut Window, cx: &mut App) {
    paint_text(text, origin, color, MONO, window, cx);
}

fn format_span(window_ms: f64) -> String {
    let seconds = window_ms / 1000.0;
    if seconds >= 120.0 {
        format!("-{:.0} min", seconds / 60.0)
    } else {
        format!("-{seconds:.0} s")
    }
}

/// A small line of recent values, scaled to its own range.
pub fn sparkline(
    history: Rc<History>,
    color: Hsla,
    now_ms: f64,
    window_ms: f64,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let since = now_ms - window_ms;
            let Some((low, high)) = history.range(since) else {
                return;
            };
            let (low, high) = value_scale(low, high);
            let to_point = |at: f64, value: f64| -> Point<Pixels> {
                let x = ((at - since) / window_ms).clamp(0.0, 1.0);
                let y = ((value - low) / (high - low)).clamp(0.0, 1.0);
                point(
                    bounds.left() + bounds.size.width * x as f32,
                    bounds.bottom() - px(1.0) - (bounds.size.height - px(2.0)) * y as f32,
                )
            };
            let series = Series::new(SharedString::default(), color, history.clone());
            stroke(&series, since, now_ms, &to_point, px(1.5), window);
            if let Some((at, value)) = history.latest().filter(|(at, _)| *at >= since) {
                paint_dot(to_point(at, value), px(5.0), color, window);
            }
        },
    )
    .size_full()
}

/// A filled circle on a line's latest sample.
fn paint_dot(at: Point<Pixels>, diameter: Pixels, color: Hsla, window: &mut Window) {
    let radius = diameter * 0.5;
    window.paint_quad(
        fill(
            Bounds::new(
                point(at.x - radius, at.y - radius),
                size(diameter, diameter),
            ),
            color,
        )
        .corner_radii(radius),
    );
}

/// One point's recent values over three quiet rules, the area under the line tinted and its
/// latest sample marked. It draws no labels: the caller puts the scale ([`value_scale`] of the
/// range) and the times around it.
pub fn area_chart(series: Series, now_ms: f64, window_ms: f64, cx: &App) -> impl IntoElement {
    let rule = theme(cx).border;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let since = now_ms - window_ms;
            for share in [0.0, 0.5, 1.0] {
                let y = bounds.top() + (bounds.size.height - px(1.0)) * share;
                window.paint_quad(fill(
                    Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.0))),
                    rule,
                ));
            }
            let Some((low, high)) = series.range(since, now_ms) else {
                return;
            };
            let (low, high) = value_scale(low, high);
            // The dot on the newest sample stays inside.
            let width = bounds.size.width - px(4.0);
            let to_point = |at: f64, value: f64| -> Point<Pixels> {
                let x = ((at - since) / window_ms).clamp(0.0, 1.0);
                let y = ((value - low) / (high - low)).clamp(0.0, 1.0);
                point(
                    bounds.left() + width * x as f32,
                    bounds.bottom() - bounds.size.height * y as f32,
                )
            };
            paint_area(&series, since, now_ms, bounds.bottom(), &to_point, window);
            stroke(&series, since, now_ms, &to_point, px(2.0), window);
            if let Some((at, value)) = series.history.latest()
                && at >= since
                && value.is_finite()
            {
                paint_dot(
                    to_point(at, series.map(value)),
                    px(8.0),
                    series.color,
                    window,
                );
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_drops_oldest_beyond_capacity() {
        let history = History::new(3);
        for index in 0..5 {
            history.push(f64::from(index), f64::from(index) * 10.0);
        }
        assert_eq!(history.len(), 3);
        assert_eq!(history.range(0.0), Some((20.0, 40.0)));
        assert_eq!(history.range(4.0), Some((40.0, 40.0)));
    }

    #[test]
    fn flat_and_broken_data_still_get_a_usable_scale() {
        let (low, high) = value_scale(5.0, 5.0);
        assert!(low < 5.0 && high > 5.0);
        assert_eq!(value_scale(f64::NAN, 1.0), (0.0, 1.0));
        let history = History::new(4);
        history.push(0.0, f64::NAN);
        assert_eq!(history.range(0.0), None);
    }

    #[test]
    fn comparable_series_share_an_axis() {
        assert!(!needs_lanes(&[]));
        assert!(!needs_lanes(&[(56_000.0, 57_000.0)]));
        // Temperature beside frequency: same order of magnitude.
        assert!(!needs_lanes(&[(45.0, 46.5), (49.9, 50.1)]));
    }

    #[test]
    fn far_apart_series_get_lanes() {
        // Watts beside hertz.
        assert!(needs_lanes(&[(56_000.0, 57_000.0), (49.9, 50.1)]));
        // A 0/1 flag beside a pressure in the thousands.
        assert!(needs_lanes(&[(0.0, 1.0), (700.0, 760.0)]));
    }

    #[test]
    fn history_grows_only_as_samples_arrive() {
        let history = History::new(1800);
        assert_eq!(history.samples.borrow().capacity(), 0);
        history.push(0.0, 1.0);
        assert!(history.samples.borrow().capacity() < 1800);
    }

    #[test]
    fn histories_answer_the_value_in_force() {
        let history = History::new(10);
        for (at, value) in [(10.0, 1.0), (20.0, 2.0), (30.0, 3.0)] {
            history.push(at, value);
        }
        assert_eq!(history.value_at(5.0), None);
        assert_eq!(history.value_at(10.0), Some((10.0, 1.0)));
        assert_eq!(history.value_at(25.0), Some((20.0, 2.0)));
        assert_eq!(history.between(15.0, 30.0), vec![(20.0, 2.0), (30.0, 3.0)]);
        assert_eq!(history.range_between(0.0, 20.0), Some((1.0, 2.0)));
        history.set_capacity(2);
        assert_eq!(history.len(), 2);
        history.replace([(1.0, 9.0), (2.0, 8.0), (3.0, 7.0)]);
        assert_eq!(history.between(0.0, 10.0), vec![(2.0, 8.0), (3.0, 7.0)]);
        let scaled = Series {
            scale: 10.0,
            offset: 1.0,
            ..Series::new("x", gpui::black(), history)
        };
        assert_eq!(scaled.value_at(2.5), Some(81.0));
        assert_eq!(scaled.range(0.0, 10.0), Some((71.0, 81.0)));
    }

    #[test]
    fn a_compared_series_shares_its_lane() {
        let line = |lane| Series {
            lane,
            ..Series::new("x", gpui::black(), History::new(4))
        };
        let series = vec![line(Some(0)), line(None), line(None), line(Some(0))];
        assert_eq!(lane_groups(&series), vec![vec![0, 3], vec![1], vec![2]]);
    }

    #[test]
    fn time_ticks_stay_readable() {
        // An hour on 1100 px: ten ticks at most, so ten minutes apart.
        assert_eq!(tick_step(3_600_000.0, 1100.0), 600_000.0);
        // Thirty days on 1100 px: three days is not round, so a week.
        assert_eq!(tick_step(30.0 * 86_400_000.0, 1100.0), 6048e5);
        assert_eq!(tick_step(10_000.0, 1100.0), 1000.0);
    }

    #[test]
    fn short_charts_fall_back_to_a_shared_axis() {
        // Two lanes need the time strip, one gap and two minimum lanes.
        let two = TIME_STRIP + LANE_GAP + 2.0 * MIN_LANE_HEIGHT;
        assert!(lanes_fit(2, two));
        assert!(!lanes_fit(2, two - 1.0));
        // Twenty series in a 300 px pane would overflow it.
        assert!(!lanes_fit(20, 300.0));
        assert!(!lanes_fit(0, 1000.0));
    }
}
