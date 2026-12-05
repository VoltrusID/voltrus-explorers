//! "Report a problem or suggest something…": an email to support, written
//! by the user in their own mail app. Nothing is sent by the app itself: the
//! message is prefilled only with the version, the build and the system, and
//! no logs or data go with it.

/// Where problem reports and suggestions go.
pub const SUPPORT_EMAIL: &str = "support@voltrus.id";

/// Which build this is: App Store, direct download or built from source.
pub fn flavour() -> &'static str {
    if vt_store::store_build() {
        "Mac App Store"
    } else if vt_store::license_build() {
        "direct download"
    } else {
        "source build"
    }
}

/// The `mailto:` link for this copy, asked when the user picks the command.
pub fn mailto_here() -> String {
    mailto(env!("CARGO_PKG_VERSION"), flavour(), &os_description())
}

/// `mailto:support@voltrus.id?subject=…&body=…`, the body holding only the
/// version, build and system, then a blank line to write in.
pub fn mailto(version: &str, flavour: &str, os: &str) -> String {
    let subject = format!("Voltrus Tools {version} feedback");
    let body = format!("Voltrus Tools {version} ({flavour})\r\n{os}\r\n\r\n");
    format!(
        "mailto:{SUPPORT_EMAIL}?subject={}&body={}",
        encode(&subject),
        encode(&body)
    )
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

/// The system's name and version, e.g. "macOS 15.2", "Microsoft Windows
/// [Version 10.0.22631.4602]", "Ubuntu 24.04.1 LTS".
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

#[cfg(not(any(target_os = "macos", windows)))]
fn os_version() -> Option<String> {
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    release.lines().find_map(|line| {
        line.strip_prefix("PRETTY_NAME=")
            .map(|name| name.trim_matches('"').to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_holds_only_version_build_and_system() {
        let link = mailto("1.1.2", "Mac App Store", "macOS 15.2");
        assert_eq!(
            link,
            "mailto:support@voltrus.id\
             ?subject=Voltrus%20Tools%201.1.2%20feedback\
             &body=Voltrus%20Tools%201.1.2%20%28Mac%20App%20Store%29%0D%0AmacOS%2015.2%0D%0A%0D%0A"
        );
    }

    #[test]
    fn reserved_and_unicode_characters_are_encoded() {
        let link = mailto(
            "1.1.2",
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
        assert!(mailto_here().starts_with("mailto:support@voltrus.id?subject=Voltrus%20Tools%20"));
    }
}
