//! Views are functions over `&AppModel`; this is the window's root.
//!
//! The sidebar, tab strip, inspector, status bar and each pane are drawn by
//! their own [`cached::CachedView`]s, so a pane that animates (a live trend)
//! redraws itself and this thin shell, not the whole window.

mod ai_plus;
#[cfg(all(test, not(any(feature = "store", feature = "license"))))]
pub(crate) use ai_plus::{prices as ai_plus_prices, text as ai_plus_text};
#[cfg(all(test, not(any(feature = "store", feature = "license"))))]
pub(crate) use licence::{buy_button_label, selected_plan};
mod assistant;
mod ble;
pub mod cached;
mod can;
mod caption;
mod cfx;
mod cip;
mod cnc;
mod confirm;
mod connection_menu;
mod device;
mod dnp3;
mod drawings;
mod editor;
mod historian;
pub mod inspector;
mod library;
mod live_check;
mod licence;
mod log;
mod nats;
mod new_menu;
mod opcua;
pub(crate) mod opcua_inventory;
mod palette;
pub mod pane;
mod ping_notice;
mod points;
mod publish;
mod register_map;
mod remote;
mod review;
mod s7;
mod scan;
pub mod sidebar;
mod splits;
pub mod tabs;
mod terminal;
mod toast;
mod traffic;
mod trend;
#[cfg(not(feature = "store"))]
mod update;
pub mod watch;
mod welcome;

