//! The OPC UA inventory sheets (export with progress; an inventory file browsed offline) and the
//! address-space tree's node menu.

use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, MouseButton, MouseDownEvent, SharedString, Window,
    anchored, div, hsla, point, px, relative, uniform_list,
};
use vt_engine::opcua::inventory::InventoryFormat;
use vt_protocol::OpcuaNodeClass;
use vt_ui::Icon;
use vt_ui::components::{
    Button, IconButton, Segment, field, protocol_badge, section_label, segmented, truncated,
};
use vt_ui::theme::*;

use super::scan::notice;
use crate::actions::EDITOR;
use crate::model::opcua::Load;
use crate::model::opcua_inventory::{CopyWhat, OfflineRow, row_addresses};
use crate::model::{AppModel, Overlay};

const TREE_ROW: f32 = 26.0;
const INDENT: f32 = 16.0;

/// A modal sheet: badge, title and subtitle, a body that scrolls, a footer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sheet(
    id: &'static str,
    icon: Icon,
    title: SharedString,
    subtitle: SharedString,
    width: f32,
    body: AnyElement,
    footer: AnyElement,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(SPACE_10)
        .bg(hsla(0.0, 0.0, 0.0, if theme.dark { 0.5 } else { 0.25 }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|model, _, window, cx| model.close_overlay(window, cx)),
        )
        .child(
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .key_context(EDITOR)
                .flex()
                .flex_col()
                .w(px(width))
                .max_w_full()
                .max_h_full()
                .rounded(RADIUS_XL)
                .bg(theme.elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow(theme.shadow(Elevation::Modal))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_start()
                        .gap(SPACE_5)
                        .p(SPACE_8)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(protocol_badge(icon, theme.accent, px(32.0)))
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
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_muted)
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            IconButton::new(SharedString::from(format!("{id}-close")), Icon::X)
                                .tooltip("Close  esc")
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.close_overlay(window, cx);
                                })),
                        ),
                )
                .child(body)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_4)
                        .px(SPACE_8)
                        .py(SPACE_6)
                        .border_t_1()
                        .border_color(theme.border)
                        .child(footer),
                ),
        )
        .into_any_element()
}

// ── Export ────────────────────────────────────────────────────────────────

