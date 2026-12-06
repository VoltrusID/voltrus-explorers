//! The window's own caption. The window draws its title bar
//! (`appears_transparent`), so the title rows (the tab strip and the
//! sidebar's header) carry drag areas, and on Windows the minimise, maximise
//! and close buttons. On Windows gpui hit-tests these areas for the system
//! (`WindowControlArea`), so moving, snapping, double-click to maximise or
//! restore and the Windows 11 snap layouts work as on a native caption.
//! macOS keeps its traffic lights, and a double-click on a drag area does
//! what System Settings › Desktop & Dock › "Double-click a window's title bar
//! to" says (zoom by default). Linux maximises or restores.

use gpui::prelude::*;
use gpui::{Div, Hsla, MouseButton, Window, WindowControlArea, div, px, rgb, svg};
use vt_ui::Icon;
use vt_ui::theme::*;

/// Whether this platform gets the drawn caption.
pub const DRAWN: bool = cfg!(target_os = "windows");

/// Width of one caption button, as on Windows' own title bars.
const BUTTON_WIDTH: f32 = 46.0;
/// Windows' close-button red, with a white glyph on hover.
const CLOSE_HOVER: u32 = 0xc4_2b_1c;

/// An empty stretch of a title row that drags the window, and zooms (or
/// whatever the system's setting says) on a double-click. Nothing
/// interactive may sit on it: on Windows the system takes its clicks.
pub fn drag_area() -> Div {
    let area = div().flex_1().min_w(px(24.0)).h_full();
    if DRAWN {
        return area.window_control_area(WindowControlArea::Drag);
    }
    area.on_mouse_down(MouseButton::Left, |event, window, cx| {
        if event.click_count == 2 {
            cx.stop_propagation();
            title_bar_double_click(window);
        }
    })
}

/// What a double-click on the title bar does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoubleClick {
    /// Zoom on macOS (fill the screen, or back), maximise or restore
    /// elsewhere.
    Zoom,
    Minimize,
    Nothing,
}

/// macOS's choice, from `AppleActionOnDoubleClick` in the global domain
/// ("Maximize", "Fill", "Minimize" or "None"; unset means zoom), or, when that
/// was never set, the older `AppleMiniaturizeOnDoubleClick` switch.
pub fn double_click_action(action: Option<&str>, minimize_legacy: Option<bool>) -> DoubleClick {
    match action {
        Some("None") => DoubleClick::Nothing,
        Some("Minimize") => DoubleClick::Minimize,
        // "Maximize" and "Fill" (macOS 15) both zoom, as AppKit's own title
        // bars do for windows that can't tile.
        Some(_) => DoubleClick::Zoom,
        None if minimize_legacy == Some(true) => DoubleClick::Minimize,
        None => DoubleClick::Zoom,
    }
}

/// Runs the title bar's double-click on `window`.
pub fn title_bar_double_click(window: &Window) {
    match system_double_click() {
        DoubleClick::Zoom => window.zoom_window(),
        DoubleClick::Minimize => window.minimize_window(),
        DoubleClick::Nothing => {}
    }
}

#[cfg(target_os = "macos")]
fn system_double_click() -> DoubleClick {
    double_click_action(
        mac_defaults::string("AppleActionOnDoubleClick").as_deref(),
        mac_defaults::boolean("AppleMiniaturizeOnDoubleClick"),
    )
}

/// Windows and Linux have no such setting: maximise or restore.
#[cfg(not(target_os = "macos"))]
fn system_double_click() -> DoubleClick {
    double_click_action(None, None)
}

/// The user's global defaults (`defaults read -g`), read when asked, so a
/// change in System Settings applies at once. Core Foundation's C calls,
/// hence the one `unsafe` here (as in vt-store's StoreKit bridge).
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac_defaults {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::string::CFString;
    use core_foundation_sys::preferences::{
        CFPreferencesCopyAppValue, CFPreferencesGetAppBooleanValue, kCFPreferencesAnyApplication,
    };

    pub fn string(key: &'static str) -> Option<String> {
        let key = CFString::from_static_string(key);
        // SAFETY: both arguments are valid CFStrings; the result follows the
        // create rule (owned here) and may be null.
        let value = unsafe {
            CFPreferencesCopyAppValue(key.as_concrete_TypeRef(), kCFPreferencesAnyApplication)
        };
        if value.is_null() {
            return None;
        }
        // SAFETY: a non-null owned CFPropertyListRef.
        let value = unsafe { CFType::wrap_under_create_rule(value) };
        value.downcast::<CFString>().map(|text| text.to_string())
    }

    pub fn boolean(key: &'static str) -> Option<bool> {
        let key = CFString::from_static_string(key);
        let mut valid = 0;
        // SAFETY: valid CFStrings and a valid out pointer.
        let value = unsafe {
            CFPreferencesGetAppBooleanValue(
                key.as_concrete_TypeRef(),
                kCFPreferencesAnyApplication,
                &mut valid,
            )
        };
        (valid != 0).then_some(value != 0)
    }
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

#[cfg(test)]
mod tests {
    use super::{DoubleClick, double_click_action};

    #[test]
    fn the_double_click_follows_macos_setting() {
        assert_eq!(
            double_click_action(Some("Maximize"), None),
            DoubleClick::Zoom
        );
        assert_eq!(double_click_action(Some("Fill"), None), DoubleClick::Zoom);
        assert_eq!(
            double_click_action(Some("Minimize"), None),
            DoubleClick::Minimize
        );
        assert_eq!(
            double_click_action(Some("None"), None),
            DoubleClick::Nothing
        );
        // Never set: zoom, AppKit's default.
        assert_eq!(double_click_action(None, None), DoubleClick::Zoom);
        // The pre-Big Sur switch still counts when the new key was never set.
        assert_eq!(double_click_action(None, Some(true)), DoubleClick::Minimize);
        assert_eq!(double_click_action(None, Some(false)), DoubleClick::Zoom);
        assert_eq!(
            double_click_action(Some("Maximize"), Some(true)),
            DoubleClick::Zoom
        );
    }
}
