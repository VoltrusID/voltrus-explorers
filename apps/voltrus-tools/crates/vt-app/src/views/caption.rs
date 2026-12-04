//! The window's own caption on Windows: the window draws its title bar
//! (`appears_transparent`), so the title rows carry the drag areas and the
//! minimise, maximise and close buttons. gpui hit-tests these areas for the
//! system (`WindowControlArea`), so moving, snapping, double-click to
//! maximise and the Windows 11 snap layouts work as on a native caption.
//! macOS keeps its traffic lights; other platforms draw nothing here.

use gpui::prelude::*;
use gpui::{Div, Hsla, Window, WindowControlArea, div, px, rgb, svg};
use vt_ui::Icon;
use vt_ui::theme::*;

/// Whether this platform gets the drawn caption.
pub const DRAWN: bool = cfg!(target_os = "windows");

/// Width of one caption button, as on Windows' own title bars.
const BUTTON_WIDTH: f32 = 46.0;
/// Windows' close-button red, with a white glyph on hover.
const CLOSE_HOVER: u32 = 0xc4_2b_1c;

/// An empty stretch of a title row that drags the window. Nothing
/// interactive may sit on it: the system takes its clicks.
pub fn drag_area() -> Div {
    div()
        .flex_1()
        .min_w(px(24.0))
        .h_full()
        .window_control_area(WindowControlArea::Drag)
}

/// Minimise, maximise (or restore) and close, at the title row's height.
pub fn buttons(window: &Window, theme: &Theme) -> impl IntoElement {
    let maximize = if window.is_maximized() {
        Icon::Copy
    } else {
        Icon::Square
    };
    div()
        .flex()
        .flex_none()
        .h_full()
        .child(button(
            "caption-min",
            Icon::Minus,
            WindowControlArea::Min,
            theme.fg_muted,
            theme.hover,
            theme.fg,
        ))
        .child(button(
            "caption-max",
            maximize,
            WindowControlArea::Max,
            theme.fg_muted,
            theme.hover,
            theme.fg,
        ))
        .child(button(
            "caption-close",
            Icon::X,
            WindowControlArea::Close,
            theme.fg_muted,
            rgb(CLOSE_HOVER).into(),
            rgb(0xff_ff_ff).into(),
        ))
}

fn button(
    group: &'static str,
    icon: Icon,
    area: WindowControlArea,
    color: Hsla,
    hover_bg: Hsla,
    hover_fg: Hsla,
) -> impl IntoElement {
    div()
        .id(group)
        .group(group)
        .flex()
        .items_center()
        .justify_center()
        .w(px(BUTTON_WIDTH))
        .h_full()
        .window_control_area(area)
        .hover(move |style| style.bg(hover_bg))
        .child(
            svg()
                .path(icon.path())
                .size(px(14.0))
                .flex_none()
                .text_color(color)
                .group_hover(group, move |style| style.text_color(hover_fg)),
        )
}
