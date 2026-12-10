//! The update notice of the direct download (`license` builds): at most once
//! a day, in the background, one GET to the download worker's update feed,
//! the same shape the Tauri Explorers ask:
//!
//! ```text
//! GET https://dl-voltrus-tools.voltrus.id/update/<target>/<arch>/<this version>
//! ```
//!
//! with `darwin/aarch64` or `darwin/x86_64` (the DMG), `windows/x86_64` or
//! `windows/aarch64` (the installer) and `linux/x86_64` (the AppImage).
//!
//! The worker answers 204 when nothing is newer, or `{"version": "X.Y.Z",
//! "notes": …, "url": …}` when a newer version is out. Voltrus Tools has no
//! signed update package, so its feed rows are "notify only": nothing is
//! downloaded or installed, the app shows a banner that links to this
//! computer's download ([`download_url`]) and to the release notes
//! ([`notes_url`]).
//!
//! - Nothing but the path is sent: no install id, licence, account or
//!   device. The worker logs update checks like every other request.
//! - Offline, a timeout or an odd answer: nothing is shown and nothing is
//!   said. The time of the attempt is kept, so a plant without internet
//!   is not asked again before the next day.
//! - Dismissing the banner hides it for that version for good; a newer
//!   version shows it again. Settings turns the check off.
//! - Not compiled into the Mac App Store build (`store`): the App Store
//!   updates the app itself, and App Review guideline 2.4.5 forbids
//!   pointing to downloads elsewhere. Source builds have the code but never
//!   check ([`available`]). Other systems than macOS, Windows and Linux on
//!   x86_64 (and Windows on ARM) have no download, so no feed ([`target`]
//!   is `None`) and no check.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The download worker's update feed.
pub const FEED_URL: &str = "https://dl-voltrus-tools.voltrus.id/update";
/// Where "Download" goes on a Mac: the newest DMG, as on voltrus.id.
/// Windows and Linux add their `platform` ([`download_url`]).
pub const DOWNLOAD_URL: &str = "https://dl-voltrus-tools.voltrus.id/latest";
/// The state file, beside `licence.json`.
pub const FILE: &str = "update-check.json";
/// At most one check in this long.
pub const INTERVAL_SECS: i64 = 86_400;
/// How long the one request may take.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// What `update-check.json` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    /// Unix seconds of the last check, answered or not.
    #[serde(default)]
    pub last_check: Option<i64>,
    /// The newest version the feed offered at the last answered check.
    #[serde(default)]
    pub latest: Option<String>,
    /// The version whose banner was dismissed.
    #[serde(default)]
    pub dismissed: Option<String>,
    /// "Check for updates": on unless turned off.
    #[serde(default = "on")]
    pub enabled: bool,
}

fn on() -> bool {
    true
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            last_check: None,
            latest: None,
            dismissed: None,
            enabled: true,
        }
    }
}

/// Whether this build checks at all: the direct download only, not the
/// Microsoft Store's MSIX (`msstore`), which the Store keeps up to date.
pub const fn available() -> bool {
    cfg!(all(feature = "license", not(feature = "msstore")))
}

/// The feed's `<target>/<arch>` for this computer, or `None` where there is
/// no Voltrus Tools download to tell about.
pub fn target() -> Option<&'static str> {
    target_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub fn target_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("darwin/aarch64"),
        ("macos", "x86_64") => Some("darwin/x86_64"),
        ("windows", "x86_64") => Some("windows/x86_64"),
        ("windows", "aarch64") => Some("windows/aarch64"),
        ("linux", "x86_64") => Some("linux/x86_64"),
        _ => None,
    }
}

/// Where "Download" goes on this computer: the newest DMG on a Mac, the
/// newest installer on Windows, the newest AppImage on Linux.
pub fn download_url() -> String {
    download_url_for(std::env::consts::OS, std::env::consts::ARCH)
}

