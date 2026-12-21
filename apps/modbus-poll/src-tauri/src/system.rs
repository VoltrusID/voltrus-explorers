/// Host OS name ("macos" | "ios" | "windows" | "linux") for frontend capability gating.
#[tauri::command]
pub fn platform() -> String {
    std::env::consts::OS.to_string()
}

#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only http and https links can be opened.".into());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    // No shell: `cmd /c start` would run anything after an `&` in the URL and flash a console window.
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &url])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `--demo <scenario>`: start with a simulated power meter on loopback and the master polling it, to take the
/// Microsoft Store screenshots (`scripts/screenshots-modbus-poll.ps1`). The frontend reads the scenario with
/// [`demo_scenario`] and sets up the screen (`src/demo.ts`). Only in builds that sell nothing in the app (the
/// Microsoft Store build, source builds): the direct-download and App Store builds ignore the flag.
pub const DEMO_SCENARIOS: &[&str] = &["polling", "trend", "traffic", "slave"];

/// The scenario named after `--demo`, if it is one of [`DEMO_SCENARIOS`].
pub fn demo_from_args(args: &[String]) -> Option<String> {
    let at = args.iter().position(|a| a == "--demo")?;
    let name = args.get(at + 1)?;
    DEMO_SCENARIOS
        .contains(&name.as_str())
        .then(|| name.clone())
}

/// Builds that may run a demo: not the App Store, licence-key or self-updating direct builds.
const DEMO_ALLOWED: bool = cfg!(not(any(
    feature = "store",
    feature = "keys",
    feature = "license",
    feature = "updater"
)));

#[tauri::command]
pub fn demo_scenario() -> Option<String> {
    if !DEMO_ALLOWED {
        return None;
    }
    demo_from_args(&std::env::args().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn demo_takes_a_known_scenario_only() {
        assert_eq!(
            demo_from_args(&args(&["app", "--demo", "trend"])).as_deref(),
            Some("trend")
        );
        assert_eq!(demo_from_args(&args(&["app", "--demo", "nope"])), None);
        assert_eq!(demo_from_args(&args(&["app", "--demo"])), None);
        assert_eq!(demo_from_args(&args(&["app"])), None);
    }
}