use std::time::{SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{
    AnyView, Context, CursorStyle, ExternalPaths, MouseButton, MouseMoveEvent, MouseUpEvent,
    Window, div, px,
};
use vt_app_core::{Axis, PaneView};
use vt_protocol::{Protocol, Role};
use vt_ui::Icon;
use vt_ui::theme::*;

use crate::actions::*;
use crate::model::palette::Mode;
use crate::model::{AppModel, Drag, Overlay};

impl Render for AppModel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_pane_views(cx);
        self.sync_licence_sheet(window, cx);
        self.sync_serial_consoles(window, cx);
        self.sync_review_wanted(window, cx);
        let theme = theme(cx).clone();
        let ui = self.workspace.ui.clone();
        let has_tabs = self.workspace.active_tab().is_some();
        let cursor = match &self.drag {
            None => None,
            Some(
                Drag::Split {
                    axis: Axis::Vertical,
                    ..
                }
                | Drag::Watch { .. },
            ) => Some(CursorStyle::ResizeUpDown),
            Some(_) => Some(CursorStyle::ResizeLeftRight),
        };
        let chrome = &self.chrome;

        let content = div().flex().flex_col().flex_1().min_w_0().child(
            AnyView::from(chrome.tabs.clone()).cached(
                div()
                    .flex_none()
                    .w_full()
                    .h(TITLE_BAR_HEIGHT)
                    .style()
                    .clone(),
            ),
        );
        // The direct download's update banner, under the tab bar.
        #[cfg(not(feature = "store"))]
        let content = content.children(update::render(self, cx));
        // The usage ping's first-launch notice (every build that pings).
        let content = content.children(ping_notice::render(self, cx));
        let content = content
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(has_tabs, |this| this.child(splits::render(self, cx)))
                            .when(!has_tabs, |this| {
                                this.child(welcome::render(self, window, cx))
                            }),
                    )
                    .when(ui.inspector_open && has_tabs, |this| {
                        this.child(
                            AnyView::from(chrome.inspector.clone()).cached(
                                div()
                                    .flex_none()
                                    .w(px(ui.inspector_width))
                                    .h_full()
                                    .style()
                                    .clone(),
                            ),
                        )
                    })
                    .when(ui.assistant_open, |this| {
                        this.child(assistant::render(self, cx))
                    }),
            )
            .when(ui.watch_open, |this| {
                this.child(
                    AnyView::from(chrome.watch.clone()).cached(
                        div()
                            .flex_none()
                            .w_full()
                            .h(px(ui.watch_height))
                            .style()
                            .clone(),
                    ),
                )
            });
        div()
            .id("root")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.fg)
            .font_family(SANS)
            .text_size(FONT_BODY)
            .track_focus(&self.focus)
            .key_context(WORKSPACE)
            .on_action(cx.listener(|_, _: &Quit, _, cx| cx.quit()))
            .on_action(cx.listener(|model, _: &ToggleCommandPalette, window, cx| {
                if matches!(model.overlay, Overlay::Palette(_)) {
                    model.close_overlay(window, cx);
                } else {
                    model.open_palette(Mode::Commands, window, cx);
                }
            }))
            .on_action(cx.listener(|model, _: &ChooseTheme, window, cx| {
                model.open_palette(Mode::Themes, window, cx);
            }))
            .on_action(cx.listener(|model, _: &NewTab, window, cx| model.new_tab(window, cx)))
            .on_action(cx.listener(|model, _: &ShowSettings, _, cx| {
                model.open_licence_sheet(crate::model::licence::Sheet::Settings, cx);
            }))
            .on_action(cx.listener(|_, _: &Minimize, window, _| window.minimize_window()))
            .on_action(cx.listener(|_, _: &Zoom, window, _| window.zoom_window()))
            .on_action(cx.listener(|model, _: &NewConnection, _, cx| {
                model.open_new_menu(Role::Client, model.new_menu_anchor(), cx);
            }))
            .on_action(cx.listener(|model, _: &NewSimulator, _, cx| {
                model.open_new_menu(Role::Simulator, model.new_menu_anchor(), cx);
            }))
            .on_action(cx.listener(|model, _: &ToggleSidebar, _, cx| model.toggle_sidebar(cx)))
            .on_action(cx.listener(|model, _: &ToggleInspector, _, cx| model.toggle_inspector(cx)))
            .on_action(cx.listener(|model, _: &ToggleAssistant, window, cx| {
                model.toggle_assistant(window, cx);
            }))
            .on_action(cx.listener(|model, _: &ToggleWatchList, _, cx| {
                model.toggle_watch_list(cx);
            }))
            .on_action(cx.listener(|model, _: &AddToWatchList, _, cx| {
                model.watch_selected(cx);
            }))
            .on_action(cx.listener(|model, _: &ImportDocument, window, cx| {
                model.choose_document(window, cx);
            }))
            .on_action(
                cx.listener(|model, _: &SplitRight, _, cx| model.split(Axis::Horizontal, cx)),
            )
            .on_action(cx.listener(|model, _: &SplitDown, _, cx| model.split(Axis::Vertical, cx)))
            .on_action(cx.listener(|model, _: &ClosePane, _, cx| model.close_pane(cx)))
            .on_action(cx.listener(|model, _: &NextTab, _, cx| model.cycle_tab(1, cx)))
            .on_action(cx.listener(|model, _: &PreviousTab, _, cx| model.cycle_tab(-1, cx)))
            .on_action(cx.listener(|model, _: &ToggleSession, _, cx| {
                if let Some(connection) = model.focused_connection() {
                    model.toggle_session(connection, cx);
                }
            }))
            .on_action(
                cx.listener(|model, _: &ShowPoints, _, cx| model.set_view(PaneView::Points, cx)),
            )
            .on_action(
                cx.listener(|model, _: &ShowTrend, _, cx| model.set_view(PaneView::Trend, cx)),
            )
            .on_action(
                cx.listener(|model, _: &ShowTraffic, _, cx| model.set_view(PaneView::Traffic, cx)),
            )
            .on_action(cx.listener(|model, _: &ShowLog, _, cx| model.set_view(PaneView::Log, cx)))
            .on_action(cx.listener(|model, _: &SelectNextPoint, _, cx| model.step_selection(1, cx)))
            .on_action(
                cx.listener(|model, _: &SelectPreviousPoint, _, cx| model.step_selection(-1, cx)),
            )
            .on_action(
                cx.listener(|model, _: &Dismiss, window, cx| model.close_overlay(window, cx)),
            )
            .on_action(cx.listener(|model, _: &PaletteUp, _, cx| model.move_palette(-1, cx)))
            .on_action(cx.listener(|model, _: &PaletteDown, _, cx| model.move_palette(1, cx)))
            .on_action(cx.listener(|model, _: &PaletteConfirm, window, cx| {
                model.confirm_palette(window, cx)
            }))
            .on_action(
                cx.listener(|model, _: &crate::model::opcua::FocusBrowser, window, cx| {
                    model.focus_browser(window, cx);
                }),
            )
            .on_action(cx.listener(|model, _: &FocusSend, window, cx| {
                if let Some(connection) = model.focused_connection() {
                    model.focus_serial_send(connection, window, cx);
                }
            }))
            .on_action(cx.listener(|model, _: &ShowDevice, _, cx| model.show_device_view(cx)))
            .on_action(cx.listener(|model, _: &RefreshDevice, _, cx| model.refresh_device(cx)))
            .on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
                if model.drag.is_some() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        model.drag_to(event.position, cx);
                    } else {
                        model.end_drag(cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|model, _: &MouseUpEvent, _, cx| {
                    model.end_drag(cx);
                }),
            )
            .when_some(cursor, |this, cursor| this.cursor(cursor))
            // A device file dropped anywhere becomes a proposal to review
            // (DBC, EDS, NodeSet, EDE, GSDML, CSV, Excel): read here, offline.
            // Drawing exports (QElectroTech, AutomationML, SDF, DWG/DXF) open the drawing sheet.
            .on_drop(cx.listener(|model, paths: &ExternalPaths, window, cx| {
                let paths = paths.paths();
                if !paths.is_empty()
                    && paths
                        .iter()
                        .all(|p| crate::model::drawings::is_drawing_file(p))
                {
                    model.open_drawing_files(paths.to_vec(), cx);
                } else {
                    model.import_paths(paths, window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(ui.sidebar_open, |this| {
                        this.child(
                            AnyView::from(chrome.sidebar.clone()).cached(
                                div()
                                    .flex_none()
                                    .w(px(ui.sidebar_width))
                                    .h_full()
                                    .style()
                                    .clone(),
                            ),
                        )
                    })
                    .child(content),
            )
            .map(|this| match &self.overlay {
                Overlay::None => this,
                Overlay::Palette(_) => this.child(palette::render(self, cx)),
                Overlay::Editor(_) => this.child(editor::render(self, cx)),
                Overlay::NewMenu { .. } => this.child(new_menu::render(self, window, cx)),
                Overlay::PaneMenu { .. } => this.child(pane::menu(self, window, cx)),
                Overlay::ConnectionMenu { .. } => {
                    this.child(connection_menu::render(self, window, cx))
                }
                Overlay::RemoteSite { .. } => this.child(remote::render(self, window, cx)),
                Overlay::Scan => this.child(scan::render(self, cx)),
                Overlay::InventoryExport => this.child(opcua_inventory::render_export(self, cx)),
                Overlay::InventoryOffline => {
                    this.child(opcua_inventory::render_offline(self, window, cx))
                }
                Overlay::NodeMenu { .. } => {
                    this.child(opcua_inventory::render_node_menu(self, window, cx))
                }
                Overlay::Drawings => this.child(drawings::render(self, cx)),
            })
            .child(review::render(self, cx))
            .child(confirm::render(self, cx))
            // Above every overlay: a refused command can come from any of them.
            .child(licence::render(self, cx))
            .child(toast::render(self, window, cx))
    }
}

/// Wall-clock now in milliseconds, the time base of every chart: the engine's clock (a demo run
/// may set its own).
pub(crate) fn now_ms() -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let offset = vt_engine::clock_offset_ms() as f64;
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
        + offset
}

/// `hh:mm:ss.mmm` of a Unix-epoch millisecond time, in this computer's time zone: every time on
/// screen, so one moment reads the same everywhere. Files keep UTC (vt-engine's serial capture) or
/// carry both (the reports).
pub(crate) fn clock(at_ms: u64) -> String {
    use chrono::TimeZone as _;
    i64::try_from(at_ms)
        .ok()
        .and_then(|ms| chrono::Local.timestamp_millis_opt(ms).single())
        .map_or_else(String::new, |t| t.format("%H:%M:%S%.3f").to_string())
}

/// Resize handle for the edge of a side panel; the caller places it.
pub(crate) fn resize_handle(
    id: &'static str,
    on_down: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(6.0))
        .cursor(CursorStyle::ResizeLeftRight)
        .on_mouse_down(MouseButton::Left, on_down)
}

