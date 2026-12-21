//! "Report a problem or suggest something…": an email to support, written by the user in their own mail app. Nothing
//! is sent by the app itself: the message is prefilled only with the app's name and version, the build and the
//! system, and no logs or data go with it. The same mail Voltrus Tools writes (`vt-app/src/feedback.rs`).
//!
//! [`setup`](crate::setup) adds the command to the Help menu on macOS; the About dialogs call [`report_problem`].

use tauri::{AppHandle, Runtime};

/// Where problem reports and suggestions go.
pub const SUPPORT_EMAIL: &str = "support@voltrus.id";

/// Id of the Help menu item.
pub const MENU_ID: &str = "mt-report-problem";

/// Label of the menu item and the About button.
pub const LABEL: &str = "Report a problem or suggest something…";

/// Which build this is: App Store, direct download or built from source.
pub fn flavour() -> &'static str {
    if cfg!(feature = "store") {
        "Mac App Store"
    } else if cfg!(feature = "msstore") {
        "Microsoft Store"
    } else if cfg!(any(feature = "license", feature = "keys")) {
        "direct download"
    } else {
        "source build"
    }
}

/// The `mailto:` link for this copy of the app.
pub fn mailto_for<R: Runtime>(app: &AppHandle<R>) -> String {
    let info = app.package_info();
    mailto(
        &info.name,
        &info.version.to_string(),
        flavour(),
        &os_description(),
    )
}

/// `mailto:support@voltrus.id?subject=…&body=…`, the body holding only the app, version, build and system, then a
/// blank line to write in.
pub fn mailto(app: &str, version: &str, flavour: &str, os: &str) -> String {
    let subject = format!("{app} {version} feedback");
    let body = format!("{app} {version} ({flavour})\r\n{os}\r\n\r\n");
    format!(
        "mailto:{SUPPORT_EMAIL}?subject={}&body={}",
        encode(&subject),
        encode(&body)
    )
}

/// Opens the mail in the user's mail app.
pub fn open<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    open_link(&mailto_for(app))
}

/// The `mailto:` link, for the frontend's fallback where the app can't hand it to the system itself (iOS).
#[tauri::command]
pub fn report_problem_link<R: Runtime>(app: AppHandle<R>) -> String {
    mailto_for(&app)
}

/// Opens the prefilled mail to support. Errors where no mail app can be started from here (iOS); the frontend then
/// opens [`report_problem_link`] itself.
#[tauri::command]
pub fn report_problem<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    open(&app)
}

#[cfg(target_os = "macos")]
fn open_link(link: &str) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(link)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
fn open_link(link: &str) -> Result<(), String> {
    // Not `cmd /C start`: cmd would split the link at its `&`.
    std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", link])
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn open_link(link: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(link)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn open_link(_link: &str) -> Result<(), String> {
    Err("not available".into())
}

/// Percent-encode everything but RFC 3986's unreserved characters (UTF-8).
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The system's name and version, e.g. "macOS 15.2", "Microsoft Windows [Version 10.0.22631.4602]",
/// "Ubuntu 24.04.1 LTS".
pub fn os_description() -> String {
    os_version().unwrap_or_else(|| std::env::consts::OS.to_owned())
}

#[cfg(target_os = "macos")]
fn os_version() -> Option<String> {
    // Readable in the App Sandbox too.
    let plist = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let after = plist.split("<key>ProductVersion</key>").nth(1)?;
    let version = after.split("<string>").nth(1)?.split("</string>").next()?;
    Some(format!("macOS {}", version.trim()))
}

#[cfg(windows)]
fn os_version() -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    // No console window flashes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("cmd")
        .args(["/C", "ver"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(target_os = "ios")]
fn os_version() -> Option<String> {
    Some("iOS".to_owned())
}

#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
fn os_version() -> Option<String> {
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    release.lines().find_map(|line| {
        line.strip_prefix("PRETTY_NAME=")
            .map(|name| name.trim_matches('"').to_owned())
    })
}

/// macOS: Tauri's default menu with the command, and "Only in Voltrus Tools…", added to its Help menu.
#[cfg(target_os = "macos")]
pub(crate) fn menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{HELP_SUBMENU_ID, Menu, MenuItem};
    let menu = Menu::default(app)?;
    if let Some(help) = menu
        .get(HELP_SUBMENU_ID)
        .and_then(|item| item.as_submenu().cloned())
    {
        help.append(&MenuItem::with_id(app, MENU_ID, LABEL, true, None::<&str>)?)?;
        help.append(&MenuItem::with_id(
            app,
            crate::tools::MENU_ID,
            crate::tools::MENU_LABEL,
            true,
            None::<&str>,
        )?)?;
    }
    Ok(menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_holds_only_app_version_build_and_system() {
        let link = mailto("CAN Explorer", "1.3.0", "direct download", "macOS 15.2");
        assert_eq!(
            link,
            "mailto:support@voltrus.id\
             ?subject=CAN%20Explorer%201.3.0%20feedback\
             &body=CAN%20Explorer%201.3.0%20%28direct%20download%29%0D%0AmacOS%2015.2%0D%0A%0D%0A"
        );
    }

    #[test]
    fn reserved_and_unicode_characters_are_encoded() {
        let link = mailto(
            "MC & FINS Explorer",
            "1.0.1",
            "source build",
            "Microsoft Windows [Version 10.0] & ü?=#",
        );
        let body = link.split("&body=").nth(1).unwrap();
        assert!(
            !body.contains(['&', '?', '=', '#', '[', ' ', 'ü']),
            "{body}"
        );
        assert!(body.contains("%26") && body.contains("%C3%BC") && body.contains("%5B"));
        assert_eq!(link.matches('?').count(), 1);
        assert_eq!(link.matches('&').count(), 1);
    }

    #[test]
    fn the_system_is_named() {
        assert!(!os_description().is_empty());
    }
}
