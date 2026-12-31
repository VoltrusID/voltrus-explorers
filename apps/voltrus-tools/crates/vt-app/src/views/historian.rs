//! Historian views: the tag picker beside the picked tags, the trend in range mode (range bar,
//! chart with cursor and drag-to-zoom, table below), compare with a live point, and the device view.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, MouseButton, MouseMoveEvent, SharedString,
    UniformListScrollHandle, div, px, uniform_list,
};
use vt_app_core::{ConnectionId, PaneId};
use vt_protocol::{HistorianTag, HistorianTags, HistorianType, SessionState};
use vt_ui::Icon;
use vt_ui::chart::{ChartOptions, Series, format_value, trend_chart_with};
use vt_ui::components::{
    Button, IconButton, Segment, checkbox, empty_state, pill, section_label, segmented, truncated,
};
use vt_ui::theme::*;

use super::points;
use crate::model::AppModel;
use crate::model::historian::{
    COMMUNITY_TAGS, HistorianState, PRO_TAGS, Preset, ReadKind, ReadMode, STEPS, TreeRow,
    local_time, tick_label, zone_label, zone_offset_ms,
};
use crate::model::live::Live;

const ROW: f32 = 24.0;
const INDENT: f32 = 14.0;
const PICKER_WIDE: f32 = 290.0;
const PICKER_NARROW: f32 = 230.0;
/// The table of picked tags needs this much beside the picker.
const TABLE_MIN: f32 = 360.0;

/// A historian's points: the tag picker on the left, the picked tags with their latest values.
pub fn points(
    model: &AppModel,
    pane: PaneId,
    connection: ConnectionId,
    live: &Live,
    pane_width: f32,
    scroll: UniformListScrollHandle,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let width = if pane_width - PICKER_NARROW < TABLE_MIN {
        pane_width
    } else if pane_width < 900.0 {
        PICKER_NARROW
    } else {
        PICKER_WIDE
    };
    let picker = picker(model, pane, connection, width, cx);
    if width >= pane_width {
        return div().flex().size_full().child(picker).into_any_element();
    }
    let table: AnyElement = if live.points.is_empty() {
        empty_state(
            Icon::Database,
            "No tags picked",
            "Pick tags on the left: their latest stored values show here, and the Trend view charts their history.",
            Vec::new(),
            cx,
        )
        .into_any_element()
    } else {
        points::render(
            pane,
            connection,
            live,
            false,
            pane_width - width,
            scroll,
            None,
            cx,
        )
    };
    div()
        .flex()
        .size_full()
        .child(picker)
        .child(div().flex_1().min_w_0().h_full().child(table))
        .into_any_element()
}

/// One row of the picker's list.
#[derive(Clone)]
enum PickRow {
    Folder {
        path: String,
        name: String,
        depth: usize,
        open: bool,
    },
    Tag {
        tag: HistorianTag,
        name: String,
        depth: usize,
    },
    Note(String),
}

fn picker_rows(state: &HistorianState, searching: bool) -> Vec<PickRow> {
    if searching {
        return match &state.found {
            None => vec![PickRow::Note("Searching…".into())],
            Some(Err(error)) => vec![PickRow::Note(error.clone())],
            Some(Ok(tags)) if tags.is_empty() => vec![PickRow::Note("No tag matches".into())],
            Some(Ok(tags)) => tags
                .iter()
                .map(|tag| PickRow::Tag {
                    tag: tag.clone(),
                    name: if tag.retired {
                        format!("{} (retired)", tag.path)
                    } else {
                        tag.path.clone()
                    },
                    depth: 0,
                })
                .collect(),
        };
    }
    match &state.browse {
        None => vec![PickRow::Note("Reading the tags…".into())],
        Some(Err(error)) => vec![PickRow::Note(error.clone())],
        Some(Ok(HistorianTags::TooMany { count })) => vec![PickRow::Note(format!(
            "{count} tags: too many to list. Search to find them."
        ))],
        Some(Ok(HistorianTags::Tags { tags })) if tags.is_empty() => {
            vec![PickRow::Note("No tags stored".into())]
        }
        Some(Ok(HistorianTags::Tags { .. })) => state
            .tree()
            .iter()
            .map(|row| match row {
                TreeRow::Folder {
                    path,
                    name,
                    depth,
                    open,
                } => PickRow::Folder {
                    path: path.clone(),
                    name: name.clone(),
                    depth: *depth,
                    open: *open,
                },
                TreeRow::Tag { tag, name, depth } => PickRow::Tag {
                    tag: tag.clone(),
                    name: name.clone(),
                    depth: *depth,
                },
            })
            .collect(),
    }
}