/// Keep a growing list on its newest row, but only while the user is already
/// there: scrolling back to read stays put until they return to the end.
pub(crate) fn follow_end(scroll: &gpui::UniformListScrollHandle, count: usize, row: f32) {
    if count == 0 {
        return;
    }
    let (offset, max) = {
        let state = scroll.0.borrow();
        (
            f32::from(state.base_handle.offset().y),
            f32::from(state.base_handle.max_offset().height),
        )
    };
    if at_end(offset, max, row) {
        scroll.scroll_to_item(count - 1, gpui::ScrollStrategy::Bottom);
    }
}

/// Whether a list scrolled to `offset` (zero or negative, gpui's sign) out of
/// `max` is within two rows of its end. A list that doesn't scroll yet is.
fn at_end(offset: f32, max: f32, row: f32) -> bool {
    let slack = 2.0 * row;
    max <= slack || -offset >= max - slack
}

/// A quiet "Help: …" text link to the forum topic that answers an error.
pub(crate) fn help_link(
    id: impl Into<gpui::ElementId>,
    link: crate::help_links::HelpLink,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let theme = theme(cx);
    let url = link.url;
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_2)
        .text_size(FONT_SMALL)
        .text_color(theme.fg_muted)
        .cursor_pointer()
        .hover(|style| style.text_color(theme.accent))
        .child(vt_ui::icon(Icon::Info, ICON_SM, theme.fg_dim))
        .child(link.label)
        .on_click(move |_, _, cx| cx.open_url(url))
        .into_any_element()
}

