//! Every app command, its shortcut and its menu entry.

use gpui::{Action, KeyBinding, Menu, MenuItem, OsAction, actions};

actions!(
    voltrus_tools,
    [
        Quit,
        ReportProblem,
        OpenForum,
        InstallCommandLineTool,
        ToggleCommandPalette,
        NewTab,
        NewConnection,
        NewSimulator,
        ShowSettings,
        Minimize,
        Zoom,
        ToggleSidebar,
        ToggleInspector,
        SplitRight,
        SplitDown,
        ClosePane,
        NextTab,
        PreviousTab,
        ToggleSession,
        ShowPoints,
        ShowTrend,
        ShowTraffic,
        ShowLog,
        SelectNextPoint,
        SelectPreviousPoint,
        ChooseTheme,
        Dismiss,
        PaletteUp,
        PaletteDown,
        PaletteConfirm,
        FocusSend,
        SendHistoryPrevious,
        SendHistoryNext,
        SendMacro1,
        SendMacro2,
        SendMacro3,
        SendMacro4,
        SendMacro5,
        SendMacro6,
        SendMacro7,
        SendMacro8,
        SendMacro9,
        ShowDevice,
        RefreshDevice,
        ToggleAssistant,
        ImportDocument,
        ToggleWatchList,
        AddToWatchList,
    ]
);

pub const WORKSPACE: &str = "Workspace";
pub const PALETTE: &str = "Palette";
pub const EDITOR: &str = "Editor";
/// A serial pane's send bar: ↑↓ walk its history, ⌃1…⌃9 send macros.
pub const SERIAL_SEND: &str = "SerialSend";
/// Pane shortcuts: the workspace, but not behind the editor sheet or palette.
const PANE_KEYS: &str = "Workspace && !Editor && !Palette";
/// Where ↑↓ move through points: as above, and not while a text field has
/// focus, so they never retarget the inspector's write.
const POINT_KEYS: &str = "Workspace && !Editor && !Palette && !TextInput";

pub fn key_bindings() -> Vec<KeyBinding> {
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let key = |keys: &str| format!("{primary}-{keys}");
    vec![
        KeyBinding::new(&key("q"), Quit, None),
        KeyBinding::new(&key("k"), ToggleCommandPalette, None),
        KeyBinding::new(&key("shift-p"), ToggleCommandPalette, None),
        KeyBinding::new(&key("t"), NewTab, None),
        KeyBinding::new(&key("n"), NewConnection, None),
        KeyBinding::new(&key("shift-n"), NewSimulator, None),
        KeyBinding::new(&key(","), ShowSettings, None),
        KeyBinding::new(&key("b"), ToggleSidebar, None),
        KeyBinding::new(&key("i"), ToggleInspector, None),
        KeyBinding::new(&key("d"), SplitRight, Some(PANE_KEYS)),
        KeyBinding::new(&key("shift-d"), SplitDown, Some(PANE_KEYS)),
        KeyBinding::new(&key("w"), ClosePane, Some(PANE_KEYS)),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        KeyBinding::new(&key("shift-]"), NextTab, None),
        KeyBinding::new(&key("shift-["), PreviousTab, None),
        KeyBinding::new(&key("enter"), ToggleSession, Some(PANE_KEYS)),
        KeyBinding::new(&key("1"), ShowPoints, Some(PANE_KEYS)),
        KeyBinding::new(&key("2"), ShowTrend, Some(PANE_KEYS)),
        KeyBinding::new(&key("3"), ShowTraffic, Some(PANE_KEYS)),
        KeyBinding::new(&key("4"), ShowLog, Some(PANE_KEYS)),
        KeyBinding::new("down", SelectNextPoint, Some(POINT_KEYS)),
        KeyBinding::new("up", SelectPreviousPoint, Some(POINT_KEYS)),
        KeyBinding::new("escape", Dismiss, Some(WORKSPACE)),
        KeyBinding::new("up", PaletteUp, Some(PALETTE)),
        KeyBinding::new("down", PaletteDown, Some(PALETTE)),
        KeyBinding::new("enter", PaletteConfirm, Some(PALETTE)),
        KeyBinding::new("escape", Dismiss, Some(PALETTE)),
        // ⌘L is the assistant everywhere; the serial send bar moved to ⇧⌘L.
        KeyBinding::new(&key("l"), ToggleAssistant, None),
        KeyBinding::new(&key("j"), ToggleWatchList, None),
        KeyBinding::new(&key("shift-j"), AddToWatchList, Some(POINT_KEYS)),
        KeyBinding::new(&key("shift-l"), FocusSend, Some(PANE_KEYS)),
        KeyBinding::new("up", SendHistoryPrevious, Some(SERIAL_SEND)),
        KeyBinding::new("down", SendHistoryNext, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-1", SendMacro1, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-2", SendMacro2, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-3", SendMacro3, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-4", SendMacro4, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-5", SendMacro5, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-6", SendMacro6, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-7", SendMacro7, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-8", SendMacro8, Some(SERIAL_SEND)),
        KeyBinding::new("ctrl-9", SendMacro9, Some(SERIAL_SEND)),
        KeyBinding::new(&key("5"), ShowDevice, Some(PANE_KEYS)),
        KeyBinding::new(&key("r"), RefreshDevice, Some(PANE_KEYS)),
    ]
    .into_iter()
    // ⌘M is macOS's Minimize; Windows and Linux minimise from the caption.
    .chain(cfg!(target_os = "macos").then(|| KeyBinding::new("cmd-m", Minimize, None)))
    .collect()
}