fn picker(
    model: &AppModel,
    pane: PaneId,
    connection: ConnectionId,
    width: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let Some(state) = model.historian.states.get(&connection) else {
        return div().w(px(width)).into_any_element();
    };
    let connected = model
        .live
        .get(&connection)
        .is_some_and(|live| live.state == SessionState::Connected);
    let search = model.historian.search.get(&connection).cloned();
    let searching = search
        .as_ref()
        .is_some_and(|input| !input.read(cx).value().trim().is_empty());
    let pro = model
        .licensing
        .licence
        .allows(vt_store::Feature::HistorianPro);
    let limit = if pro { PRO_TAGS } else { COMMUNITY_TAGS };
    let rows: Rc<Vec<PickRow>> = Rc::new(if connected || state.browse.is_some() {
        picker_rows(state, searching)
    } else {
        vec![PickRow::Note(
            "Connect to read the historian's tags.".into(),
        )]
    });

    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_2)
        .h(px(30.0))
        .pl(SPACE_6)
        .pr(SPACE_3)
        .border_b_1()
        .border_color(theme.border)
        .child(section_label("Tags", cx))
        .child(
            div()
                .text_size(FONT_CAPTION)
                .text_color(theme.fg_dim)
                .child(format!("{} of {limit} picked", state.picked.len())),
        )
        .child(div().flex_1())
        .child(
            IconButton::new(
                ElementId::NamedInteger("historian-sets".into(), pane.0),
                Icon::Layers,
            )
            .active(state.sets_open)
            .tooltip(if pro {
                "Saved tag sets"
            } else {
                "Saved tag sets (Pro)"
            })
            .on_click(cx.listener(move |model, _, _, cx| {
                model.historian_toggle_sets(connection, cx);
            })),
        );

    let count = rows.len();
    let list_rows = rows.clone();
    let list = uniform_list(
        ElementId::NamedInteger("historian-tags".into(), pane.0),
        count,
        cx.processor(move |model: &mut AppModel, range: Range<usize>, _, cx| {
            let theme = vt_ui::theme::theme(cx).clone();
            let Some(state) = model.historian.states.get(&connection) else {
                return Vec::new();
            };
            range
                .filter_map(|index| {
                    let row = list_rows.get(index)?;
                    Some(pick_row(state, connection, index, row, &theme, cx))
                })
                .collect::<Vec<_>>()
        }),
    )
    .flex_1();

    let sets = state.sets_open.then(|| sets_panel(model, connection, cx));

    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .h_full()
        .bg(theme.chrome)
        .border_r_1()
        .border_color(theme.border)
        .child(header)
        .children(search.map(|input| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .px(SPACE_5)
                .py(SPACE_4)
                .border_b_1()
                .border_color(theme.border)
                .child(input)
        }))
        .children(sets)
        .child(div().flex().flex_col().flex_1().min_h_0().child(list))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .min_h(px(30.0))
                .px(SPACE_6)
                .border_t_1()
                .border_color(theme.border)
                .child(checkbox(
                    ElementId::NamedInteger("historian-retired".into(), pane.0),
                    state.include_retired,
                    "Show retired tags",
                    cx.listener(move |model, _, _, cx| {
                        model.historian_toggle_retired(connection, cx);
                    }),
                    cx,
                )),
        )
        .into_any_element()
}

