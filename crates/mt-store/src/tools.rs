//! "Only in Voltrus Tools": what the Explorer's frontend needs to show Voltrus Tools (the all-protocol app) and to hand
//! the current connection over to it. The panel, hints and copy live in mt-ui (`ToolsUpsell`); the rules are in
//! `docs/tools-upsell.md`.
//!
//! - [`tools_info`] says which build this is, because App Store builds must not point to a purchase outside the App
//!   Store (guidelines 3.1.1 and 3.1.3): the frontend then shows no prices, no voltrus.id links and no purchase words,
//!   only the Mac App Store page of Voltrus Tools and the handoff.
//! - [`tools_open`] opens a `voltrus-voltrus-tools://open?…` link (read by Voltrus Tools' `vt_app_core::handoff`) and
//!   says whether an app took it, so the frontend can offer the download when Voltrus Tools is not installed.

use serde::Serialize;

/// The URL scheme Voltrus Tools registers.
pub const SCHEME: &str = "voltrus-voltrus-tools";

/// Id of the Help menu item (macOS) that opens the panel.
pub const MENU_ID: &str = "mt-only-in-tools";
/// Its label.
pub const MENU_LABEL: &str = "Only in Voltrus Tools…";
/// Event the menu item sends; mt-ui's `ToolsUpsell` opens the panel on it.
pub const PANEL_EVENT: &str = "mt-tools-panel";

/// The longest handoff link accepted.
const MAX_LINK: usize = 2048;

/// How this copy of the app was distributed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// Mac App Store or iOS App Store (`store` feature): no links to purchases outside the App Store.
    AppStore,
    /// Direct download (`license` or `keys` feature).
    Direct,
    /// Built from source or by CI without a sales feature.
    Source,
}

/// This build's channel.
pub fn channel() -> Channel {
    if cfg!(feature = "store") {
        Channel::AppStore
    } else if cfg!(any(feature = "license", feature = "keys")) {
        Channel::Direct
    } else {
        Channel::Source
    }
}

/// What the frontend reads once.
#[derive(Debug, Clone, Serialize)]
pub struct ToolsInfo {
    pub channel: Channel,
    /// `macos`, `ios`, `windows` or `linux`.
    pub os: &'static str,
    /// Voltrus Tools runs on this system, so "Open in Voltrus Tools" is offered (not on iOS).
    pub handoff: bool,
}

fn os() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

/// The build's channel and system.
#[tauri::command]
pub fn tools_info() -> ToolsInfo {
    let os = os();
    ToolsInfo {
        channel: channel(),
        os,
        handoff: matches!(os, "macos" | "windows" | "linux"),
    }
}

/// What happened to a handoff link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenOutcome {
    /// An app took the link: Voltrus Tools is installed.
    Opened,
    /// No app handles the scheme: Voltrus Tools is not installed.
    Missing,
    /// The link was handed to the system, which does not say whether an app took it (Windows, Linux).
    Unknown,
}

/// Only `voltrus-voltrus-tools://open…` links, short and on one line, are opened.
pub fn valid_link(link: &str) -> bool {
    let prefix = format!("{SCHEME}://open");
    link.len() <= MAX_LINK
        && link
            .get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
        && !link.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// Reads the opener's exit status. macOS `open` fails exactly when no app handles the scheme; `xdg-open` fails then
/// too but may also succeed by handing an unknown scheme to a browser; Windows' `rundll32` never says.
pub fn outcome(os: &str, success: bool) -> OpenOutcome {
    match (os, success) {
        ("macos", true) => OpenOutcome::Opened,
        ("macos" | "linux", false) => OpenOutcome::Missing,
        _ => OpenOutcome::Unknown,
    }
}

/// Opens a handoff link in Voltrus Tools.
#[tauri::command]
pub async fn tools_open(link: String) -> Result<OpenOutcome, String> {
    if !valid_link(&link) {
        return Err("not a Voltrus Tools link".into());
    }
    tauri::async_runtime::spawn_blocking(move || run_opener(&link))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(target_os = "macos")]
fn run_opener(link: &str) -> Result<OpenOutcome, String> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg(link)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    Ok(outcome("macos", status.success()))
}

#[cfg(windows)]
fn run_opener(link: &str) -> Result<OpenOutcome, String> {
    std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", link])
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(outcome("windows", true))
}

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn run_opener(link: &str) -> Result<OpenOutcome, String> {
    let status = std::process::Command::new("xdg-open")
        .arg(link)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    Ok(outcome("linux", status.success()))
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn run_opener(_link: &str) -> Result<OpenOutcome, String> {
    Err("Voltrus Tools runs on macOS, Windows and Linux".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_handoff_links_are_opened() {
        assert!(valid_link(
            "voltrus-voltrus-tools://open?v=1&from=modbus-poll&kind=modbus-tcp&host=10.0.0.5"
        ));
        assert!(valid_link("voltrus-voltrus-tools://open"));
        assert!(!valid_link("voltrus-voltrus-tools://connect?code=x"));
        assert!(!valid_link("https://voltrus.id/voltrus-tools/"));
        assert!(!valid_link("file:///etc/passwd"));
        assert!(!valid_link("voltrus-voltrus-tools://open?name=a b"));
        assert!(!valid_link("voltrus-voltrus-tools://open?name=a\nb"));
        assert!(!valid_link(&format!(
            "voltrus-voltrus-tools://open?name={}",
            "x".repeat(MAX_LINK)
        )));
    }

    #[test]
    fn the_channel_follows_the_build_features() {
        let expected = if cfg!(feature = "store") {
            Channel::AppStore
        } else if cfg!(any(feature = "license", feature = "keys")) {
            Channel::Direct
        } else {
            Channel::Source
        };
        assert_eq!(channel(), expected);
        assert_eq!(
            serde_json::to_value(Channel::AppStore).unwrap(),
            serde_json::json!("app_store")
        );
    }

    #[test]
    fn opener_status_is_read_per_system() {
        assert_eq!(outcome("macos", true), OpenOutcome::Opened);
        assert_eq!(outcome("macos", false), OpenOutcome::Missing);
        assert_eq!(outcome("linux", false), OpenOutcome::Missing);
        assert_eq!(outcome("linux", true), OpenOutcome::Unknown);
        assert_eq!(outcome("windows", true), OpenOutcome::Unknown);
    }
}
