//! The tab strip, sharing the title bar row.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Bounds, Context, Div, ElementId, EntityId, FontWeight, Pixels, ScrollHandle, SharedString,
    Window, canvas, div, point, px,
};
use vt_app_core::{Axis, TabId};
use vt_ui::Icon;
use vt_ui::components::{IconButton, status_dot, truncated_with_tooltip};
use vt_ui::theme::*;

use super::{caption, state_color};
use crate::actions::{NewTab, tip};
use crate::model::AppModel;

/// Tabs share one title width, like a browser's.
const TAB_TITLE: f32 = 160.0;
/// Tabs stand on the strip's bottom edge, a little below its top.
const TAB_HEIGHT: Pixels = px(38.0);

/// Which ends of a strip too narrow for its tabs have more to scroll to; `None` when all fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct More {
    left: bool,
    right: bool,
}

/// A tab scrolled to, with the strip's place and its own then.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown {
    id: TabId,
    strip: Bounds<Pixels>,
    tab: Bounds<Pixels>,
}

/// The tab strip's scroll position. The active tab is scrolled into view when it changes or moves
/// (another tab opened or closed, the window resized), not while the user scrolls the strip.
#[derive(Clone, Default)]
pub struct TabStrip {
    scroll: ScrollHandle,
    more: Rc<Cell<Option<More>>>,
    /// The tab last scrolled to.
    shown: Rc<Cell<Option<Shown>>>,
}

impl TabStrip {
    /// After the strip is laid out with its active tab at `index` of `count`: scrolls to the tab
    /// if it moved. Whether the strip has to be drawn again.
    fn laid_out(&self, active: Option<TabId>, index: Option<usize>, count: usize) -> bool {
        let strip = self.scroll.bounds();
        let max = self.scroll.max_offset().width;
        let mut offset = self.scroll.offset();
        let before = offset.x;
        match active.zip(index.and_then(|index| self.scroll.bounds_for_item(index))) {
            Some((id, tab)) => {
                let place = Some(Shown { id, strip, tab });
                if self.shown.replace(place) != place {
                    // The last tab brings the "+" after it along.
                    let end = if index == Some(count - 1) {
                        strip.right() + max
                    } else {
                        tab.right()
                    };
                    offset.x = reveal(
                        offset.x,
                        max,
                        (strip.left(), strip.right()),
                        tab.left(),
                        end,
                    );
                    self.scroll.set_offset(offset);
                }
            }
            None => self.shown.set(None),
        }
        // The scroll buttons take room from the strip: without them, would the tabs fit?
        let room = if self.more.get().is_some() {
            scroll_buttons_width()
        } else {
            px(0.0)
        };
        let more = (max > room).then(|| More {
            left: offset.x < px(-0.5),
            right: offset.x > px(0.5) - max,
        });
        self.more.replace(more) != more || offset.x != before
    }

    /// Scrolls most of a strip's width back (`-1.0`) or on (`1.0`).
    fn page(&self, direction: f32) {
        let step = self.scroll.bounds().size.width * 0.75 * direction;
        let max = self.scroll.max_offset().width;
        let offset = self.scroll.offset();
        self.scroll
            .set_offset(point((offset.x - step).clamp(-max, px(0.0)), offset.y));
    }
}

/// The scroll offset (zero or negative, gpui's sign) nearest to `offset` that shows `left..right`
/// in a strip; its left end when both do not fit.
fn reveal(
    offset: Pixels,
    max: Pixels,
    strip: (Pixels, Pixels),
    left: Pixels,
    right: Pixels,
) -> Pixels {
    let mut offset = offset;
    if right + offset > strip.1 {
        offset = strip.1 - right;
    }
    if left + offset < strip.0 {
        offset = strip.0 - left;
    }
    offset.clamp(-max, px(0.0))
}

/// The two scroll buttons and the gap before them.
fn scroll_buttons_width() -> Pixels {
    CONTROL_SM * 2.0 + SPACE_2
}

/// The arrow that scrolls the strip `forward` or back; dimmed when there is no more that way.
fn scroll_button(strip: &TabStrip, view: EntityId, forward: bool, enabled: bool) -> IconButton {
    let (id, icon, tooltip, direction) = if forward {
        ("tabs-right", Icon::ChevronRight, "Scroll tabs right", 1.0)
    } else {
        ("tabs-left", Icon::ChevronLeft, "Scroll tabs left", -1.0)
    };
    let strip = strip.clone();
    IconButton::new(id, icon)
        .disabled(!enabled)
        .tooltip(tooltip)
        .on_click(move |_, _, cx| {
            strip.page(direction);
            cx.notify(view);
        })
}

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
    let strip = model.tab_strip.clone();
    let count = model.workspace.tabs.len();
    let index = model
        .workspace
        .tabs
        .iter()
        .position(|tab| Some(tab.id) == active);
    let view = model.chrome.tabs.entity_id();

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
            .gap(SPACE_4)
            .h(TAB_HEIGHT)
            .pl(SPACE_7)
            .pr(SPACE_4)
            .rounded_t(RADIUS_LG)
            .text_size(FONT_BODY)
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .when(selected, |this| {
                this.bg(theme.bg)
                    .text_color(theme.fg)
                    // The dark page stands out from its strip by itself.
                    .when(!theme.dark, |this| {
                        this.border_t_1()
                            .border_l_1()
                            .border_r_1()
                            .border_color(theme.border)
                    })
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
                .when(!theme.dark, |this| this.bg(theme.border)),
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
                .debug_selector(|| "tab-strip".to_owned())
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_end()
                .gap(SPACE_2)
                .overflow_x_scroll()
                .track_scroll(&strip.scroll)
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
        // Laid out after the strip, so its tabs' places are known.
        .child({
            let strip = strip.clone();
            canvas(
                move |_, window, cx| {
                    if strip.laid_out(active, index, count) {
                        window.defer(cx, move |_, cx| cx.notify(view));
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .size_0()
        })
        .when_some(strip.more.get(), |this, more| {
            this.child(
                band(scroll_button(&strip, view, false, more.left))
                    .child(scroll_button(&strip, view, true, more.right)),
            )
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_out_of_view_is_scrolled_to_the_nearer_end() {
        // A strip from 100 to 500 with 300 more to scroll to.
        let show = |offset: f32, left: f32, right: f32| {
            let strip = (px(100.0), px(500.0));
            f32::from(reveal(px(offset), px(300.0), strip, px(left), px(right)))
        };
        assert_eq!(show(0.0, 200.0, 350.0), 0.0, "in view: stays");
        assert_eq!(show(-50.0, 200.0, 350.0), -50.0, "in view: stays");
        assert_eq!(show(0.0, 450.0, 600.0), -100.0, "cut off on the right");
        assert_eq!(show(-300.0, 250.0, 400.0), -150.0, "cut off on the left");
        assert_eq!(show(0.0, 700.0, 1200.0), -300.0, "never past the end");
        assert_eq!(show(0.0, 250.0, 750.0), -150.0, "too wide: its start");
    }
}