fn pick_row(
    state: &HistorianState,
    connection: ConnectionId,
    index: usize,
    row: &PickRow,
    theme: &Theme,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = ElementId::NamedInteger("historian-row".into(), index as u64);
    let hover = theme.hover;
    match row {
        PickRow::Note(text) => div()
            .debug_selector(|| format!("historian-row-{index}"))
            .id(id)
            .w_full()
            .flex()
            .items_center()
            .h(px(ROW))
            .px(SPACE_6)
            .text_size(FONT_SMALL)
            .text_color(theme.fg_dim)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .child(truncated(text.clone())),
            )
            .into_any_element(),
        PickRow::Folder {
            path,
            name,
            depth,
            open,
        } => {
            let path = path.clone();
            #[allow(clippy::cast_precision_loss)]
            let indent = px(f32::from(SPACE_4) + INDENT * *depth as f32);
            div()
                .debug_selector(|| format!("historian-row-{index}"))
                .id(id)
                .w_full()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .h(px(ROW))
                .pl(indent)
                .pr(SPACE_4)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.historian_toggle_folder(connection, path.clone(), cx);
                }))
                .child(vt_ui::icon(
                    if *open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    ICON_SM,
                    theme.fg_dim,
                ))
                .child(vt_ui::icon(Icon::Folder, ICON_SM, theme.fg_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_size(FONT_SMALL)
                        .child(truncated(name.clone())),
                )
                .into_any_element()
        }
        PickRow::Tag { tag, name, depth } => {
            let picked = state.is_picked(tag);
            let tag = tag.clone();
            #[allow(clippy::cast_precision_loss)]
            let indent = px(f32::from(SPACE_4) + INDENT * *depth as f32 + INDENT);
            let kind = match tag.data_type {
                HistorianType::Int => "int",
                HistorianType::Float => "float",
                HistorianType::Bool => "bool",
                HistorianType::Text => "text",
                HistorianType::Time => "date",
            };
            div()
                .debug_selector(|| format!("historian-row-{index}"))
                .id(id)
                .w_full()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .h(px(ROW))
                .pl(indent)
                .pr(SPACE_4)
                .cursor_pointer()
                .when(picked, |this| this.bg(theme.selected))
                .when(!picked, |this| this.hover(move |style| style.bg(hover)))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.historian_pick(connection, tag.clone(), cx);
                }))
                .child(vt_ui::icon(
                    if picked {
                        Icon::CircleCheck
                    } else {
                        Icon::Plus
                    },
                    ICON_SM,
                    if picked { theme.accent } else { theme.fg_dim },
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_size(FONT_SMALL)
                        .text_color(if name.ends_with("(retired)") {
                            theme.fg_dim
                        } else {
                            theme.fg
                        })
                        .child(truncated(name.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(MONO)
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_dim)
                        .child(kind),
                )
                .into_any_element()
        }
    }
}

/// Saved tag sets: load or delete one, or save the picked tags under a name.
fn sets_panel(
    model: &AppModel,
    connection: ConnectionId,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let sets = match model.workspace.connection(connection).map(|c| &c.spec) {
        Some(vt_protocol::SessionSpec::HistorianClient(spec)) => spec.tag_sets.clone(),
        _ => Vec::new(),
    };
    let target = model.historian.target == Some(connection);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(SPACE_3)
        .px(SPACE_5)
        .py(SPACE_4)
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .child(section_label("Saved tag sets", cx))
        .when(sets.is_empty(), |this| {
            this.child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_dim)
                    .child("None yet: pick tags, name the set and save it."),
            )
        })
        .children(sets.into_iter().enumerate().map(|(index, set)| {
            let hover = theme.hover;
            div()
                .debug_selector(|| format!("historian-set-{index}"))
                .id(ElementId::NamedInteger(
                    "historian-set".into(),
                    index as u64,
                ))
                .flex()
                .items_center()
                .gap(SPACE_3)
                .h(px(ROW))
                .px(SPACE_3)
                .rounded(RADIUS_SM)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.historian_load_set(connection, index, cx);
                }))
                .child(vt_ui::icon(Icon::Layers, ICON_SM, theme.fg_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_size(FONT_SMALL)
                        .child(truncated(format!("{} · {} tags", set.name, set.tags.len()))),
                )
                .child(
                    IconButton::new(
                        ElementId::NamedInteger("historian-set-delete".into(), index as u64),
                        Icon::Trash,
                    )
                    .tooltip("Delete this set")
                    .on_click(cx.listener(move |model, _, _, cx| {
                        cx.stop_propagation();
                        model.historian_delete_set(connection, index, cx);
                    })),
                )
        }))
        .when(target, |this| {
            this.child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_3)
                    .child(div().flex_1().child(model.historian.set_name.clone()))
                    .child(
                        Button::new("historian-save-set", "Save")
                            .compact()
                            .on_click(cx.listener(|model, _, _, cx| model.historian_save_set(cx))),
                    ),
            )
        })
        .into_any_element()
}