pub fn download_url_for(os: &str, arch: &str) -> String {
    let platform = match (os, arch) {
        ("windows", "aarch64") => Some("windows-arm64"),
        ("windows", _) => Some("windows"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("linux", _) => Some("linux"),
        _ => None,
    };
    match platform {
        Some(platform) => format!("{DOWNLOAD_URL}?platform={platform}"),
        None => DOWNLOAD_URL.to_owned(),
    }
}

/// The feed URL for `current` on `target`.
pub fn feed_url(base: &str, target: &str, current: &str) -> String {
    format!("{base}/{target}/{current}")
}

/// The release notes of `version`, in the repository the app is built from.
pub fn notes_url(version: &str) -> String {
    format!(
        "https://github.com/VoltrusID/voltrus-explorers/blob/main/changes/released/voltrus-tools/{version}.md"
    )
}

/// `X.Y.Z` as numbers; anything else is `None`.
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// Whether `candidate` is newer than `current`. Unreadable versions never
/// are.
pub fn newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

/// Whether a check is due at `now` (unix seconds). A clock set back counts
/// as due, so a wrong date can't stop the checks for good.
pub fn due(state: &UpdateState, now: i64) -> bool {
    state.enabled
        && state
            .last_check
            .is_none_or(|last| now < last || now - last >= INTERVAL_SECS)
}

/// What the feed said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A newer version, `X.Y.Z`.
    Newer(String),
    /// Nothing newer (204, or an offer that isn't newer).
    UpToDate,
    /// No answer, an error status or a body that isn't the feed's.
    Failed,
}

/// Reads the feed's answer to a check from `current`.
pub fn read_answer(status: u16, body: &str, current: &str) -> Answer {
    #[derive(Deserialize)]
    struct Offer {
        version: String,
    }
    match status {
        204 => Answer::UpToDate,
        200 => match serde_json::from_str::<Offer>(body) {
            Ok(offer) if parse_version(&offer.version).is_none() => Answer::Failed,
            Ok(offer) if newer(&offer.version, current) => {
                Answer::Newer(offer.version.trim().to_owned())
            }
            Ok(_) => Answer::UpToDate,
            Err(_) => Answer::Failed,
        },
        _ => Answer::Failed,
    }
}

/// The version the banner offers now: newer than `current`, not dismissed,
/// checks on.
pub fn notice(state: &UpdateState, current: &str) -> Option<String> {
    let latest = state.latest.as_deref()?;
    (state.enabled && newer(latest, current) && state.dismissed.as_deref() != Some(latest))
        .then(|| latest.to_owned())
}

pub fn load(path: &Path) -> UpdateState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, state: &UpdateState) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(state) {
        let _ = std::fs::write(path, text);
    }
}

/// Hide the banner of `version` for good.
pub fn dismiss(path: &Path, version: &str) -> UpdateState {
    let mut state = load(path);
    state.dismissed = Some(version.to_owned());
    save(path, &state);
    state
}

/// Turn the check on or off.
pub fn set_enabled(path: &Path, enabled: bool) -> UpdateState {
    let mut state = load(path);
    state.enabled = enabled;
    save(path, &state);
    state
}

/// One launch's check: when due, remember the time, `fetch` the feed URL
/// (`Some((status, body))`, `None` when offline or timed out) and keep what
/// it offered. Blocking; run it off the UI thread. Returns the version the
/// banner should offer, if any (also when no check was due: the last
/// answer still counts).
pub fn run(
    path: &Path,
    now: i64,
    current: &str,
    target: &str,
    fetch: impl FnOnce(&str) -> Option<(u16, String)>,
) -> Option<String> {
    let mut state = load(path);
    if !due(&state, now) {
        return notice(&state, current);
    }
    state.last_check = Some(now);
    save(path, &state);
    let answer = fetch(&feed_url(FEED_URL, target, current))
        .map_or(Answer::Failed, |(status, body)| {
            read_answer(status, &body, current)
        });
    // Read again: the banner may have been dismissed or the check turned
    // off meanwhile.
    let mut state = load(path);
    match answer {
        Answer::Newer(version) => state.latest = Some(version),
        Answer::UpToDate => state.latest = None,
        Answer::Failed => {}
    }
    save(path, &state);
    notice(&state, current)
}

