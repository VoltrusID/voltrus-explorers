//! The live table of a session's points.

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, Pixels, SharedString, UniformListScrollHandle, div,
    px, uniform_list,
};
use vt_app_core::{ConnectionId, PaneId};
use vt_protocol::{PointInfo, Quality, Reading};
use vt_ui::Icon;
use vt_ui::chart::{format_value, sparkline};
use vt_ui::components::{IconButton, pill, truncated, truncated_with_tooltip};
use vt_ui::theme::*;

use super::clock;
use crate::model::AppModel;
use crate::model::live::Live;

/// Narrowest the address column gets (Modicon addresses), and widest (long
/// S7 addresses such as `DB100.DBX20.7`); in between it fits the longest.
const ADDRESS: f32 = 64.0;
const ADDRESS_MAX: f32 = 112.0;
/// Advance of one character of the small mono face.
const MONO_SMALL_CHAR: f32 = 7.0;
/// The name's width before any optional column is claimed, the width it keeps
/// before the type, sparkline and raw words come in, and the least it shrinks
/// to in the narrowest panes.
const NAME_MIN: f32 = 120.0;
const NAME_COMFORT: f32 = 180.0;
const NAME_FLOOR: f32 = 48.0;
const TYPE: f32 = 64.0;
const VALUE: f32 = 140.0;
/// The unit beside a value in the full column, so the digits line up.
const UNIT: f32 = 44.0;
/// Rows of the table.
const ROW: Pixels = px(38.0);
/// The value column of a pane too narrow for the address beside a full one.
const VALUE_NARROW: f32 = 88.0;
const RAW: f32 = 112.0;
const SPARK: f32 = 96.0;
/// Watch and trend, 22 px each; simulators that hold values add a third.
const ACTIONS: f32 = 52.0;
const ACTIONS_HOLD: f32 = 76.0;

/// Rows of a wide pane stand this far in, so the selected one is a rounded bar.
const INSET: f32 = 8.0;

/// Which optional columns fit the pane. They drop in order: raw words, the
/// sparkline, the type, the row actions (the inspector has them too), then
/// the address. The name and the value always show.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Columns {
    raw: bool,
    spark: bool,
    data_type: bool,
    actions: bool,
    /// Width left for the name.
    name: f32,
    /// Width of the address column, if it shows.
    address: Option<f32>,
    /// Width of the value column.
    value: f32,
    /// Width of the row actions, if they show.
    actions_width: f32,
}

impl Columns {
    fn fitting(pane_width: f32, address: f32, holds: bool) -> Self {
        let actions_width = if holds { ACTIONS_HOLD } else { ACTIONS };
        let gap = f32::from(SPACE_5);
        let inner = pane_width - 2.0 * f32::from(SPACE_7);
        let mut value = VALUE;
        let mut room = inner - NAME_MIN - gap - value;
        // A narrow pane trims the value column before giving up the address.
        if room < address + gap {
            value = VALUE_NARROW;
            room += VALUE - VALUE_NARROW;
        }
        let take = |room: &mut f32, width: f32| {
            let fits = *room >= width + gap;
            if fits {
                *room -= width + gap;
            }
            fits
        };
        // Claimed in the reverse of the drop order.
        let show_address = take(&mut room, address);
        let actions = show_address && take(&mut room, actions_width);
        // The rest only once the name keeps a comfortable width.
        let mut spare = room - (NAME_COMFORT - NAME_MIN);
        let data_type = actions && take(&mut spare, TYPE);
        let spark = data_type && take(&mut spare, SPARK);
        let raw = spark && take(&mut spare, RAW);
        let claimed = [(data_type, TYPE), (spark, SPARK), (raw, RAW)]
            .iter()
            .filter(|(shown, _)| *shown)
            .map(|(_, width)| width + gap)
            .sum::<f32>();
        Self {
            raw,
            spark,
            data_type,
            actions,
            name: (NAME_MIN + room - claimed).max(NAME_FLOOR),
            address: show_address.then_some(address),
            value,
            actions_width,
        }
    }
}