/// The trend of a historian connection: a range bar over the chart, the table below.
pub fn trend(
    model: &AppModel,
    pane: PaneId,
    connection: ConnectionId,
    pane_width: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let Some(state) = model.historian.states.get(&connection) else {
        return div().into_any_element();
    };
    if state.picked.is_empty() {
        return empty_state(
            Icon::ChartLine,
            "No tags picked",
            "Pick tags in the Points view: their stored history is charted here, with a table below.",
            Vec::new(),
            cx,
        )
        .into_any_element();
    }
    let target = model.historian.target == Some(connection);

    // ── Range bar ──
    let presets = Preset::ALL
        .into_iter()
        .map(|preset| {
            Segment::new(
                preset.label(),
                state.preset == Some(preset),
                cx.listener(move |model, _, _, cx| model.historian_preset(connection, preset, cx)),
            )
        })
        .collect();
    let range_text: AnyElement = if target {
        div()
            .flex()
            .items_center()
            .gap(SPACE_3)
            .child(
                div()
                    .w(px(138.0))
                    .child(model.historian.range_start.clone()),
            )
            .child(div().text_color(theme.fg_dim).child("→"))
            .child(div().w(px(138.0)).child(model.historian.range_end.clone()))
            .into_any_element()
    } else {
        div()
            .id(ElementId::NamedInteger(
                "historian-range-text".into(),
                pane.0,
            ))
            .px(SPACE_3)
            .py(SPACE_1)
            .rounded(RADIUS_SM)
            .cursor_pointer()
            .hover(|style| style.bg(theme.hover))
            .font_family(MONO)
            .text_size(FONT_SMALL)
            .child(format!(
                "{} → {}",
                local_time(state.start_ms, false),
                if state.follow {
                    "now".to_owned()
                } else {
                    local_time(state.end_ms, false)
                }
            ))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.historian_show_range(connection, cx);
                cx.notify();
            }))
            .into_any_element()
    };
    let pro = model
        .licensing
        .licence
        .allows(vt_store::Feature::HistorianPro);
    let pro_note = |text: &'static str| -> SharedString {
        if pro {
            text.into()
        } else {
            format!("{text} (Pro)").into()
        }
    };
    let range_bar = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(SPACE_4)
        .min_h(px(40.0))
        .px(SPACE_7)
        .py(SPACE_2)
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .child(segmented(
            ElementId::NamedInteger("historian-presets".into(), pane.0),
            presets,
            cx,
        ))
        .child(range_text)
        .child(
            IconButton::new(
                ElementId::NamedInteger("historian-back".into(), pane.0),
                Icon::ChevronLeft,
            )
            .tooltip("One range back")
            .on_click(cx.listener(move |model, _, _, cx| {
                model.historian_step(connection, false, cx);
            })),
        )
        .child(
            IconButton::new(
                ElementId::NamedInteger("historian-forward".into(), pane.0),
                Icon::ChevronRight,
            )
            .tooltip("One range forward")
            .on_click(cx.listener(move |model, _, _, cx| {
                model.historian_step(connection, true, cx);
            })),
        )
        .child(
            Button::new(
                ElementId::NamedInteger("historian-follow".into(), pane.0),
                "Follow",
            )
            .icon(Icon::RefreshCw)
            .compact()
            .when(!state.follow, |button| button.ghost())
            .tooltip(if state.clock_end.is_some() {
                "The demo's clock is stopped for screenshots"
            } else {
                "Keep the end at now and read again as the historian stores"
            })
            .disabled(state.clock_end.is_some())
            .on_click(cx.listener(move |model, _, _, cx| {
                model.historian_toggle_follow(connection, cx);
            })),
        )
        .child(div().flex_1())
        .child(
            Button::new(
                ElementId::NamedInteger("historian-compare".into(), pane.0),
                "Compare with live…",
            )
            .icon(Icon::Activity)
            .compact()
            .ghost()
            .tooltip(pro_note(
                "Put a live point from any open connection on this chart",
            ))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.historian_open_compare(connection, cx);
            })),
        )
        .child(
            Button::new(
                ElementId::NamedInteger("historian-export".into(), pane.0),
                "Export CSV",
            )
            .icon(Icon::Download)
            .compact()
            .ghost()
            .tooltip(pro_note(
                "Write the picked tags over this range to a CSV file",
            ))
            .on_click(cx.listener(move |model, _, _, cx| model.historian_export(connection, cx))),
        );

    // ── Chart ──
    let mut series: Vec<Series> = state
        .picked
        .iter()
        .enumerate()
        .filter(|(index, _)| state.charted_tag(*index))
        // Comparing: the compared tag alone with the live point, on one axis; the other tags stay
        // in the table.
        .filter(|(index, _)| state.compare.as_ref().is_none_or(|c| c.tag == *index))
        .filter_map(|(index, tag)| {
            let history = state.series.get(index)?.clone();
            let label = match &tag.unit {
                Some(unit) if !unit.is_empty() => format!("{} ({unit})", tag.path),
                _ => tag.path.clone(),
            };
            Some(Series {
                // A compared live point joins its tag's lane.
                lane: u32::try_from(index).ok(),
                ..Series::new(label, theme.series(index), history).stepped(matches!(
                    tag.data_type,
                    HistorianType::Int | HistorianType::Bool
                ))
            })
        })
        .collect();
    let compare = state.compare.clone();
    if let Some(compare) = &compare
        && let Some(live) = model.live.get(&compare.source)
        && let (Some((info, _)), Some(history)) =
            (live.point(compare.point), live.history(compare.point))
    {
        let name = model
            .workspace
            .connection(compare.source)
            .map_or_else(String::new, |c| c.name.clone());
        series.push(Series {
            dashed: true,
            scale: compare.scale,
            offset: compare.offset,
            lane: u32::try_from(compare.tag).ok(),
            // A colour of its own: the two lines lie on top of each other when they agree.
            ..Series::new(
                format!("{name} · {} (live)", info.name),
                theme.series(compare.tag + 1),
                history.clone(),
            )
        });
    }
    #[allow(clippy::cast_precision_loss)]
    let (end, span) = (state.end_ms as f64, state.span_ms() as f64);
    let live_end = if state.follow && compare.is_some() {
        // Follow with compare scrolls with the live line.
        #[allow(clippy::cast_precision_loss)]
        let now = state.now_ms() as f64;
        now
    } else {
        end
    };
    let options = ChartOptions {
        stacked: false,
        labels: Some(Rc::new(|at, step| {
            if step <= 1000.0 {
                #[allow(clippy::cast_possible_truncation)]
                local_time(at as i64, true)
            } else {
                tick_label(at, step)
            }
        })),
        zone_offset_ms: zone_offset_ms(),
        cursor: state.cursor,
        selection: state.drag,
        plot: Some(state.plot.clone()),
    };
    let ticker = (state.follow && compare.is_some()).then(|| {
        gpui::canvas(
            |_, window, _| window.request_animation_frame(),
            |_, (), _, _| {},
        )
        .absolute()
        .w(px(0.0))
        .h(px(0.0))
    });
    let legend = series
        .iter()
        .map(|line| {
            let value = line
                .value_at(live_end)
                .map_or_else(|| "—".to_owned(), format_value);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(SPACE_3)
                .px(SPACE_4)
                .h(px(22.0))
                .rounded(RADIUS_MD)
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .whitespace_nowrap()
                .child(if line.dashed {
                    div().w(px(10.0)).h(px(2.0)).bg(line.color)
                } else {
                    div().size(px(8.0)).rounded_full().bg(line.color)
                })
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child(line.label.clone()),
                )
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(FONT_SMALL)
                        .font_weight(FontWeight::MEDIUM)
                        .child(value),
                )
        })
        .collect::<Vec<_>>();
    let status = status_line(state, &theme);
    let chart = div()
        .debug_selector(|| format!("historian-chart-{}", pane.0))
        .id(ElementId::NamedInteger("historian-chart".into(), pane.0))
        .relative()
        .flex_1()
        .min_h(px(120.0))
        .px(SPACE_7)
        .py(SPACE_5)
        .cursor_crosshair()
        .on_mouse_move(cx.listener(move |model, event: &MouseMoveEvent, _, cx| {
            model.historian_pointer(
                connection,
                event.position.x,
                event.pressed_button == Some(MouseButton::Left),
                cx,
            );
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, event: &gpui::MouseDownEvent, _, cx| {
                model.historian_drag_start(connection, event.position.x, cx);
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |model, _, _, cx| model.historian_drag_end(connection, cx)),
        )
        .on_hover(cx.listener(move |model, hovered: &bool, _, cx| {
            if !hovered {
                model.historian_pointer_left(connection, cx);
            }
        }))
        .child(trend_chart_with(
            series,
            live_end,
            if live_end > end {
                span + (live_end - end)
            } else {
                span
            },
            options,
            cx,
        ));

    let compare_panel = compare
        .as_ref()
        .map(|_| compare_panel(model, connection, target, cx));
    let picker = state
        .picking_compare
        .then(|| compare_picker(model, connection, cx));
    let table = state
        .table_open
        .then(|| table(model, pane, connection, pane_width, cx));

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .children(ticker)
        .child(range_bar)
        .child(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(SPACE_3)
                .px(SPACE_7)
                .pt(SPACE_4)
                .children(legend)
                .child(div().flex_1())
                .child(status)
                .when(state.export.is_some(), |this| {
                    this.child(
                        IconButton::new(
                            ElementId::NamedInteger("historian-export-close".into(), pane.0),
                            Icon::X,
                        )
                        .tooltip(
                            if state
                                .export
                                .as_ref()
                                .is_some_and(|job| job.result.is_none())
                            {
                                "Cancel the export"
                            } else {
                                "Dismiss"
                            },
                        )
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.historian_cancel_export(connection, cx);
                        })),
                    )
                }),
        )
        .children(picker)
        .children(compare_panel)
        .child(chart)
        .children(table)
        .into_any_element()
}