pub fn render_export(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(export) = model.inventory.export.as_ref() else {
        return div().into_any_element();
    };
    let theme = theme(cx).clone();
    let running = export.running.is_some();
    let limits = export.limits(cx);
    let (nodes, depth, queued) = export.progress;
    let max_nodes = limits.as_ref().map_or(1, |(_, nodes)| *nodes).max(1);

    let format = segmented(
        "inventory-format",
        [InventoryFormat::Csv, InventoryFormat::Json]
            .into_iter()
            .map(|format| {
                Segment::new(
                    match format {
                        InventoryFormat::Csv => "CSV",
                        InventoryFormat::Json => "JSON",
                    },
                    export.format == format,
                    cx.listener(move |model, _, _, cx| model.set_inventory_format(format, cx)),
                )
            })
            .collect(),
        cx,
    );

    let progress = (running || export.outcome.is_some() || export.stopped).then(|| {
        let fraction = (f64::from(nodes) / f64::from(max_nodes)).min(1.0);
        let status = if running {
            format!("Browsing level {depth} · {nodes} nodes found · {queued} to browse")
        } else if export.stopped {
            format!("Stopped at {nodes} nodes · nothing was written")
        } else {
            format!("Done · {nodes} nodes")
        };
        div()
            .flex()
            .flex_col()
            .gap(SPACE_2)
            .child(
                div()
                    .debug_selector(|| "inventory-status".to_owned())
                    .text_size(FONT_SMALL)
                    .text_color(theme.fg_muted)
                    .child(status),
            )
            .child(
                div()
                    .h(px(4.0))
                    .w_full()
                    .rounded(RADIUS_SM)
                    .bg(theme.border)
                    .child(
                        div()
                            .h_full()
                            .rounded(RADIUS_SM)
                            .bg(theme.accent)
                            .w(relative(if running {
                                fraction.max(0.02) as f32
                            } else {
                                1.0
                            })),
                    ),
            )
    });

    let outcome = export.outcome.as_ref().map(|outcome| match outcome {
        Ok(written) => {
            let path = written.path.clone();
            div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .child(notice(
                    "inventory-written",
                    Icon::CircleCheck,
                    theme.success,
                    if written.truncated {
                        format!(
                            "Wrote {} nodes to {} — the node limit cut it short; raise it to get the rest.",
                            written.nodes, written.path
                        )
                    } else {
                        format!("Wrote {} nodes to {}", written.nodes, written.path)
                    },
                    &theme,
                ))
                .child(
                    div().flex().child(
                        Button::new("inventory-open-written", "Open in the offline viewer")
                            .icon(Icon::File)
                            .on_click(cx.listener(move |model, _, _, cx| {
                                model.open_inventory_file(std::path::Path::new(&path), cx);
                            })),
                    ),
                )
                .into_any_element()
        }
        Err(error) => notice("inventory-error", Icon::CircleAlert, theme.danger, error.clone(), &theme),
    });

    let body = div()
        .id("inventory-export-body")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .gap(SPACE_8)
        .p(SPACE_8)
        .child(field(
            "Server",
            div()
                .font_family(MONO)
                .text_size(FONT_SMALL)
                .child(format!("{} · {}", export.name, export.endpoint)),
            cx,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(SPACE_3)
                .child(field("Start at", div().child(export.root.clone()), cx))
                .child(
                    div()
                        .text_size(FONT_SMALL)
                        .text_color(theme.fg_muted)
                        .child("Empty for the Objects folder. Browse paths always start at the Objects folder."),
                ),
        )
        .child(
            div()
                .flex()
                .gap(SPACE_6)
                .child(div().w(px(140.0)).child(field("Levels at most", export.depth.clone(), cx)))
                .child(div().w(px(160.0)).child(field("Nodes at most", export.nodes.clone(), cx)))
                .child(field("File", format, cx)),
        )
        .child(
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(
                    "One row per node: node id as ns= and nsu=, browse path, names, node class, \
                     data type, reference type, access level and namespace URI. JSON adds the \
                     server's namespace table, the endpoint and the time.",
                ),
        )
        .when_some(limits.clone().err(), |this, error| {
            this.child(notice("inventory-limits", Icon::CircleAlert, theme.danger, error, &theme))
        })
        .children(progress)
        .children(outcome)
        .into_any_element();

    let footer = div()
        .flex()
        .flex_1()
        .items_center()
        .gap(SPACE_4)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(
                    "Browse and Read only: nothing is written to the server, nothing subscribed.",
                ),
        )
        .when(running, |this| {
            this.child(
                Button::new("inventory-stop", "Stop")
                    .icon(Icon::Square)
                    .on_click(cx.listener(|model, _, _, cx| model.stop_inventory_export(cx))),
            )
        })
        .child(
            Button::new(
                "inventory-start",
                if running { "Exporting…" } else { "Export…" },
            )
            .primary()
            .icon(Icon::Download)
            .disabled(running || limits.is_err())
            .on_click(cx.listener(|model, _, _, cx| model.start_inventory_export(cx))),
        )
        .into_any_element();

    sheet(
        "inventory-export",
        Icon::Download,
        "Export address-space inventory".into(),
        "Walk the server from the Objects folder and save every node, to study offline or to \
         address nodes by namespace URI or browse path."
            .into(),
        680.0,
        body,
        footer,
        cx,
    )
}

// ── Offline viewer ────────────────────────────────────────────────────────

