//! Voltrus Tools ▸ Install Command-Line Tool… (macOS, direct download):
//! link the `voltrus` binary shipped in the bundle
//! (`Contents/MacOS/voltrus`) into `/usr/local/bin`, as other Mac developer
//! tools do. macOS asks for an administrator's password; nothing else
//! changes. The Mac App Store build has no `voltrus` and no menu item: an
//! app in the sandbox can't put a tool on `PATH` (docs/cli.md).

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the link goes.
pub const LINK: &str = "/usr/local/bin/voltrus";

/// Whether this build offers the menu item.
pub const fn offered() -> bool {
    cfg!(target_os = "macos") && !vt_store::store_build()
}

/// The `voltrus` next to the running app's binary, if the bundle has one.
pub fn bundled() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let cli = exe.parent()?.join("voltrus");
    cli.is_file().then_some(cli)
}

/// AppleScript text, quoted.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A POSIX shell word in single quotes.
fn shell(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

/// The AppleScript that links `cli` into `/usr/local/bin` with an
/// administrator's approval and says how it went.
pub fn script(cli: &Path) -> String {
    let command = format!("mkdir -p /usr/local/bin && ln -sf {} {LINK}", shell(cli));
    format!(
        "try\n\
         do shell script {} with administrator privileges with prompt {}\n\
         display alert {} message {}\n\
         on error message number code\n\
         if code is not -128 then display alert {} message message as critical\n\
         end try",
        quoted(&command),
        quoted("Voltrus Tools wants to link the voltrus command-line tool into /usr/local/bin."),
        quoted("The voltrus command is installed"),
        quoted(
            "Open Terminal and run: voltrus --help. To use it from Claude Desktop, Cursor or VS Code, add the MCP server \"voltrus mcp\" (voltrus.id/tools/cli)."
        ),
        quoted("The command-line tool wasn't installed"),
    )
}

/// Run the install in the background: the password prompt and the result
/// are macOS dialogs, so the window never waits.
pub fn install() {
    let script = match bundled() {
        Some(cli) => script(&cli),
        None => format!(
            "display alert {} message {} as critical",
            quoted("This copy has no command-line tool"),
            quoted("Download Voltrus Tools from voltrus.id to get the voltrus command.")
        ),
    };
    std::thread::spawn(move || {
        if let Err(error) = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(&script)
            .status()
        {
            eprintln!("install command-line tool: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_links_the_bundled_tool_with_approval() {
        let text = script(Path::new(
            "/Applications/Voltrus Tools.app/Contents/MacOS/voltrus",
        ));
        assert!(text.contains(
            "ln -sf '/Applications/Voltrus Tools.app/Contents/MacOS/voltrus' /usr/local/bin/voltrus"
        ));
        assert!(text.contains("with administrator privileges"));
        // Cancelling the password prompt (-128) shows no error.
        assert!(text.contains("-128"));
    }

    #[test]
    fn quotes_survive_both_languages() {
        assert_eq!(quoted("a \"b\""), "\"a \\\"b\\\"\"");
        assert_eq!(shell(Path::new("/x/it's")), "'/x/it'\\''s'");
    }
}