/// Progress, an error, or how far Follow is.
fn status_line(state: &HistorianState, theme: &Theme) -> AnyElement {
    let (text, color) = if let Some(job) = &state.export {
        match &job.result {
            None => (
                format!(
                    "Exporting… {} rows (step {} of {})",
                    job.rows,
                    job.progress.0,
                    job.progress.1.max(1)
                ),
                theme.fg_muted,
            ),
            Some(Ok(rows)) => (
                format!("Exported {rows} rows to {}", job.path),
                theme.success,
            ),
            Some(Err(error)) => (format!("Export failed: {error}"), theme.danger),
        }
    } else if let Some(error) = &state.error {
        (error.clone(), theme.danger)
    } else if let Some((kind, (done, total))) = state.running.map(|(_, k)| k).zip(state.progress) {
        let what = match kind {
            ReadKind::Chart => "chart",
            ReadKind::Table => "table",
        };
        (
            format!("Reading the {what}… step {} of {}", done, total.max(1)),
            theme.fg_muted,
        )
    } else {
        (
            format!(
                "{} tag{} · times in {}",
                state.picked.len(),
                if state.picked.len() == 1 { "" } else { "s" },
                zone_label()
            ),
            theme.fg_dim,
        )
    };
    div()
        .min_w_0()
        .max_w(px(520.0))
        .overflow_hidden()
        .text_size(FONT_CAPTION)
        .text_color(color)
        .child(truncated(text))
        .into_any_element()
}

