//! `<App> --smoke [file]` and `--smoke-license [file]`: headless self-tests for CI and for checking a Windows installer
//! (scripts/smoke-windows.ps1). Shared by the explorer apps; Modbus Poll keeps its own (`keys` builds).
//!
//! - `--smoke`: the app's own check (`local`), e.g. a client and a server of its protocol talking on loopback. No
//!   window is opened, so it needs no display and no WebView2.
//! - `--smoke-license`: asks the app's live licence server (the `license` section of `store.json`) to activate a
//!   made-up key. A refusal from the server proves TLS, the request and the answer parsing work end to end without
//!   spending a real licence. Only `license` builds can run it.
//!
//! The result is one line, written to `file` when given (a GUI-subsystem exe has no stdout), else printed. The
//! process exit code is 0 when the line says "smoke ok".

use std::future::Future;

/// Which self-test was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Local,
    License,
}

/// The self-test named on the command line and the report file after it, if any.
pub fn from_args(args: &[String]) -> Option<(Check, Option<String>)> {
    let (at, check) = args.iter().enumerate().find_map(|(i, a)| match a.as_str() {
        "--smoke" => Some((i, Check::Local)),
        "--smoke-license" => Some((i, Check::License)),
        _ => None,
    })?;
    let out = args.get(at + 1).filter(|a| !a.starts_with("--")).cloned();
    Some((check, out))
}

/// Runs the self-test asked for in `args` and returns the process exit code, or `None` when `args` asks for none
/// (start the app). `local` is the app's own check: the text after "smoke ok: " on success.
pub fn run_from_args<F, Fut>(args: &[String], product: &str, version: &str, store_json: &str, local: F) -> Option<i32>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String, String>>,
{
    let (check, out) = from_args(args)?;
    let out = out.as_deref();
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => return Some(report(out, &format!("{product} {version} smoke FAILED: runtime: {e}"), 1)),
    };
    let result = match check {
        Check::Local => runtime.block_on(local()).map(|detail| {
            format!("{product} {version} smoke ok: {detail}, {}-{}", std::env::consts::OS, std::env::consts::ARCH)
        }),
        Check::License => runtime
            .block_on(license_check(store_json, version))
            .map(|detail| format!("{product} {version} licence smoke ok: {detail}")),
    };
    // Background tasks (a broker's server threads) must not keep the process alive.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    Some(match result {
        Ok(line) => report(out, &line, 0),
        Err(e) => report(out, &format!("{product} {version} smoke FAILED: {e}"), 1),
    })
}

#[cfg(feature = "license")]
async fn license_check(store_json: &str, version: &str) -> Result<String, String> {
    let config: crate::StoreConfig = serde_json::from_str(store_json).map_err(|e| format!("store.json: {e}"))?;
    let license = config.license.ok_or("store.json has no `license` section")?;
    let dir = std::env::temp_dir().join(format!("voltrus-smoke-license-{}", std::process::id()));
    let client = crate::license::Licence::new(
        &license.server,
        version,
        Box::new(crate::license::FileSecrets::new(dir.clone())),
    );
    let outcome = client.activate("VLT-AAAAA-BBBBB-CCCCC", false).await;
    let _ = std::fs::remove_dir_all(&dir);
    match outcome {
        Ok(_) => Err(format!("{} accepted a made-up key", license.server)),
        Err(e) if e.starts_with("Could not reach") || e.contains("incomplete answer") => Err(format!("{}: {e}", license.server)),
        Err(e) => Ok(format!("{} refused a made-up key ({e})", license.server)),
    }
}

#[cfg(not(feature = "license"))]
async fn license_check(_store_json: &str, _version: &str) -> Result<String, String> {
    Err("this build has no licence keys (built without the `license` feature)".into())
}

fn report(out: Option<&str>, line: &str, code: i32) -> i32 {
    match out {
        Some(path) => {
            if let Err(e) = std::fs::write(path, format!("{line}\n")) {
                eprintln!("could not write {path}: {e}");
                return 2;
            }
        }
        None => {
            #[cfg(windows)]
            attach_parent_console();
            println!("{line}");
        }
    }
    code
}

/// The release exe is a GUI-subsystem program; stdout only shows when a console is attached.
#[cfg(windows)]
fn attach_parent_console() {
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_flag_starts_the_app() {
        assert_eq!(from_args(&args(&["app.exe"])), None);
        assert!(run_from_args(&args(&["app.exe"]), "X", "1.0.0", "{}", || async { Ok(String::new()) }).is_none());
    }

    #[test]
    fn report_file_follows_the_flag() {
        assert_eq!(from_args(&args(&["a", "--smoke", "out.txt"])), Some((Check::Local, Some("out.txt".into()))));
        assert_eq!(from_args(&args(&["a", "--smoke-license"])), Some((Check::License, None)));
        assert_eq!(from_args(&args(&["a", "--smoke", "--x"])), Some((Check::Local, None)));
    }

    #[test]
    fn local_check_writes_one_line() {
        let path = std::env::temp_dir().join(format!("mt-store-smoke-{}.txt", std::process::id()));
        let a = args(&["a", "--smoke", path.to_str().unwrap()]);
        let code = run_from_args(&a, "Test App", "9.9.9", "{}", || async { Ok("loopback fine".into()) });
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(code, Some(0));
        assert!(text.starts_with("Test App 9.9.9 smoke ok: loopback fine, "), "{text}");

        let code = run_from_args(&a, "Test App", "9.9.9", "{}", || async { Err("broken".into()) });
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(code, Some(1));
        assert_eq!(text.trim(), "Test App 9.9.9 smoke FAILED: broken");
    }
}
