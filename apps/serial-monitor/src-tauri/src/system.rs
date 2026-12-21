#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = std::process::Command::new("open");
        c.arg(&url);
        c
    };
    // Not `cmd /c start`: cmd splits the URL at `&` (query strings).
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", &url]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut command = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&url);
        c
    };
    command.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// The Pro dialog's Buy button (`packages/mt-ui/src/pro.tsx`) opens the console checkout through this name,
/// which the apps with mt-connect provide; only https pages are opened.
#[tauri::command]
pub fn connect_open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Only https links can be opened.".into());
    }
    open_url(url)
}