/// A connection to compare with: its id, name and points (index, label).
type Source = (ConnectionId, String, Vec<(u32, String)>);

/// The open connections' points to compare with, by connection.
fn compare_picker(
    model: &AppModel,
    connection: ConnectionId,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let Some(state) = model.historian.states.get(&connection) else {
        return div().into_any_element();
    };
    let tag = state
        .compare
        .as_ref()
        .map(|c| c.tag)
        .or_else(|| (0..state.picked.len()).find(|i| state.charted_tag(*i)))
        .unwrap_or(0);
    let tag_name = state
        .picked
        .get(tag)
        .map_or_else(String::new, |t| t.path.clone());
    let sources: Vec<Source> = model
        .workspace
        .connections
        .iter()
        .filter(|saved| saved.id != connection)
        .filter_map(|saved| {
            let live = model.live.get(&saved.id)?;
            live.session?;
            let points: Vec<(u32, String)> = live
                .points
                .iter()
                .enumerate()
                .filter_map(|(i, point)| {
                    Some((
                        u32::try_from(i).ok()?,
                        if point.unit.is_empty() {
                            point.name.clone()
                        } else {
                            format!("{} ({})", point.name, point.unit)
                        },
                    ))
                })
                .collect();
            (!points.is_empty()).then(|| (saved.id, saved.name.clone(), points))
        })
        .collect();
    let body: Vec<AnyElement> = if sources.is_empty() {
        vec![div()
            .text_size(FONT_SMALL)
            .text_color(theme.fg_dim)
            .child("Open and connect another connection (OPC UA, Modbus, MQTT…) to compare its live points with this history.")
            .into_any_element()]
    } else {
        sources
            .into_iter()
            .map(|(source, name, points)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACE_1)
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(SPACE_2)
                            .children(points.into_iter().map(|(point, label)| {
                                Button::new(
                                    ElementId::Name(format!("compare-{}-{point}", source.0).into()),
                                    label,
                                )
                                .compact()
                                .ghost()
                                .on_click(cx.listener(
                                    move |model, _, _, cx| {
                                        model.historian_compare(connection, source, point, tag, cx);
                                        model.historian_show_compare(connection, cx);
                                    },
                                ))
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    };
    div()
        .id("historian-compare-picker")
        .flex()
        .flex_col()
        .flex_none()
        .gap(SPACE_4)
        .max_h(px(220.0))
        .overflow_y_scroll()
        .mx(SPACE_7)
        .mt(SPACE_4)
        .p(SPACE_5)
        .rounded(RADIUS_LG)
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .child(section_label("Compare with a live point", cx))
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_dim)
                        .child(format!("against {tag_name}")),
                ),
        )
        .children(body)
        .into_any_element()
}

