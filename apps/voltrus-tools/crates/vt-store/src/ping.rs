//! The anonymous daily usage ping, as the explorer apps send it
//! (`crates/mt-store/src/ping.rs`): at most once per UTC day, in the
//! background, only in sold builds (`store` or `license`). Source builds
//! never ping.
//!
//! ```text
//! GET https://dl-voltrus-tools.voltrus.id/ping?v=1.1.2&os=mac&id=<install id>&pro=1&plan=pro&build=direct
//! ```
//!
//! - `id` is a random UUID made on first use and kept in `usage-ping.json`
//!   beside the workspace. It is not derived from the machine, a licence
//!   key or the Voltrus account, and a new one is made after turning the
//!   ping off and on again.
//! - `plan`: community, trial, pro, team, fallback or unlocked (the old
//!   one-time unlock); `pro` is 1 for every paid plan. `build`: app-store,
//!   ms-store or direct.
//!
//! Nothing about connections, devices, data or the account is sent. Any
//! failure (offline, an air-gapped plant) is ignored without a word and the
//! ping is tried again on a later day's check. Off: Settings ▸ Privacy, the
//! first-launch notice's "Turn off", or `VOLTRUS_NO_PING=1` in the
//! environment.
//!
//! No ping is sent before the first-launch notice has been shown
//! (`notice_shown`): the app shows it once per install, and waits for it to
//! be dismissed in that launch before the first ping.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Licence, ProSource};

/// The download worker's ping endpoint.
pub const PING_URL: &str = "https://dl-voltrus-tools.voltrus.id/ping";
/// The state file, beside `licence.json`.
pub const FILE: &str = "usage-ping.json";

/// What `usage-ping.json` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingState {
    #[serde(default)]
    pub install_id: String,
    /// The UTC day (days since 1970-01-01) of the last ping that reached
    /// the server.
    #[serde(default)]
    pub last_day: Option<i64>,
    /// "Send anonymous daily usage ping": on unless turned off.
    #[serde(default = "on")]
    pub enabled: bool,
    /// The first-launch notice ("sends one anonymous usage ping a day") was
    /// shown on this install. Nothing is sent before.
    #[serde(default)]
    pub notice_shown: bool,
}

fn on() -> bool {
    true
}

impl Default for PingState {
    fn default() -> Self {
        Self {
            install_id: String::new(),
            last_day: None,
            enabled: true,
            notice_shown: false,
        }
    }
}

/// Whether this build pings at all: sold builds, unless
/// `VOLTRUS_NO_PING` is set (to anything but empty or "0").
pub fn available(no_ping: Option<&str>) -> bool {
    crate::sells() && !no_ping.is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
}

pub fn utc_day(unix_secs: i64) -> i64 {
    unix_secs.div_euclid(86_400)
}

/// Whether a ping is due on `today`: on, the notice shown, not sent today.
pub fn due(state: &PingState, today: i64) -> bool {
    state.enabled && state.notice_shown && state.last_day != Some(today)
}

/// Whether the first-launch notice should show: the ping is on and the
/// notice was never shown on this install.
pub fn needs_notice(state: &PingState) -> bool {
    state.enabled && !state.notice_shown
}

/// Remember that the notice was shown, so it never shows again.
pub fn mark_notice_shown(path: &Path) -> PingState {
    let mut state = load(path);
    if !state.notice_shown {
        state.notice_shown = true;
        save(path, &state);
    }
    state
}

/// The plan as sent.
pub fn plan(licence: Licence) -> &'static str {
    match licence {
        Licence::Unrestricted | Licence::NotStarted | Licence::Expired => "community",
        Licence::Trial { .. } => "trial",
        Licence::Pro {
            source: ProSource::TeamSeat,
            ..
        } => "team",
        Licence::Pro { .. } => "pro",
        Licence::Fallback { .. } => "fallback",
        Licence::Unlocked => "unlocked",
    }
}

/// This build, as sent.
pub fn build() -> &'static str {
    if crate::store_build() {
        "app-store"
    } else if crate::ms_store_build() {
        "ms-store"
    } else {
        "direct"
    }
}