/// `holds`: the session can pin values (a template simulator), so rows get a
/// hold button.
#[allow(clippy::too_many_arguments)]
pub fn render(
    pane: PaneId,
    connection: ConnectionId,
    live: &Live,
    holds: bool,
    pane_width: f32,
    scroll: UniformListScrollHandle,
    register_map: Option<crate::model::register_map::AiAccess>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let find_map = register_map
        .filter(|_| pane_width >= 360.0)
        .and_then(|access| {
            super::register_map::button(
                "points-find-register-map",
                access,
                move |model, window, cx| model.find_register_map(connection, window, cx),
                cx,
            )
        });
    let longest = live
        .points
        .iter()
        .map(|point| point.address.chars().count())
        .max()
        .unwrap_or(0);
    #[allow(clippy::cast_precision_loss)]
    let address = (longest as f32 * MONO_SMALL_CHAR).clamp(ADDRESS, ADDRESS_MAX);
    let roomy = pane_width >= super::pane::PAGE;
    let mut columns = Columns::fitting(
        if roomy {
            pane_width - 2.0 * INSET
        } else {
            pane_width
        },
        address,
        holds,
    );
    // Protocols that report values, not words, leave the raw column's room to the names.
    let words = |(index, reading): (usize, &Reading)| {
        !reading.raw_words().is_empty()
            || u32::try_from(index).is_ok_and(|point| live.payload(point).is_some())
    };
    if columns.raw && !live.readings.iter().enumerate().any(words) {
        columns.raw = false;
        columns.name += RAW + f32::from(SPACE_5);
    }
    let count = live.points.len();
    let bad = live
        .readings
        .iter()
        .filter(|reading| reading.quality == Quality::Bad)
        .count();

    let map_offered = find_map.is_some();
    let summary = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(30.0))
        .px(SPACE_7)
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .text_color(theme.fg_muted)
        .whitespace_nowrap()
        .child(format!("{count} points"))
        .when(bad > 0, |this| {
            this.child(pill(format!("{bad} bad"), theme.danger))
        })
        .child(div().flex_1())
        .when_some(find_map, |this, button| this.child(button))
        .when(live.last_frame_ms > 0, |this| {
            this.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(MONO)
                    .text_color(theme.fg_dim)
                    .child(truncated(if columns.data_type {
                        format!("updated {}", clock(live.last_frame_ms))
                    } else {
                        clock(live.last_frame_ms)
                    })),
            )
        });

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
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(36.0))
        .px(SPACE_7)
        .when(roomy, |this| this.mx(px(INSET)))
        .text_size(FONT_SMALL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.fg_dim)
        .when_some(columns.address, |this, address| {
            this.child(heading(Some(address), "Address"))
        })
        .child(heading(None, "Name"))
        .when(columns.data_type, |this| {
            this.child(heading(Some(TYPE), "Type"))
        })
        .child(
            heading(Some(columns.value), "Value")
                .text_right()
                .when(columns.value >= VALUE, |this| this.pr(px(UNIT) + SPACE_3)),
        )
        .when(columns.raw, |this| this.child(heading(Some(RAW), "Raw")))
        .when(columns.spark, |this| {
            this.child(heading(Some(SPARK), "Last minute"))
        })
        .when(columns.actions, |this| {
            this.child(div().w(px(columns.actions_width)).flex_none())
        });

    let list = uniform_list(
        ElementId::NamedInteger("points".into(), pane.0),
        count,
        cx.processor(
            move |model: &mut AppModel, range: std::ops::Range<usize>, _, cx| {
                let theme = vt_ui::theme::theme(cx).clone();
                let Some(live) = model.live.get(&connection) else {
                    return Vec::new();
                };
                let trend = live.trend_points();
                let watch = &model.workspace.watch;
                range
                    .filter_map(|index| {
                        let point = u32::try_from(index).ok()?;
                        let (info, reading) = live.point(point)?;
                        let row_state = RowState {
                            point,
                            connection,
                            holds,
                            roomy,
                            columns,
                            trend: trend.iter().position(|candidate| *candidate == point),
                            watched: watch.find(connection, &info.name, &info.address).is_some(),
                        };
                        Some(row(live, info, reading, row_state, &theme, cx))
                    })
                    .collect::<Vec<_>>()
            },
        ),
    )
    .track_scroll(scroll)
    .flex_1();

    div()
        .flex()
        .flex_col()
        .size_full()
        .when(bad > 0 || map_offered || !roomy, |this| this.child(summary))
        .child(header)
        .child(list)
        .into_any_element()
}