/// The compared point's scale, offset and tolerance, and the Δ figures.
fn compare_panel(
    model: &AppModel,
    connection: ConnectionId,
    target: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let stats = model
        .historian_compare_stats(connection)
        .unwrap_or_default();
    let value = |v: Option<f64>| v.map_or_else(|| "—".to_owned(), format_value);
    let mut facts = vec![
        format!("max |Δ| {}", value(stats.max_abs)),
        format!("mean |Δ| {}", value(stats.mean_abs)),
        format!(
            "{} within tolerance",
            stats
                .within
                .map_or_else(|| "—".to_owned(), |w| format!("{w:.0} %"))
        ),
        format!("stored {} of {} live changes", stats.stored, stats.changes),
        format!(
            "lag {}",
            stats
                .lag_ms
                .map_or_else(|| "—".to_owned(), |ms| format!("{:.1} s", ms / 1000.0))
        ),
    ];
    if stats.compared == 0 {
        facts = vec!["Waiting for live samples inside the range…".to_owned()];
    }
    let input = |label: &'static str, entity: gpui::Entity<vt_ui::text_input::TextInput>| {
        div()
            .flex()
            .items_center()
            .gap(SPACE_2)
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(label),
            )
            .child(div().w(px(72.0)).child(entity))
    };
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(SPACE_5)
        .mx(SPACE_7)
        .mt(SPACE_4)
        .px(SPACE_5)
        .py(SPACE_3)
        .rounded(RADIUS_LG)
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .when(target, |this| {
            this.child(input("Scale", model.historian.scale.clone()))
                .child(input("Offset", model.historian.offset.clone()))
                .child(input("Tolerance", model.historian.tolerance.clone()))
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(SPACE_4)
                .font_family(MONO)
                .text_size(FONT_SMALL)
                .children(facts.into_iter().map(|fact| div().child(fact))),
        )
        .when(stats.stale, |this| {
            this.child(pill("HISTORIAN NOT STORING?", theme.warning))
        })
        .child(div().flex_1())
        .child(
            IconButton::new("historian-compare-stop", Icon::X)
                .tooltip("Stop comparing")
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.historian_stop_compare(connection, cx);
                })),
        )
        .into_any_element()
}