/// GET `url` with [`TIMEOUT`]: the status and body, `None` when it failed.
/// No user agent or other header beyond what the HTTP client must send.
#[cfg(feature = "license")]
pub fn fetch(url: &str) -> Option<(u16, String)> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async {
        let client = reqwest::Client::builder().timeout(TIMEOUT).build().ok()?;
        let res = client.get(url).send().await.ok()?;
        let status = res.status().as_u16();
        let body = res.text().await.ok()?;
        Some((status, body))
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const NOW: i64 = 1_796_126_400;
    const MAC: &str = "darwin/aarch64";

    fn offer(version: &str) -> Option<(u16, String)> {
        Some((
            200,
            format!(
                r#"{{"version":"{version}","pub_date":"2026-12-09T00:00:00.000Z","notes":"","url":"{DOWNLOAD_URL}"}}"#
            ),
        ))
    }

    #[test]
    fn the_feed_url_is_the_explorers_shape() {
        assert_eq!(
            feed_url(FEED_URL, MAC, "1.4.5"),
            "https://dl-voltrus-tools.voltrus.id/update/darwin/aarch64/1.4.5"
        );
        assert_eq!(target_for("macos", "x86_64"), Some("darwin/x86_64"));
        assert_eq!(target_for("windows", "x86_64"), Some("windows/x86_64"));
        assert_eq!(target_for("windows", "aarch64"), Some("windows/aarch64"));
        assert_eq!(target_for("linux", "x86_64"), Some("linux/x86_64"));
        assert_eq!(
            target_for("linux", "aarch64"),
            None,
            "no ARM Linux download"
        );
        assert_eq!(target_for("freebsd", "x86_64"), None);
        assert_eq!(
            feed_url(FEED_URL, "windows/x86_64", "1.4.7"),
            "https://dl-voltrus-tools.voltrus.id/update/windows/x86_64/1.4.7"
        );
    }

    #[test]
    fn download_goes_to_this_systems_file() {
        assert_eq!(download_url_for("macos", "aarch64"), DOWNLOAD_URL);
        assert_eq!(download_url_for("macos", "x86_64"), DOWNLOAD_URL);
        assert_eq!(
            download_url_for("windows", "x86_64"),
            "https://dl-voltrus-tools.voltrus.id/latest?platform=windows"
        );
        assert_eq!(
            download_url_for("windows", "aarch64"),
            "https://dl-voltrus-tools.voltrus.id/latest?platform=windows-arm64"
        );
        assert_eq!(
            download_url_for("linux", "x86_64"),
            "https://dl-voltrus-tools.voltrus.id/latest?platform=linux"
        );
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("1.4.10", "1.4.9"));
        assert!(newer("2.0.0", "1.99.99"));
        assert!(!newer("1.4.5", "1.4.5"));
        assert!(!newer("1.4.4", "1.4.5"));
        assert!(!newer("1.5", "1.4.5"), "unreadable is never newer");
        assert!(!newer("1.5.0-beta", "1.4.5"));
    }

    #[test]
    fn newer_same_and_older_answers() {
        assert_eq!(
            read_answer(200, &offer("1.4.6").unwrap().1, "1.4.5"),
            Answer::Newer("1.4.6".into())
        );
        assert_eq!(
            read_answer(200, &offer("1.4.5").unwrap().1, "1.4.5"),
            Answer::UpToDate
        );
        assert_eq!(
            read_answer(200, &offer("1.3.3").unwrap().1, "1.4.5"),
            Answer::UpToDate
        );
        assert_eq!(read_answer(204, "", "1.4.5"), Answer::UpToDate);
        assert_eq!(read_answer(500, "Error", "1.4.5"), Answer::Failed);
        assert_eq!(read_answer(404, "", "1.4.5"), Answer::Failed);
        assert_eq!(read_answer(200, "<html>", "1.4.5"), Answer::Failed);
        assert_eq!(
            read_answer(200, r#"{"version":"<b>9</b>"}"#, "1.4.5"),
            Answer::Failed
        );
    }

    #[test]
    fn a_newer_version_shows_until_dismissed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let shown = run(&path, NOW, "1.4.5", MAC, |url| {
            assert_eq!(
                url,
                "https://dl-voltrus-tools.voltrus.id/update/darwin/aarch64/1.4.5"
            );
            offer("1.4.6")
        });
        assert_eq!(shown.as_deref(), Some("1.4.6"));
        // A later launch the same day shows it again without asking.
        let again = run(&path, NOW + 60, "1.4.5", MAC, |_| {
            panic!("no second check the same day")
        });
        assert_eq!(again.as_deref(), Some("1.4.6"));
        // Dismissed: hidden for that version, for good.
        dismiss(&path, "1.4.6");
        assert_eq!(run(&path, NOW + 120, "1.4.5", MAC, |_| None), None);
        assert_eq!(
            run(&path, NOW + INTERVAL_SECS, "1.4.5", MAC, |_| offer("1.4.6")),
            None
        );
        // A newer one shows again.
        assert_eq!(
            run(&path, NOW + 2 * INTERVAL_SECS, "1.4.5", MAC, |_| offer(
                "1.5.0"
            ))
            .as_deref(),
            Some("1.5.0")
        );
    }

    #[test]
    fn same_or_older_shows_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert_eq!(run(&path, NOW, "1.4.5", MAC, |_| offer("1.4.5")), None);
        assert_eq!(
            run(&path, NOW + INTERVAL_SECS, "1.4.5", MAC, |_| offer("1.4.4")),
            None
        );
        // Updated meanwhile: the offer kept from before no longer counts.
        let mut state = load(&path);
        state.latest = Some("1.4.6".into());
        save(&path, &state);
        assert_eq!(notice(&load(&path), "1.4.6"), None);
        assert_eq!(notice(&load(&path), "1.4.7"), None);
    }

    #[test]
    fn at_most_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let asked = RefCell::new(0);
        let fetch = |_: &str| {
            *asked.borrow_mut() += 1;
            Some((204, String::new()))
        };
        run(&path, NOW, "1.4.5", MAC, fetch);
        run(&path, NOW + 1, "1.4.5", MAC, fetch);
        run(&path, NOW + INTERVAL_SECS - 1, "1.4.5", MAC, fetch);
        assert_eq!(*asked.borrow(), 1);
        run(&path, NOW + INTERVAL_SECS, "1.4.5", MAC, fetch);
        assert_eq!(*asked.borrow(), 2);
        assert_eq!(load(&path).last_check, Some(NOW + INTERVAL_SECS));
        // The clock set back a week: due, once.
        run(&path, NOW - 7 * INTERVAL_SECS, "1.4.5", MAC, fetch);
        run(&path, NOW - 7 * INTERVAL_SECS + 5, "1.4.5", MAC, fetch);
        assert_eq!(*asked.borrow(), 3);
    }

    #[test]
    fn offline_or_a_timeout_says_nothing_and_waits_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        // Offline (or timed out): no banner, no error, the attempt counts.
        assert_eq!(run(&path, NOW, "1.4.5", MAC, |_| None), None);
        assert_eq!(load(&path).last_check, Some(NOW));
        assert_eq!(
            run(&path, NOW + 60, "1.4.5", MAC, |_| panic!("not again today")),
            None
        );
        // An offer seen earlier survives a failed check.
        run(&path, NOW + INTERVAL_SECS, "1.4.5", MAC, |_| offer("1.4.6"));
        let kept = run(&path, NOW + 2 * INTERVAL_SECS, "1.4.5", MAC, |_| {
            Some((502, "Bad gateway".into()))
        });
        assert_eq!(kept.as_deref(), Some("1.4.6"));
    }

    #[test]
    fn off_asks_nothing_and_shows_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        run(&path, NOW, "1.4.5", MAC, |_| offer("1.4.6"));
        assert!(!set_enabled(&path, false).enabled);
        assert_eq!(
            run(&path, NOW + 2 * INTERVAL_SECS, "1.4.5", MAC, |_| panic!(
                "nothing is sent when off"
            )),
            None
        );
        set_enabled(&path, true);
        assert_eq!(
            run(&path, NOW + 3 * INTERVAL_SECS, "1.4.5", MAC, |_| offer(
                "1.4.6"
            ))
            .as_deref(),
            Some("1.4.6")
        );
    }

    #[test]
    fn only_the_direct_download_checks() {
        assert_eq!(available(), cfg!(feature = "license"));
    }

    /// The real request against a port that never answers: gives up within
    /// the timeout, with nothing to show.
    #[cfg(feature = "license")]
    #[test]
    fn a_silent_server_times_out() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/update/darwin/aarch64/1.4.5",
            listener.local_addr().unwrap()
        );
        let started = std::time::Instant::now();
        assert_eq!(fetch(&url), None);
        assert!(started.elapsed() < TIMEOUT + Duration::from_secs(3));
        drop(listener);
        // Refused: at once.
        assert_eq!(fetch(&url), None);
    }
}