/// Where a row sits and how it relates to the trend.
struct RowState {
    point: u32,
    connection: ConnectionId,
    holds: bool,
    roomy: bool,
    columns: Columns,
    /// Index among the trended points, if this one is trended.
    trend: Option<usize>,
    /// On the watch list.
    watched: bool,
}

fn row(
    live: &Live,
    info: &PointInfo,
    reading: Reading,
    state: RowState,
    theme: &Theme,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let RowState {
        point,
        connection,
        holds,
        roomy,
        columns,
        trend,
        watched,
    } = state;
    let selected = live.selected == Some(point);
    let trended = trend.is_some();
    let locked = live.locked.contains(&point);
    let good = reading.quality == Quality::Good;
    // Message protocols show what arrived; the others the words on the wire.
    let raw = match live.payload(point) {
        Some(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
        None => reading
            .raw_words()
            .iter()
            .map(|word| format!("{word:04X}"))
            .collect::<Vec<_>>()
            .join(" "),
    };
    let trend_color = theme.series(trend.unwrap_or(0));
    let hover = theme.hover;
    let group: SharedString = format!("point-{point}").into();

    let cells = div()
        .id(ElementId::NamedInteger("point".into(), u64::from(point)))
        .flex()
        .w_full()
        .items_center()
        .gap(SPACE_5)
        .group(group.clone())
        .h_full()
        .px(SPACE_7)
        .when(roomy, |this| this.rounded(RADIUS_LG))
        .cursor_pointer()
        .when(selected, |this| this.bg(theme.selected))
        .when(!selected, |this| this.hover(move |style| style.bg(hover)))
        .on_click(cx.listener(move |model, _, _, cx| model.select_point(connection, point, cx)))
        .when_some(columns.address, |this, address| {
            this.child(
                truncated_with_tooltip("address", info.address.clone())
                    .w(px(address))
                    .flex_none()
                    .font_family(MONO)
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted),
            )
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(SPACE_3)
                .overflow_hidden()
                .child(
                    truncated_with_tooltip("name", info.name.clone())
                        .flex_shrink()
                        .w(px(if locked {
                            columns.name - f32::from(ICON_SM + SPACE_3)
                        } else {
                            columns.name
                        }))
                        .when(selected, |this| this.font_weight(FontWeight::SEMIBOLD)),
                )
                .when(locked, |this| {
                    this.child(vt_ui::icon(Icon::Lock, ICON_SM, theme.warning))
                }),
        )
        .when(columns.data_type, |this| {
            this.child(
                div()
                    .w(px(TYPE))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(FONT_CAPTION)
                    .text_color(theme.fg_dim)
                    .child(info.data_type.clone()),
            )
        })
        .child(
            div()
                .w(px(columns.value))
                .flex_none()
                // On and off end where the numbers do.
                .when(columns.value >= VALUE && (info.boolean || !good), |this| {
                    this.pr(px(UNIT) + SPACE_2)
                })
                .flex()
                .justify_end()
                .items_center()
                .gap(SPACE_2)
                .whitespace_nowrap()
                .overflow_hidden()
                .child(value(
                    info,
                    reading,
                    live.payload(point),
                    columns.value >= VALUE,
                    theme,
                )),
        )
        .when(columns.raw, |this| {
            this.child(
                div()
                    .w(px(RAW))
                    .flex_none()
                    .overflow_hidden()
                    .font_family(MONO)
                    .text_size(FONT_CAPTION)
                    .text_color(theme.fg_dim)
                    .child(truncated(if good { raw } else { String::new() })),
            )
        })
        .when(columns.spark, |this| {
            this.child(div().w(px(SPARK)).h(px(20.0)).flex_none().when_some(
                live.history(point).cloned(),
                |this, history| {
                    #[allow(clippy::cast_precision_loss)]
                    let now = live.last_frame_ms as f64;
                    this.child(sparkline(
                        history,
                        if !good {
                            theme.danger
                        } else if trended {
                            trend_color
                        } else if selected {
                            theme.accent
                        } else {
                            theme.fg_dim
                        },
                        now,
                        60_000.0,
                    ))
                },
            ))
        })
        .when(columns.actions, |this| {
            this.child(
                div()
                    .w(px(columns.actions_width))
                    .flex_none()
                    .flex()
                    .justify_end()
                    // Quiet until the row is under the mouse or in use.
                    .when(!(selected || locked || watched || trended), |this| {
                        this.opacity(0.35)
                            .group_hover(group, |style| style.opacity(1.0))
                    })
                    .when(holds, |this| {
                        this.child(
                            IconButton::new(
                                ElementId::NamedInteger("lock".into(), u64::from(point)),
                                if locked { Icon::Lock } else { Icon::LockOpen },
                            )
                            .size(px(22.0))
                            .color(if locked { theme.warning } else { theme.fg_dim })
                            .tooltip(if locked {
                                "Release: let it drift"
                            } else {
                                "Hold this value"
                            })
                            .on_click(cx.listener(
                                move |model, _, _, cx| {
                                    cx.stop_propagation();
                                    model.toggle_lock(connection, point, cx);
                                },
                            )),
                        )
                    })
                    .child(
                        IconButton::new(
                            ElementId::NamedInteger("watch".into(), u64::from(point)),
                            Icon::Eye,
                        )
                        .size(px(22.0))
                        .color(if watched { theme.accent } else { theme.fg_dim })
                        .tooltip(if watched {
                            "Remove from the watch list"
                        } else {
                            "Add to the watch list"
                        })
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.stop_propagation();
                            model.toggle_watch(connection, point, cx);
                        })),
                    )
                    .child(
                        IconButton::new(
                            ElementId::NamedInteger("trend".into(), u64::from(point)),
                            Icon::ChartLine,
                        )
                        .size(px(22.0))
                        .color(if trended { trend_color } else { theme.fg_dim })
                        .tooltip(if trended {
                            "Remove from trend"
                        } else {
                            "Add to trend"
                        })
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.stop_propagation();
                            model.toggle_trend(connection, point, cx);
                        })),
                    ),
            )
        });
    div()
        .w_full()
        .h(ROW)
        .when(roomy, |this| this.px(px(INSET)))
        .border_b_1()
        .border_color(if selected && roomy {
            gpui::transparent_black()
        } else {
            theme.border.alpha(0.5)
        })
        .child(cells)
        .into_any_element()
}