/// The colour of a session state: live, trying, failed or idle.
pub(crate) fn state_color(state: &vt_protocol::SessionState, theme: &Theme) -> gpui::Hsla {
    use vt_protocol::SessionState;
    match state {
        SessionState::Connected | SessionState::Listening { .. } => theme.success,
        SessionState::Connecting | SessionState::Reconnecting { .. } => theme.warning,
        SessionState::Closed { error: Some(_) } => theme.danger,
        SessionState::Closed { error: None } => theme.fg_dim,
    }
}

/// A rounded square with an icon: green for the one in use, quiet otherwise.
pub(crate) fn tile(icon: Icon, active: bool, size: gpui::Pixels, theme: &Theme) -> gpui::Div {
    let (background, color) = if active {
        (theme.accent.alpha(0.16), theme.accent)
    } else if theme.dark {
        (theme.surface, theme.fg_muted)
    } else {
        (theme.fg.alpha(0.06), theme.fg_muted)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(RADIUS_MD)
        .bg(background)
        .child(vt_ui::icon(icon, size * 0.5, color))
}

/// The icon that stands for `protocol` in badges (sidebar, pane header, New menu, welcome).
pub(crate) fn protocol_icon(protocol: Protocol) -> Icon {
    match protocol {
        Protocol::Modbus => Icon::Binary,
        Protocol::Mqtt => Icon::RadioTower,
        Protocol::Bacnet => Icon::Building,
        Protocol::Opcua => Icon::Network,
        Protocol::Dnp3 => Icon::UtilityPole,
        Protocol::Enip => Icon::EthernetPort,
        Protocol::Serial => Icon::Cable,
        Protocol::S7 => Icon::Cpu,
        Protocol::Nats => Icon::Send,
        Protocol::Ble => Icon::Bluetooth,
        Protocol::Mtconnect => Icon::Factory,
        Protocol::Focas => Icon::Cog,
        Protocol::SecsGem => Icon::Microchip,
        Protocol::Can => Icon::Car,
        Protocol::Cfx => Icon::CircuitBoard,
        Protocol::Historian => Icon::Database,
    }
}

#[cfg(test)]
mod tests {
    use super::at_end;

    /// The terminal, CFX, log and traffic lists show local time. CI's computers run in UTC, where
    /// UTC and local read the same, so the check runs in a copy of this test seven hours east.
    #[cfg(unix)]
    #[test]
    fn times_on_screen_are_local() {
        const ZONE: &str = "WIB-7";
        if std::env::var("TZ").as_deref() == Ok(ZONE) {
            // 2026-10-26 08:30:05.042 UTC.
            assert_eq!(super::clock(1_793_003_405_042), "15:30:05.042");
            return;
        }
        let run = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args(["--exact", "views::tests::times_on_screen_are_local"])
            .env("TZ", ZONE)
            .output()
            .expect("the copy runs");
        let output = String::from_utf8_lossy(&run.stdout);
        assert!(
            run.status.success() && output.contains("1 passed"),
            "{output}"
        );
    }

    #[test]
    fn lists_follow_only_from_their_end() {
        // Nothing to scroll yet.
        assert!(at_end(0.0, 0.0, 24.0));
        // At the end, or a row short of it after new rows arrived.
        assert!(at_end(-480.0, 480.0, 24.0));
        assert!(at_end(-456.0, 480.0, 24.0));
        // Scrolled back to read: stay put.
        assert!(!at_end(-100.0, 480.0, 24.0));
        assert!(!at_end(0.0, 480.0, 24.0));
    }
}
