//! Linux: the AppImage puts itself in the desktop's application list and
//! registers itself for the app's link schemes (`voltrus-voltrus-tools:`, the
//! Voltrus sign-in redirect, and `voltrus-tools:`, "Open in Voltrus Tools"),
//! so the browser can hand the sign-in back (`crate::deep_link`).
//!
//! At each launch from an AppImage (the `APPIMAGE` variable its runtime
//! sets) it writes `id.voltrus.tools.desktop` in
//! `$XDG_DATA_HOME/applications` (`~/.local/share/applications`) with the
//! AppImage's current path, and the icon beside it, when they differ from
//! what is there. Then `xdg-mime` makes it the default for both schemes.
//! A failure is ignored: the app works without it, only the sign-in through
//! the browser doesn't come back. Moving the AppImage and starting it again
//! updates the entry; deleting the entry file undoes it.

use std::path::{Path, PathBuf};

use vt_app_core::links::Build;

/// The direct download's schemes: Linux has no App Store build.
const SCHEMES: [&str; 2] = Build::Direct.schemes();

/// The desktop entry's file name (and the icon's name), after the app id.
const ENTRY: &str = "id.voltrus.tools.desktop";
const ICON: &str = "id.voltrus.tools";

/// From an AppImage: write the entry and register the schemes, in the
/// background. Anything else (a source build, `cargo run`): nothing.
pub fn register_appimage() {
    let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from) else {
        return;
    };
    let Some(data) = data_home() else {
        return;
    };
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
    let _ = std::thread::Builder::new()
        .name("vt-desktop-entry".into())
        .spawn(move || {
            if let Err(error) = register(&appimage, appdir.as_deref(), &data, true) {
                eprintln!("voltrus-tools: could not register the desktop entry: {error}");
            }
        });
}

fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|dir| !dir.is_empty())
                .map(|home| PathBuf::from(home).join(".local/share"))
        })
}

/// Write the entry and icon under `data`; `tools`: then run
/// `update-desktop-database` and `xdg-mime` (never in tests: they change the
/// desktop of whoever runs them).
fn register(
    appimage: &Path,
    appdir: Option<&Path>,
    data: &Path,
    tools: bool,
) -> std::io::Result<()> {
    let applications = data.join("applications");
    let file = applications.join(ENTRY);
    let entry = desktop_entry(appimage);
    // The icon from inside the AppImage, into the user's icon theme.
    if let Some(source) = appdir.map(|dir| dir.join(format!("{ICON}.png"))) {
        let icons = data.join("icons/hicolor/256x256/apps");
        let target = icons.join(format!("{ICON}.png"));
        if source.is_file() && !target.is_file() {
            std::fs::create_dir_all(&icons)?;
            std::fs::copy(&source, &target)?;
        }
    }
    if std::fs::read_to_string(&file).ok().as_deref() == Some(entry.as_str()) {
        return Ok(());
    }
    std::fs::create_dir_all(&applications)?;
    std::fs::write(&file, entry)?;
    if !tools {
        return Ok(());
    }
    // Both are optional desktop tools: without them the entry still lists
    // the app, and most desktops read MimeType= on their own.
    let _ = std::process::Command::new("update-desktop-database")
        .arg(&applications)
        .status();
    for scheme in SCHEMES {
        let _ = std::process::Command::new("xdg-mime")
            .args(["default", ENTRY, &format!("x-scheme-handler/{scheme}")])
            .status();
    }
    Ok(())
}

/// The entry for the AppImage at `appimage`.
fn desktop_entry(appimage: &Path) -> String {
    let mime: String = SCHEMES
        .iter()
        .map(|scheme| format!("x-scheme-handler/{scheme};"))
        .collect();
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Voltrus Tools\n\
         Comment=Industrial protocol tools in one native app\n\
         Exec={} %u\n\
         Icon={ICON}\n\
         Terminal=false\n\
         Categories=Development;Engineering;\n\
         StartupWMClass=id.voltrus.tools\n\
         MimeType={mime}\n",
        quote_exec(&appimage.to_string_lossy())
    )
}

/// A path as one argument of `Exec=`: in double quotes, with `"`, `` ` ``,
/// `$` and `\` escaped, and `%` doubled (Desktop Entry Specification,
/// "The Exec key").
fn quote_exec(path: &str) -> String {
    let mut quoted = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    // The entry file escapes backslashes once more.
    quoted.replace('\\', "\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_starts_the_appimage_with_the_link() {
        let entry = desktop_entry(Path::new(
            "/home/a b/Apps/Voltrus-Tools-1.4.7-x86_64.AppImage",
        ));
        assert!(
            entry.contains("\nExec=\"/home/a b/Apps/Voltrus-Tools-1.4.7-x86_64.AppImage\" %u\n")
        );
        assert!(entry.contains(
            "\nMimeType=x-scheme-handler/voltrus-voltrus-tools;x-scheme-handler/voltrus-tools;\n"
        ));
    }

    #[test]
    fn odd_characters_in_the_path_stay_one_argument() {
        assert_eq!(quote_exec("/x/100%/a\"b$c"), r#""/x/100%%/a\\"b\\$c""#);
    }

    #[test]
    fn writes_the_entry_and_icon_once() {
        let dir = tempfile::tempdir().unwrap();
        let appdir = dir.path().join("appdir");
        std::fs::create_dir_all(&appdir).unwrap();
        std::fs::write(appdir.join(format!("{ICON}.png")), b"png").unwrap();
        let data = dir.path().join("share");
        let appimage = Path::new("/opt/Voltrus-Tools.AppImage");
        register(appimage, Some(&appdir), &data, false).unwrap();
        let file = data.join("applications").join(ENTRY);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            desktop_entry(appimage)
        );
        assert!(
            data.join(format!("icons/hicolor/256x256/apps/{ICON}.png"))
                .is_file()
        );
        // Moved: the entry follows.
        let moved = Path::new("/home/u/Voltrus-Tools.AppImage");
        register(moved, Some(&appdir), &data, false).unwrap();
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("/home/u/Voltrus-Tools.AppImage")
        );
    }
}
