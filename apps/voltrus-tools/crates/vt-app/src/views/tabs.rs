//! The tab strip, sharing the title bar row.

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, FontWeight, Pixels, SharedString, Window, div, px};
use vt_app_core::Axis;
use vt_ui::Icon;
use vt_ui::components::{IconButton, status_dot, truncated_with_tooltip};
use vt_ui::theme::*;

use super::{caption, state_color};
use crate::actions::{NewTab, tip};
use crate::model::AppModel;

/// Tabs share one title width, like a browser's.
const TAB_TITLE: f32 = 150.0;
/// Tabs stand on the strip's bottom edge, a little below its top.
const TAB_HEIGHT: Pixels = px(32.0);

/// `child` centred in the tabs' band, so buttons line up with the titles.
fn band(child: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(TAB_HEIGHT)
        .child(child)
}

pub fn render(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> impl IntoElement {
    let theme = theme(cx).clone();
    let sidebar_open = model.workspace.ui.sidebar_open;
    let inspector_open = model.workspace.ui.inspector_open;
    let left = if cfg!(target_os = "macos") && !sidebar_open {
        TRAFFIC_LIGHT_WIDTH
    } else {
        SPACE_4
    };
    let active = model.workspace.active_tab;

    let tabs = model.workspace.tabs.iter().map(|tab| {
        let selected = Some(tab.id) == active;
        // The focused pane names the tab; a badge counts the other panes.
        let panes = tab.layout.panes();
        let title: SharedString = model
            .workspace
            .pane(tab.focused)
            .and_then(|pane| model.workspace.connection(pane.connection))
            .map(|connection| connection.name.clone())
            .unwrap_or_default()
            .into();
        let others = panes.len().saturating_sub(1);
        let color = model
            .workspace
            .pane(tab.focused)
            .and_then(|pane| model.live.get(&pane.connection))
            .map_or(theme.fg_dim, |live| state_color(&live.state, &theme));
        let id = tab.id;
        let group: SharedString = format!("tab-{}", id.0).into();
        // A folder tab: the active one is the top of the page below it (the
        // page's colour, no bottom edge, the strip's line broken under it);
        // the others are plain text on the strip.
        div()
            .id(ElementId::NamedInteger("tab".into(), id.0))
            .debug_selector(move || format!("tab-{}", id.0))
            .group(group.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_3)
            .h(TAB_HEIGHT)
            .pl(SPACE_5)
            .pr(SPACE_2)
            .rounded_t(RADIUS_LG)
            .text_size(FONT_SMALL)
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .when(selected, |this| {
                this.bg(theme.bg)
                    .border_t_1()
                    .border_l_1()
                    .border_r_1()
                    .border_color(theme.border)
                    .text_color(theme.fg)
            })
            .when(!selected, |this| {
                this.text_color(theme.fg_muted)
                    .hover(|style| style.bg(theme.hover))
            })
            .on_click(cx.listener(move |model, _, _, cx| model.select_tab(id, cx)))
            .child(status_dot(color))
            .child(
                truncated_with_tooltip("title", title)
                    .flex_none()
                    .w(px(TAB_TITLE)),
            )
            .when(others > 0, |this| {
                this.child(
                    div()
                        .flex_none()
                        .px(SPACE_2)
                        .rounded(RADIUS_SM)
                        .bg(theme.hover)
                        .text_size(FONT_CAPTION)
                        .text_color(theme.fg_muted)
                        .child(format!("+{others}")),
                )
            })
            .child(
                div()
                    .flex_none()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .when(selected, |this| this.visible())
                    .child(
                        IconButton::new(ElementId::NamedInteger("close-tab".into(), id.0), Icon::X)
                            .size(px(18.0))
                            .tooltip("Close tab")
                            .on_click(cx.listener(move |model, _, _, cx| {
                                cx.stop_propagation();
                                model.close_tab(id, cx);
                            })),
                    ),
            )
    });

    div()
        .relative()
        .flex()
        .flex_none()
        .items_end()
        .gap(SPACE_2)
        // Drawn as the root of its cached view: fill it explicitly.
        .w_full()
        .h(TITLE_BAR_HEIGHT)
        .pl(left)
        .when(!caption::DRAWN, |this| this.pr(SPACE_4))
        .bg(theme.tab_strip)
        // The strip's bottom line, drawn first: the active tab covers it.
        .child(
            div()
                .debug_selector(|| "tab-strip-line".to_owned())
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(1.0))
                .bg(theme.border),
        )
        .when(!sidebar_open, |this| {
            this.child(band(
                IconButton::new("show-sidebar", Icon::PanelLeft)
                    .tooltip("Show sidebar  ⌘B")
                    .on_click(cx.listener(|model, _, _, cx| model.toggle_sidebar(cx))),
            ))
        })
        .child(
            div()
                .id("tab-strip")
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_end()
                .gap(SPACE_2)
                .overflow_x_scroll()
                .children(tabs)
                .child(band(
                    // File › New Tab (⌘T): the same command, the same picker.
                    IconButton::new("open", Icon::Plus)
                        .tooltip(tip("New tab", &NewTab))
                        .on_click(cx.listener(|model, _, window, cx| model.new_tab(window, cx))),
                ))
                // Drags the window; a double-click zooms it (or what the
                // system's setting says).
                .child(caption::drag_area()),
        )
        .when(active.is_some(), |this| {
            this.child(band(
                IconButton::new("split-right", Icon::Columns)
                    .tooltip("Split right  ⌘D")
                    .on_click(cx.listener(|model, _, _, cx| model.split(Axis::Horizontal, cx))),
            ))
            .child(band(
                IconButton::new("split-down", Icon::Rows)
                    .tooltip("Split down  ⇧⌘D")
                    .on_click(cx.listener(|model, _, _, cx| model.split(Axis::Vertical, cx))),
            ))
            .child(band(
                IconButton::new("toggle-inspector", Icon::PanelRight)
                    .active(inspector_open)
                    .tooltip("Inspector  ⌘I")
                    .on_click(cx.listener(|model, _, _, cx| model.toggle_inspector(cx))),
            ))
        })
        .when(caption::DRAWN, |this| {
            this.child(caption::buttons(window, &theme))
        })
}