/// The menu bar (macOS). The app has one window, so its "new" commands are
/// about tabs and connections:
///
/// - **New Tab** (⌘T): the "+" at the end of the tab strip. Pick a saved
///   connection to open in a tab, or start a new one or a demo.
/// - **New Connection…** (⌘N) and **New Simulator…** (⇧⌘N): the protocol
///   menus of the sidebar's "+" buttons.
/// - **Command Palette** (⌘K, also ⇧⌘P): every command and connection.
/// - **Settings…** (⌘,).
///
/// Windows and Linux show no menu bar: the palette lists these there (Ctrl
/// for ⌘). `main` puts About and, in sold builds, Voltrus Tools Pro… first
/// in the app menu.
pub fn menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "Voltrus Tools".into(),
            items: vec![
                MenuItem::action("Settings…", ShowSettings),
                MenuItem::action("Choose Theme…", ChooseTheme),
                MenuItem::separator(),
                MenuItem::action("Quit Voltrus Tools", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("New Connection…", NewConnection),
                MenuItem::action("New Simulator…", NewSimulator),
                MenuItem::action("Import a Device File…", ImportDocument),
                MenuItem::separator(),
                MenuItem::action("Close Pane", ClosePane),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Cut", vt_ui::text_input::Cut, OsAction::Cut),
                MenuItem::os_action("Copy", vt_ui::text_input::Copy, OsAction::Copy),
                MenuItem::os_action("Paste", vt_ui::text_input::Paste, OsAction::Paste),
                MenuItem::os_action(
                    "Select All",
                    vt_ui::text_input::SelectAll,
                    OsAction::SelectAll,
                ),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Command Palette", ToggleCommandPalette),
                MenuItem::separator(),
                MenuItem::action("Points", ShowPoints),
                MenuItem::action("Trend", ShowTrend),
                MenuItem::action("Traffic", ShowTraffic),
                MenuItem::action("Log", ShowLog),
                MenuItem::action("Device (S7 PLC)", ShowDevice),
                MenuItem::action("Read Device Again", RefreshDevice),
                MenuItem::separator(),
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::action("Toggle Inspector", ToggleInspector),
                MenuItem::action("Assistant", ToggleAssistant),
                MenuItem::action("Watch List", ToggleWatchList),
                MenuItem::action("Add to Watch List", AddToWatchList),
            ],
        },
        Menu {
            name: "Session".into(),
            items: vec![
                MenuItem::action("Connect or Disconnect", ToggleSession),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
                MenuItem::separator(),
                MenuItem::action("Next Tab", NextTab),
                MenuItem::action("Previous Tab", PreviousTab),
            ],
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Report a Problem or Suggest Something…", ReportProblem),
                MenuItem::action("Community Forum…", OpenForum),
            ],
        },
    ]
}

/// The Voltrus community forum (Help › Community Forum…).
pub const FORUM_URL: &str = "https://forum.voltrus.id";

/// The shortcut that runs `action`, spelled the way the app writes hints
/// (`⌘T`, `⇧⌘N`; [`vt_ui::shortcut`] turns ⌘ into Ctrl off macOS). Tooltips
/// and hints take it from the key bindings, so they always name the key that
/// does what the button does.
pub fn shortcut_of(action: &dyn Action) -> Option<String> {
    let binding = key_bindings()
        .into_iter()
        .find(|binding| binding.action().partial_eq(action) && binding.keystrokes().len() == 1)?;
    Some(mac_spelling(&binding.keystrokes()[0].unparse()))
}

/// A tooltip naming a command and its shortcut: `New tab  ⌘T`.
pub fn tip(label: &str, action: &dyn Action) -> String {
    match shortcut_of(action) {
        Some(keys) => format!("{label}  {keys}"),
        None => label.to_owned(),
    }
}