/// A reading as the table shows it: `ON`/`OFF` for bits, the number with its
/// unit otherwise, the message for text values (MQTT), a dash when the read
/// failed.
fn value(
    info: &PointInfo,
    reading: Reading,
    text: Option<&str>,
    unit_column: bool,
    theme: &Theme,
) -> AnyElement {
    if let Some(text) = text.filter(|_| reading.quality == Quality::Good && reading.value.is_nan())
    {
        return truncated_with_tooltip("value", text.lines().next().unwrap_or_default().to_owned())
            .font_family(MONO)
            .text_color(theme.fg_muted)
            .into_any_element();
    }
    if reading.quality == Quality::Bad || !reading.value.is_finite() {
        return div()
            .flex()
            .items_center()
            .gap(SPACE_2)
            .text_color(theme.danger)
            .child(vt_ui::icon(Icon::CircleAlert, ICON_SM, theme.danger))
            .child(div().font_family(MONO).child("—"))
            .into_any_element();
    }
    if let Some(name) = info.state_name(reading.value) {
        return div()
            .flex()
            .min_w_0()
            .items_baseline()
            .gap(SPACE_2)
            .child(truncated_with_tooltip("state", name.to_owned()).font_weight(FontWeight::MEDIUM))
            .child(
                div()
                    .flex_none()
                    .font_family(MONO)
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .child(format_value(reading.value)),
            )
            .into_any_element();
    }
    if info.boolean {
        let on = reading.value != 0.0;
        return pill(
            if on { "ON" } else { "OFF" },
            if on { theme.success } else { theme.fg_dim },
        )
        .into_any_element();
    }
    div()
        .flex()
        .items_baseline()
        .gap(SPACE_2)
        .child(
            div()
                .font_family(MONO)
                .font_weight(FontWeight::SEMIBOLD)
                .child(format_value(reading.value)),
        )
        .when(unit_column || !info.unit.is_empty(), |this| {
            this.child(
                div()
                    .when(unit_column, |this| this.w(px(UNIT)).flex_none().pl(SPACE_1))
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .relative()
                    .top(px(-1.0))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(info.unit.clone()),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_pane_drops_the_address_before_the_name() {
        // A two-pane split beside the sidebar and the inspector.
        let columns = Columns::fitting(238.0, ADDRESS, false);
        assert_eq!(columns.address, None);
        assert!(!columns.actions && !columns.data_type);
        assert!(columns.name >= 80.0, "name kept {}", columns.name);
        let inner = 238.0 - 2.0 * f32::from(SPACE_7);
        assert!(columns.name + f32::from(SPACE_5) + columns.value <= inner + 0.5);
    }

    #[test]
    fn a_half_pane_keeps_address_name_and_value() {
        let columns = Columns::fitting(388.0, ADDRESS, false);
        assert_eq!(columns.address, Some(ADDRESS));
        assert_eq!(columns.value, VALUE);
        assert!(columns.name >= NAME_MIN);
    }

    #[test]
    fn the_type_waits_until_the_name_is_comfortable() {
        // An OPC UA table beside its browser: long addresses.
        let columns = Columns::fitting(546.0, ADDRESS_MAX, false);
        assert!(columns.actions);
        assert!(!columns.data_type);
        assert!(columns.name >= NAME_COMFORT);
    }

    #[test]
    fn a_wide_pane_shows_every_column() {
        let columns = Columns::fitting(1400.0, ADDRESS, false);
        assert!(columns.raw && columns.spark && columns.data_type && columns.actions);
        assert!(columns.name >= NAME_COMFORT);
    }

    #[test]
    fn the_columns_never_overflow_the_pane() {
        let gap = f32::from(SPACE_5);
        for (width, holds) in (200..1600)
            .step_by(7)
            .flat_map(|width| [(width, false), (width, true)])
        {
            #[allow(clippy::cast_precision_loss)]
            let width = width as f32;
            let c = Columns::fitting(width, ADDRESS_MAX, holds);
            let used = c.address.map_or(0.0, |a| a + gap)
                + c.name
                + gap
                + c.value
                + [
                    (c.data_type, TYPE),
                    (c.spark, SPARK),
                    (c.raw, RAW),
                    (c.actions, c.actions_width),
                ]
                .iter()
                .filter(|(shown, _)| *shown)
                .map(|(_, w)| w + gap)
                .sum::<f32>();
            let inner = width - 2.0 * f32::from(SPACE_7);
            assert!(
                used <= inner.max(c.name + gap + c.value) + 0.5,
                "{width}: {used} > {inner}"
            );
        }
    }
}