pub fn render_offline(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(offline) = model.inventory.offline.as_ref() else {
        return div().into_any_element();
    };
    let theme = theme(cx).clone();
    let rows: Rc<Vec<OfflineRow>> = Rc::new(offline.rows());
    let (count, variables) = offline.counts();
    let file = offline
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let inventory = &offline.inventory;

    let list_rows = rows.clone();
    let tree = uniform_list(
        "inventory-tree",
        rows.len(),
        cx.processor(move |model: &mut AppModel, range: Range<usize>, _, cx| {
            let theme = vt_ui::theme::theme(cx).clone();
            let Some(offline) = model.inventory.offline.as_ref() else {
                return Vec::new();
            };
            range
                .filter_map(|index| {
                    let row = *list_rows.get(index)?;
                    let node = offline.node(row.node)?;
                    let selected = offline.selected == Some(row.node);
                    let expanded = offline.expanded.contains(&row.node);
                    let has_children = offline.has_children(row.node);
                    let class = OpcuaNodeClass::from_name(&node.node_class);
                    let color = match class {
                        OpcuaNodeClass::Variable => theme.info,
                        OpcuaNodeClass::Method => theme.warning,
                        _ => theme.fg_muted,
                    };
                    let icon = match class {
                        OpcuaNodeClass::Variable => Icon::Hash,
                        OpcuaNodeClass::Method => Icon::Zap,
                        _ if has_children => Icon::Folder,
                        _ => Icon::Boxes,
                    };
                    let hover = theme.hover;
                    let target = row.node;
                    Some(
                        div()
                            .id(ElementId::NamedInteger(
                                "inventory-row".into(),
                                index as u64,
                            ))
                            .flex()
                            .w_full()
                            .items_center()
                            .gap(SPACE_3)
                            .h(px(TREE_ROW))
                            .pl(px(f32::from(SPACE_4) + INDENT * row.depth as f32))
                            .pr(SPACE_4)
                            .cursor_pointer()
                            .when(selected, |this| this.bg(theme.selected))
                            .when(!selected, |this| this.hover(move |style| style.bg(hover)))
                            .on_click(cx.listener(move |model, event: &gpui::ClickEvent, _, cx| {
                                model.select_offline_node(target, cx);
                                if event.click_count() == 2 {
                                    model.toggle_offline_node(target, cx);
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    model.open_offline_menu(target, event.position, cx);
                                }),
                            )
                            .child(
                                div()
                                    .id(ElementId::NamedInteger(
                                        "inventory-chevron".into(),
                                        index as u64,
                                    ))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(px(INDENT))
                                    .when(has_children, |this| {
                                        this.child(vt_ui::icon(
                                            if expanded {
                                                Icon::ChevronDown
                                            } else {
                                                Icon::ChevronRight
                                            },
                                            ICON_SM,
                                            theme.fg_dim,
                                        ))
                                        .on_click(
                                            cx.listener(move |model, _, _, cx| {
                                                cx.stop_propagation();
                                                model.toggle_offline_node(target, cx);
                                            }),
                                        )
                                    }),
                            )
                            .child(vt_ui::icon(icon, ICON_SM, color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_size(FONT_SMALL)
                                    .when(selected, |this| this.font_weight(FontWeight::MEDIUM))
                                    .child(truncated(if node.display_name.is_empty() {
                                        node.browse_name.clone()
                                    } else {
                                        node.display_name.clone()
                                    })),
                            )
                            .when(!node.data_type.is_empty(), |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .max_w(px(80.0))
                                        .overflow_hidden()
                                        .font_family(MONO)
                                        .text_size(FONT_CAPTION)
                                        .text_color(theme.fg_dim)
                                        .child(truncated(node.data_type.clone())),
                                )
                            })
                            .into_any_element(),
                    )
                })
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(offline.scroll.clone())
    .flex_1();

    let detail = offline
        .selected
        .and_then(|selected| offline.node(selected).map(|node| (selected, node)))
        .map(|(selected, node)| {
            let line =
                |label: &'static str, value: String| {
                    div()
                        .flex()
                        .items_start()
                        .gap(SPACE_5)
                        .px(SPACE_6)
                        .py(SPACE_3)
                        .border_t_1()
                        .border_color(theme.border)
                        .text_size(FONT_SMALL)
                        .child(
                            div()
                                .w(px(116.0))
                                .flex_none()
                                .text_color(theme.fg_muted)
                                .child(label),
                        )
                        .child(div().flex_1().min_w_0().font_family(MONO).child(
                            if value.is_empty() {
                                "—".to_owned()
                            } else {
                                value
                            },
                        ))
                };
            let copy = |id: &'static str, what: CopyWhat| {
                Button::new(SharedString::from(id), what.label())
                    .icon(Icon::Copy)
                    .on_click(
                        cx.listener(move |model, _, _, cx| model.copy_offline(selected, what, cx)),
                    )
            };
            div()
                .flex()
                .flex_col()
                .gap(SPACE_6)
                .child(
                    div()
                        .text_size(FONT_TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(node.display_name.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(SPACE_3)
                        .child(copy("inventory-copy-id", CopyWhat::NodeId))
                        .child(copy("inventory-copy-nsu", CopyWhat::Nsu))
                        .child(copy("inventory-copy-path", CopyWhat::BrowsePath)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(RADIUS_LG)
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.surface)
                        .child(line("Node id", node.node_id.clone()).border_t_0())
                        .child(line("nsu= id", node.node_id_nsu.clone()))
                        .child(line("Browse path", node.browse_path.clone()))
                        .child(line("Path by URI", node.browse_path_nsu.clone()))
                        .child(line("Browse name", node.browse_name.clone()))
                        .child(line("Node class", node.node_class.clone()))
                        .child(line("Data type", node.data_type.clone()))
                        .child(line("Reference", node.reference_type.clone()))
                        .child(line("Access", node.access.clone()))
                        .child(line("Namespace", node.namespace_uri.clone())),
                )
                .into_any_element()
        })
        .unwrap_or_else(|| {
            div()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_dim)
                .child("Pick a node.")
                .into_any_element()
        });

    let body = div()
        .flex()
        .flex_1()
        .min_h_0()
        .h(px(520.0))
        .child(
            div()
                .flex()
                .flex_col()
                .w(px(340.0))
                .flex_none()
                .border_r_1()
                .border_color(theme.border)
                .bg(theme.chrome)
                .child(
                    div()
                        .flex_none()
                        .px(SPACE_6)
                        .py(SPACE_3)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(section_label("Address space (offline)", cx)),
                )
                .child(div().flex().flex_col().flex_1().min_h_0().child(tree)),
        )
        .child(
            div()
                .id("inventory-detail")
                .flex_1()
                .min_w_0()
                .overflow_y_scroll()
                .p(SPACE_7)
                .child(detail),
        )
        .into_any_element();

    let exported = if inventory.endpoint.is_empty() {
        format!("{count} nodes · {variables} variables")
    } else {
        format!(
            "{} · exported {} UTC · {count} nodes · {variables} variables{}",
            inventory.endpoint,
            inventory
                .exported_at
                .get(..16)
                .unwrap_or(&inventory.exported_at)
                .replace('T', " "),
            if inventory.truncated {
                " · cut short by the node limit"
            } else {
                ""
            }
        )
    };
    let footer = div()
        .flex()
        .flex_1()
        .items_center()
        .gap(SPACE_4)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(FONT_SMALL)
                .text_color(theme.fg_muted)
                .child(truncated(exported)),
        )
        .child(
            Button::new("inventory-open-another", "Open another…")
                .icon(Icon::File)
                .on_click(cx.listener(|model, _, _, cx| model.choose_inventory_file(cx))),
        )
        .into_any_element();

    let sheet = sheet(
        "inventory-offline",
        Icon::Folder,
        format!("{file} — offline").into(),
        "An inventory file, browsed with no server: right-click a node to copy its addresses."
            .into(),
        960.0,
        body,
        footer,
        cx,
    );
    let menu = offline.menu.and_then(|(node, at)| {
        offline.node(node).map(|found| {
            let addresses = row_addresses(found);
            node_menu_box(
                "inventory-menu",
                found.display_name.clone(),
                [CopyWhat::NodeId, CopyWhat::Nsu, CopyWhat::BrowsePath]
                    .into_iter()
                    .map(|what| {
                        let enabled = what.text(&addresses).is_some();
                        (
                            Icon::Copy,
                            SharedString::from(what.label()),
                            what.text(&addresses).unwrap_or_default(),
                            enabled,
                            Rc::new(
                                move |model: &mut AppModel,
                                      _: &mut Window,
                                      cx: &mut Context<AppModel>| {
                                    model.copy_offline(node, what, cx);
                                },
                            ) as MenuAction,
                        )
                    })
                    .collect(),
                at,
                Rc::new(
                    |model: &mut AppModel, _: &mut Window, cx: &mut Context<AppModel>| {
                        model.close_offline_menu(cx);
                    },
                ),
                window,
                cx,
            )
        })
    });
    div()
        .absolute()
        .inset_0()
        .child(sheet)
        .children(menu)
        .into_any_element()
}

// ── Node menu ─────────────────────────────────────────────────────────────

type MenuAction = Rc<dyn Fn(&mut AppModel, &mut Window, &mut Context<AppModel>)>;

/// A right-click menu at `at`: a title, then lines (icon, label, the text it shows, enabled,
/// action). A click outside runs `dismiss`.
fn node_menu_box(
    id: &'static str,
    title: String,
    items: Vec<(Icon, SharedString, String, bool, MenuAction)>,
    at: gpui::Point<gpui::Pixels>,
    dismiss: MenuAction,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let theme = theme(cx).clone();
    let hover = theme.hover;
    let lines: Vec<AnyElement> = items
        .into_iter()
        .enumerate()
        .map(|(index, (icon, label, shows, enabled, action))| {
            div()
                .id(ElementId::NamedInteger(id.into(), index as u64))
                .flex()
                .flex_col()
                .px(SPACE_4)
                .py(SPACE_2)
                .rounded(RADIUS_MD)
                .when(enabled, |this| {
                    this.cursor_pointer()
                        .hover(move |style| style.bg(hover))
                        .on_click(
                            cx.listener(move |model, _, window, cx| action(model, window, cx)),
                        )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_4)
                        .text_size(FONT_BODY)
                        .text_color(if enabled { theme.fg } else { theme.fg_dim })
                        .child(vt_ui::icon(icon, ICON_MD, theme.fg_muted))
                        .child(div().flex_1().min_w_0().truncate().child(label)),
                )
                .when(!shows.is_empty(), |this| {
                    this.child(
                        div()
                            .pl(px(f32::from(ICON_MD) + f32::from(SPACE_4)))
                            .font_family(MONO)
                            .text_size(FONT_CAPTION)
                            .text_color(theme.fg_dim)
                            .truncate()
                            .child(shows),
                    )
                })
                .into_any_element()
        })
        .collect();
    let fit = vt_ui::popover::fit(at.y, px(2.0), window.viewport_size().height, SPACE_4);
    let close = dismiss.clone();
    div()
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, _, window, cx| dismiss(model, window, cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |model, _, window, cx| close(model, window, cx)),
        )
        .child(
            anchored()
                .position(at)
                .anchor(fit.corner(false))
                .offset(point(px(2.0), fit.offset_y(px(2.0))))
                .snap_to_window_with_margin(SPACE_4)
                .child(
                    div()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .flex()
                        .flex_col()
                        .gap(SPACE_1)
                        .w(px(340.0))
                        .max_h(fit.max_height)
                        .p(SPACE_3)
                        .rounded(RADIUS_LG)
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow(theme.shadow(Elevation::Popover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_none()
                                .px(SPACE_4)
                                .py(SPACE_2)
                                .child(section_label(title, cx)),
                        )
                        .children(lines),
                ),
        )
        .into_any_element()
}

/// The live tree's node menu.
pub fn render_node_menu(
    model: &AppModel,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Overlay::NodeMenu {
        connection,
        ref parent,
        ref node,
        at,
    } = model.overlay
    else {
        return div().into_any_element();
    };
    let Some(browser) = model.opcua.browsers.get(&connection) else {
        return div().into_any_element();
    };
    let Some(found) = browser.nodes.get(node) else {
        return div().into_any_element();
    };
    let addresses = browser.addresses.get(node);
    let shows = |what: CopyWhat| -> (String, bool) {
        match (what, addresses) {
            (CopyWhat::NodeId, _) => (node.clone(), true),
            (_, Some(Load::Loaded(addresses))) => match what.text(addresses) {
                Some(text) => (text, true),
                None => ("not under the Objects folder".into(), false),
            },
            (_, Some(Load::Failed(error))) => (error.clone(), false),
            _ => ("reading…".into(), false),
        }
    };
    let mut items: Vec<(Icon, SharedString, String, bool, MenuAction)> =
        [CopyWhat::NodeId, CopyWhat::Nsu, CopyWhat::BrowsePath]
            .into_iter()
            .map(|what| {
                let (text, enabled) = shows(what);
                let node = node.clone();
                (
                    Icon::Copy,
                    SharedString::from(what.label()),
                    text,
                    enabled,
                    Rc::new(
                        move |model: &mut AppModel, _: &mut Window, cx: &mut Context<AppModel>| {
                            model.copy_node(connection, &node, what, cx);
                        },
                    ) as MenuAction,
                )
            })
            .collect();
    if found.class == OpcuaNodeClass::Variable && !model.is_monitored(connection, node) {
        let (parent, node) = (parent.clone(), node.clone());
        items.push((
            Icon::Plus,
            "Add to points".into(),
            String::new(),
            true,
            Rc::new(
                move |model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>| {
                    model.close_overlay(window, cx);
                    model.add_to_points(connection, &parent, &node, cx);
                },
            ),
        ));
    }
    let root = node.clone();
    items.push((
        Icon::Download,
        "Export inventory from here…".into(),
        String::new(),
        true,
        Rc::new(
            move |model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>| {
                model.open_inventory_export(connection, &root, window, cx);
            },
        ),
    ));
    node_menu_box(
        "node-menu",
        found.display_name.clone(),
        items,
        at,
        Rc::new(
            |model: &mut AppModel, window: &mut Window, cx: &mut Context<AppModel>| {
                model.close_overlay(window, cx);
            },
        ),
        window,
        cx,
    )
}