/// `cmd-shift-n` → `⇧⌘N`, in macOS's modifier order (⌃⌥⇧⌘). Off macOS the
/// bindings use Ctrl where macOS uses ⌘, so `ctrl` is written ⌘ there.
fn mac_spelling(keystroke: &str) -> String {
    let mut parts: Vec<&str> = keystroke.split('-').collect();
    // `cmd--` (the minus key) splits into an empty last part.
    let key = match parts.pop() {
        Some("") => "-".to_owned(),
        Some(key) => key.to_owned(),
        None => String::new(),
    };
    let has = |name: &str| parts.contains(&name);
    let mac = cfg!(target_os = "macos");
    let mut out = String::new();
    if mac && has("ctrl") {
        out.push('⌃');
    }
    if has("alt") {
        out.push('⌥');
    }
    if has("shift") {
        out.push('⇧');
    }
    if has("cmd") || (!mac && has("ctrl")) {
        out.push('⌘');
    }
    out.push_str(&match key.as_str() {
        "enter" => "↩".to_owned(),
        "escape" => "esc".to_owned(),
        "tab" => "Tab".to_owned(),
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        key => key.to_uppercase(),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu_actions(items: &[MenuItem], out: &mut Vec<&'static str>) {
        for item in items {
            match item {
                MenuItem::Action { action, .. } => out.push(action.name()),
                MenuItem::Submenu(menu) => menu_actions(&menu.items, out),
                _ => {}
            }
        }
    }

    /// The one model: ⌘T a new tab (the tab strip's "+"), ⌘N a new
    /// connection, ⇧⌘N a new simulator, ⌘K the palette, ⌘, Settings. Each is
    /// in the menu bar, which shows the shortcut from these bindings.
    #[test]
    fn new_tab_connection_palette_and_settings_have_one_shortcut_each() {
        assert_eq!(shortcut_of(&NewTab).as_deref(), Some("⌘T"));
        assert_eq!(shortcut_of(&NewConnection).as_deref(), Some("⌘N"));
        assert_eq!(shortcut_of(&NewSimulator).as_deref(), Some("⇧⌘N"));
        assert_eq!(shortcut_of(&ToggleCommandPalette).as_deref(), Some("⌘K"));
        assert_eq!(shortcut_of(&ShowSettings).as_deref(), Some("⌘,"));
        assert_eq!(shortcut_of(&ToggleAssistant).as_deref(), Some("⌘L"));
        assert_eq!(shortcut_of(&FocusSend).as_deref(), Some("⇧⌘L"));
        assert_eq!(shortcut_of(&Quit).as_deref(), Some("⌘Q"));
        assert_eq!(
            shortcut_of(&Minimize).as_deref(),
            cfg!(target_os = "macos").then_some("⌘M")
        );

        let mut names = Vec::new();
        for menu in menus() {
            menu_actions(&menu.items, &mut names);
        }
        for action in [
            NewTab.name(),
            NewConnection.name(),
            NewSimulator.name(),
            ToggleCommandPalette.name(),
            ShowSettings.name(),
            Minimize.name(),
            Zoom.name(),
            NextTab.name(),
            PreviousTab.name(),
            ReportProblem.name(),
            OpenForum.name(),
        ] {
            assert!(names.contains(&action), "{action} is in a menu");
        }
    }

    /// No two commands share a keystroke where both can be active.
    #[test]
    fn global_shortcuts_are_unique() {
        let mut seen: Vec<(String, &'static str)> = Vec::new();
        for binding in key_bindings().iter().filter(|b| b.predicate().is_none()) {
            let keys = binding.keystrokes()[0].unparse();
            if let Some((_, other)) = seen.iter().find(|(k, _)| *k == keys) {
                // Several keys may run one command (⌘K and ⇧⌘P), never one key two.
                assert_eq!(*other, binding.action().name(), "{keys} runs two commands");
            }
            seen.push((keys, binding.action().name()));
        }
    }

    #[test]
    fn tooltips_name_the_shortcut_of_their_command() {
        assert_eq!(tip("New tab", &NewTab), "New tab  ⌘T");
        assert_eq!(tip("New simulator", &NewSimulator), "New simulator  ⇧⌘N");
        assert_eq!(tip("Report a problem", &ReportProblem), "Report a problem");
    }

    #[test]
    fn keystrokes_are_spelled_the_mac_way() {
        assert_eq!(mac_spelling("cmd-shift-n"), "⇧⌘N");
        assert_eq!(mac_spelling("cmd-,"), "⌘,");
        assert_eq!(mac_spelling("cmd-enter"), "⌘↩");
        assert_eq!(mac_spelling("alt-cmd--"), "⌥⌘-");
        let ctrl = mac_spelling("ctrl-t");
        assert_eq!(
            ctrl,
            if cfg!(target_os = "macos") {
                "⌃T"
            } else {
                "⌘T"
            }
        );
    }
}