/// This system, as sent.
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

/// The ping URL: version, system, install id, plan and build, nothing
/// else.
pub fn ping_url(base: &str, version: &str, os: &str, id: &str, plan: &str, build: &str) -> String {
    let version: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .take(32)
        .collect();
    let pro = u8::from(!matches!(plan, "community" | "trial"));
    format!("{base}?v={version}&os={os}&id={id}&pro={pro}&plan={plan}&build={build}")
}

pub fn load(path: &Path) -> PingState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(path: &Path, state: &PingState) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(state) {
        let _ = std::fs::write(path, text);
    }
}

/// Turn the ping on or off. Off forgets the install id, so turning it on
/// again starts a new one. Either way the notice counts as shown: the
/// setting was seen.
pub fn set_enabled(path: &Path, enabled: bool) -> PingState {
    let mut state = load(path);
    state.enabled = enabled;
    state.notice_shown = true;
    if !enabled {
        state.install_id.clear();
    }
    save(path, &state);
    state
}

/// One day's ping: when due, make the install id if needed, `send` the URL
/// (`true` when the server answered) and remember the day. Blocking; run it
/// off the UI thread. Returns whether a request was made.
pub fn run(
    path: &Path,
    today: i64,
    version: &str,
    licence: Licence,
    new_id: impl FnOnce() -> String,
    send: impl FnOnce(&str) -> bool,
) -> bool {
    let mut state = load(path);
    if !due(&state, today) {
        return false;
    }
    if state.install_id.is_empty() {
        state.install_id = new_id();
        save(path, &state);
    }
    let url = ping_url(
        PING_URL,
        version,
        platform(),
        &state.install_id,
        plan(licence),
        build(),
    );
    if send(&url) {
        // Read again: the setting may have changed meanwhile.
        let mut now = load(path);
        if now.enabled {
            now.last_day = Some(today);
            save(path, &now);
        }
    }
    true
}