/// The rows of the range: raw samples or steps, virtualised.
fn table(
    model: &AppModel,
    pane: PaneId,
    connection: ConnectionId,
    pane_width: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let Some(state) = model.historian.states.get(&connection) else {
        return div().into_any_element();
    };
    let count = state.rows.len();
    let step = state.mode == ReadMode::Step;
    let modes = ReadMode::ALL
        .into_iter()
        .map(|mode| {
            Segment::new(
                mode.label(),
                state.mode == mode,
                cx.listener(move |model, _, _, cx| model.historian_set_mode(connection, mode, cx)),
            )
        })
        .collect();
    let steps = step.then(|| {
        segmented(
            ElementId::NamedInteger("historian-steps".into(), pane.0),
            STEPS
                .into_iter()
                .map(|(label, ms)| {
                    Segment::new(
                        label,
                        state.step_ms == ms,
                        cx.listener(move |model, _, _, cx| {
                            model.historian_set_step(connection, ms, cx);
                        }),
                    )
                })
                .collect(),
            cx,
        )
    });
    let what = if step {
        "steps (plain mean of the stored samples)"
    } else {
        "rows · raw"
    };
    let summary = format!(
        "{count} {what}{}",
        if state.rows_truncated {
            " · stopped at the row limit: narrow the range or use Step"
        } else {
            ""
        }
    );
    let toolbar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_4)
        .h(px(34.0))
        .px(SPACE_7)
        .border_t_1()
        .border_b_1()
        .border_color(theme.border)
        .text_size(FONT_SMALL)
        .text_color(theme.fg_muted)
        .child(segmented(
            ElementId::NamedInteger("historian-mode".into(), pane.0),
            modes,
            cx,
        ))
        .children(steps)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(truncated(summary)),
        )
        .child(
            IconButton::new(
                ElementId::NamedInteger("historian-hide-table".into(), pane.0),
                Icon::X,
            )
            .tooltip("Hide the table")
            .on_click(cx.listener(move |model, _, _, cx| {
                model.historian_toggle_table(connection, cx);
            })),
        );
    let tag_width = (pane_width - 520.0).clamp(140.0, 420.0);
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_5)
        .h(px(ROW))
        .px(SPACE_7)
        .text_size(FONT_CAPTION)
        .text_color(theme.fg_dim)
        .child(div().w(px(168.0)).child(format!("Time ({})", zone_label())))
        .child(div().w(px(tag_width)).child("Tag"))
        .child(
            div()
                .w(px(110.0))
                .child(if step { "Mean" } else { "Value" }),
        )
        .child(div().flex_1().child(if step {
            "Count · low…high"
        } else {
            "Quality"
        }));
    let list = uniform_list(
        ElementId::NamedInteger("historian-table".into(), pane.0),
        count,
        cx.processor(move |model: &mut AppModel, range: Range<usize>, _, cx| {
            let theme = vt_ui::theme::theme(cx).clone();
            let Some(state) = model.historian.states.get(&connection) else {
                return Vec::new();
            };
            range
                .filter_map(|index| {
                    let row = state.rows.get(index)?;
                    let tag = state
                        .picked
                        .get(row.tag as usize)
                        .map_or("?", |t| t.path.as_str());
                    Some(
                        div()
                            .id(ElementId::NamedInteger(
                                "historian-cell".into(),
                                index as u64,
                            ))
                            .flex()
                            .items_center()
                            .gap(SPACE_5)
                            .h(px(ROW))
                            .px(SPACE_7)
                            .font_family(MONO)
                            .text_size(FONT_SMALL)
                            .child(div().w(px(168.0)).child(local_time(row.at_ms, true)))
                            .child(
                                div()
                                    .w(px(tag_width))
                                    .overflow_hidden()
                                    .text_color(theme.series(row.tag as usize))
                                    .child(truncated(tag.to_owned())),
                            )
                            .child(div().w(px(110.0)).child(row.value.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(if row.good {
                                        theme.fg_muted
                                    } else {
                                        theme.danger
                                    })
                                    .child(if step || row.quality.is_empty() {
                                        row.quality.clone()
                                    } else if row.good {
                                        format!("Good ({})", row.quality)
                                    } else {
                                        format!("Bad ({})", row.quality)
                                    }),
                            ),
                    )
                })
                .collect::<Vec<_>>()
        }),
    )
    .flex_1();
    let running_table = state
        .running
        .is_some_and(|(_, kind)| kind == ReadKind::Table);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(190.0))
        .child(toolbar)
        .child(header)
        .child(if count == 0 {
            div()
                .flex_1()
                .px(SPACE_7)
                .py(SPACE_4)
                .text_size(FONT_SMALL)
                .text_color(theme.fg_dim)
                .child(if running_table {
                    "Reading…"
                } else {
                    "Nothing stored in this range."
                })
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(list)
                .into_any_element()
        })
        .into_any_element()
}

/// The device view: what the historian said about itself.
pub fn device(
    model: &AppModel,
    connection: ConnectionId,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let info = model
        .historian
        .states
        .get(&connection)
        .and_then(|state| state.info.clone());
    let Some(info) = info else {
        return empty_state(
            Icon::Database,
            "Not connected",
            "Connect to see the server, the historian's schema, its tags and the stored span.",
            Vec::new(),
            cx,
        )
        .into_any_element();
    };
    let info = match info {
        Ok(info) => info,
        Err(error) => {
            return empty_state(
                Icon::CircleAlert,
                "The historian did not describe itself",
                error,
                Vec::new(),
                cx,
            )
            .into_any_element();
        }
    };
    let mut facts: Vec<(String, String)> = vec![
        ("Server".into(), info.server.clone()),
        ("Schema".into(), info.schema.clone()),
        ("Tags".into(), info.tag_count.to_string()),
    ];
    if let Some((from, to)) = info.span_ms {
        facts.push((
            "Stored".into(),
            format!("{} → {}", local_time(from, false), local_time(to, false)),
        ));
    }
    facts.extend(info.details.iter().cloned());
    div()
        .id("historian-device")
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .p(SPACE_8)
        .gap(SPACE_4)
        .child(section_label("Historian", cx))
        .children(facts.into_iter().map(|(label, value)| {
            div()
                .flex()
                .gap(SPACE_6)
                .text_size(FONT_BODY)
                .child(
                    div()
                        .w(px(180.0))
                        .flex_none()
                        .text_color(theme.fg_muted)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().font_family(MONO).child(value))
        }))
        .into_any_element()
}