/// A random version 4 UUID.
#[cfg(any(feature = "license", feature = "store"))]
pub fn new_install_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// GET `url` with a short timeout; any answer below 500 counts as sent.
#[cfg(any(feature = "license", feature = "store"))]
pub fn send(url: &str) -> bool {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    runtime.block_on(async {
        let Ok(client) = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
        else {
            return false;
        };
        client
            .get(url)
            .send()
            .await
            .is_ok_and(|res| res.status().as_u16() < 500)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const DAY: i64 = 20_000;

    fn pro() -> Licence {
        Licence::Pro {
            expires_at: None,
            source: ProSource::Console,
            grace: false,
        }
    }

    #[test]
    fn the_url_carries_only_the_agreed_fields() {
        let url = ping_url(PING_URL, "1.1.2", "mac", "id-1", "team", "direct");
        assert_eq!(
            url,
            "https://dl-voltrus-tools.voltrus.id/ping?v=1.1.2&os=mac&id=id-1&pro=1&plan=team&build=direct"
        );
        let query = url.split('?').nth(1).unwrap();
        let keys: Vec<&str> = query
            .split('&')
            .map(|kv| kv.split('=').next().unwrap())
            .collect();
        assert_eq!(keys, ["v", "os", "id", "pro", "plan", "build"]);
        let free = ping_url(PING_URL, "1.1.2&x=1", "linux", "id", "trial", "app-store");
        assert!(
            free.contains("v=1.1.2x1&") && free.contains("pro=0"),
            "{free}"
        );
    }

    #[test]
    fn plans_are_named() {
        assert_eq!(plan(Licence::Expired), "community");
        assert_eq!(plan(Licence::NotStarted), "community");
        assert_eq!(
            plan(Licence::Trial {
                ends: 0,
                days_left: 3
            }),
            "trial"
        );
        assert_eq!(plan(pro()), "pro");
        assert_eq!(
            plan(Licence::Pro {
                expires_at: None,
                source: ProSource::TeamSeat,
                grace: false
            }),
            "team"
        );
        assert_eq!(plan(Licence::Fallback { cutoff: 0 }), "fallback");
    }

    /// A state file whose notice was shown.
    fn shown(dir: &tempfile::TempDir) -> std::path::PathBuf {
        let path = dir.path().join(FILE);
        mark_notice_shown(&path);
        path
    }

    #[test]
    fn nothing_is_sent_before_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(needs_notice(&load(&path)));
        let made = run(
            &path,
            DAY,
            "1.1.2",
            pro(),
            || "id-1".into(),
            |_| panic!("nothing is sent before the notice"),
        );
        assert!(!made);
        assert!(load(&path).install_id.is_empty(), "no id made either");
        mark_notice_shown(&path);
        assert!(!needs_notice(&load(&path)), "shown once, never again");
        assert!(run(&path, DAY, "1.1.2", pro(), || "id-1".into(), |_| true));
    }

    #[test]
    fn turning_off_counts_as_seen_and_hides_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let state = set_enabled(&path, false);
        assert!(!needs_notice(&state) && state.notice_shown);
        // Back on from Settings: no notice, pings again.
        let state = set_enabled(&path, true);
        assert!(!needs_notice(&state));
        assert!(run(&path, DAY, "1.1.2", pro(), || "id-9".into(), |_| true));
    }

    #[test]
    fn an_old_state_file_still_gets_the_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        std::fs::write(
            &path,
            r#"{"install_id":"id-0","last_day":19999,"enabled":true}"#,
        )
        .unwrap();
        let state = load(&path);
        assert!(needs_notice(&state), "1.4.8 and earlier never showed it");
        assert!(!due(&state, DAY));
        let off = r#"{"install_id":"","last_day":null,"enabled":false}"#;
        std::fs::write(&path, off).unwrap();
        assert!(!needs_notice(&load(&path)), "off already: no notice");
    }

    #[test]
    fn the_build_is_named() {
        let expected = if crate::store_build() {
            "app-store"
        } else if crate::ms_store_build() {
            "ms-store"
        } else {
            "direct"
        };
        assert_eq!(build(), expected);
    }

    #[test]
    fn at_most_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = shown(&dir);
        let sent = RefCell::new(Vec::new());
        let send = |url: &str| {
            sent.borrow_mut().push(url.to_owned());
            true
        };
        assert!(run(&path, DAY, "1.1.2", pro(), || "id-1".into(), send));
        assert!(!run(&path, DAY, "1.1.2", pro(), || "id-2".into(), send));
        assert!(run(&path, DAY + 1, "1.1.2", pro(), || "id-3".into(), send));
        let sent = sent.into_inner();
        assert_eq!(sent.len(), 2);
        assert!(
            sent.iter().all(|url| url.contains("id=id-1")),
            "the id is kept"
        );
    }

    #[test]
    fn offline_fails_silently_and_tries_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = shown(&dir);
        assert!(run(&path, DAY, "1.1.2", pro(), || "id-1".into(), |_| false));
        assert_eq!(load(&path).last_day, None);
        let mut again = false;
        run(
            &path,
            DAY,
            "1.1.2",
            pro(),
            || "id-2".into(),
            |_| {
                again = true;
                true
            },
        );
        assert!(again, "still due the same day");
        assert_eq!(load(&path).last_day, Some(DAY));
        assert_eq!(load(&path).install_id, "id-1");
    }

    #[test]
    fn off_sends_nothing_and_forgets_the_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = shown(&dir);
        run(&path, DAY, "1.1.2", pro(), || "id-1".into(), |_| true);
        let state = set_enabled(&path, false);
        assert!(!state.enabled && state.install_id.is_empty());
        let made = run(
            &path,
            DAY + 1,
            "1.1.2",
            pro(),
            || "id-2".into(),
            |_| panic!("nothing is sent when off"),
        );
        assert!(!made);
        set_enabled(&path, true);
        run(
            &path,
            DAY + 2,
            "1.1.2",
            pro(),
            || "id-3".into(),
            |url| {
                assert!(url.contains("id=id-3"), "a new id after off and on");
                true
            },
        );
    }

    #[test]
    fn the_environment_turns_it_off() {
        assert!(!available(Some("1")));
        assert_eq!(available(Some("0")), crate::sells());
        assert_eq!(available(None), crate::sells());
    }
}
