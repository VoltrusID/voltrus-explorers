//! Anonymous "app opened" ping, at most once per UTC day, in builds that sell Pro (`ping` feature, which
//! `store`, `keys`, `license` and `msstore` turn on). Source and GitHub builds never ping. Microsoft Store builds add
//! `&build=ms-store`, so the download worker can tell Store installs from the direct download.
//!
//! ```text
//! GET https://dl-<app>.voltrus.id/ping?v=1.2.0&os=mac&id=<install id>&pro=0&hits=3&limits=values:2,profiles:1
//! ```
//!
//! - `id` is a random UUID made on first use and kept in `usage-ping.json` in the app data dir. It is not derived
//!   from the machine, the licence key or an account, and a new one is made after opting out and back in.
//! - `hits` / `limits`: how often the free tier's limits were hit since the last ping that went through, by short
//!   name (the frontend reports them with `usage_limit_hit`).
//!
//! Nothing else is sent: no key, email, device name or file contents. The request runs in the background with a
//! short timeout; any failure is ignored and retried on a later launch the same day. Opting out: the checkbox in
//! About (`usage_ping_set`) or `VOLTRUS_NO_PING=1` in the environment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};

const FILE: &str = "usage-ping.json";
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_NAME: usize = 24;
const MAX_NAMES: usize = 20;

/// What `usage-ping.json` holds.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct PingState {
    #[serde(default)]
    pub install_id: String,
    /// UTC day (days since 1970-01-01) of the last ping that reached the server.
    #[serde(default)]
    pub last_day: Option<u64>,
    #[serde(default)]
    pub opt_out: bool,
    /// Free-limit hits since the last ping, by short name.
    #[serde(default)]
    pub limits: BTreeMap<String, u32>,
}

// One writer at a time: the launch ping and `usage_limit_hit` both rewrite the file.
static FILE_LOCK: Mutex<()> = Mutex::new(());
static STARTED: AtomicBool = AtomicBool::new(false);

pub fn utc_day(unix_secs: u64) -> u64 {
    unix_secs / 86_400
}

fn today() -> u64 {
    utc_day(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    )
}

/// `VOLTRUS_NO_PING=1` (or any value but empty and "0") turns the ping off.
pub fn env_opt_out(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
}

/// A limit name as sent: lowercase letters, digits and dashes, at most 24 characters. Free text is slugged.
pub fn limit_name(raw: &str) -> Option<String> {
    let mut out = String::new();
    for c in raw.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out: String = out.chars().take(MAX_NAME).collect();
    let out = out.trim_end_matches('-').to_string();
    (!out.is_empty()).then_some(out)
}

pub fn platform() -> &'static str {
    if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// The `build` the ping names, when it is not the default for its platform: `ms-store` for the Microsoft Store MSIX.
pub fn build() -> Option<&'static str> {
    cfg!(feature = "msstore").then_some("ms-store")
}

/// Whether a ping is due today.
pub fn due(state: &PingState, today: u64) -> bool {
    !state.opt_out && state.last_day != Some(today)
}

/// The ping URL. `base` is the `ping` entry of store.json.
pub fn ping_url(base: &str, version: &str, os: &str, state: &PingState, pro: bool) -> String {
    let version: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .take(32)
        .collect();
    let hits: u64 = state.limits.values().map(|&n| u64::from(n)).sum();
    let limits = state
        .limits
        .iter()
        .map(|(k, n)| format!("{k}:{n}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut url = format!(
        "{base}?v={version}&os={os}&id={}&pro={}&hits={hits}",
        state.install_id,
        u8::from(pro)
    );
    if !limits.is_empty() {
        url.push_str("&limits=");
        url.push_str(&limits);
    }
    url
}

/// Adds one hit of `name` (already a [`limit_name`]). Caps the number of names so the file stays small.
pub fn add_hit(state: &mut PingState, name: String) {
    if state.opt_out || (!state.limits.contains_key(&name) && state.limits.len() >= MAX_NAMES) {
        return;
    }
    let n = state.limits.entry(name).or_insert(0);
    *n = n.saturating_add(1);
}

/// After a ping went through: today is done and the hits it carried are subtracted (hits counted meanwhile stay).
pub fn mark_sent(state: &mut PingState, day: u64, sent: &BTreeMap<String, u32>) {
    state.last_day = Some(day);
    for (k, n) in sent {
        if let Some(left) = state.limits.get_mut(k) {
            *left = left.saturating_sub(*n);
        }
    }
    state.limits.retain(|_, n| *n > 0);
}

pub fn load(path: &Path) -> PingState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save(path: &Path, state: &PingState) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string(state) {
        let _ = std::fs::write(path, json);
    }
}

fn file<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join(FILE))
}

/// Read-modify-write of the state file under the lock.
fn update<R: Runtime, T>(app: &AppHandle<R>, f: impl FnOnce(&mut PingState) -> T) -> Option<T> {
    let path = file(app)?;
    let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = load(&path);
    let before = state.clone();
    let out = f(&mut state);
    if state != before {
        save(&path, &state);
    }
    Some(out)
}

fn ping_base<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    app.try_state::<crate::StoreConfig>()
        .and_then(|c| c.ping.clone())
}

fn available<R: Runtime>(app: &AppHandle<R>) -> bool {
    ping_base(app).is_some() && !env_opt_out(std::env::var("VOLTRUS_NO_PING").ok().as_deref())
}

/// Called with the first Pro status of a launch. Sends the day's ping in the background; never blocks or fails.
pub fn on_status<R: Runtime>(app: &AppHandle<R>, pro: bool) {
    if !available(app) || STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(base) = ping_base(app) else { return };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let day = today();
        let Some(Some(state)) = update(&app, |s| {
            if !due(s, day) {
                return None;
            }
            if s.install_id.is_empty() {
                s.install_id = uuid::Uuid::new_v4().to_string();
            }
            Some(s.clone())
        }) else {
            return;
        };
        let mut url = ping_url(
            &base,
            &app.package_info().version.to_string(),
            platform(),
            &state,
            pro,
        );
        if let Some(build) = build() {
            url.push_str("&build=");
            url.push_str(build);
        }
        let Ok(client) = reqwest::Client::builder().timeout(TIMEOUT).build() else {
            return;
        };
        // Any answer from the worker counts; offline or a timeout leaves the day open for a later launch.
        if client
            .get(&url)
            .send()
            .await
            .is_ok_and(|r| r.status().as_u16() < 500)
        {
            update(&app, |s| mark_sent(s, day, &state.limits));
        }
    });
}

/// What the About checkbox shows.
#[derive(Debug, Clone, Serialize)]
pub struct PingSetting {
    /// This build pings (sells Pro, has a ping URL, not turned off by `VOLTRUS_NO_PING`).
    pub available: bool,
    pub enabled: bool,
}

pub fn setting<R: Runtime>(app: &AppHandle<R>) -> PingSetting {
    let available = available(app);
    let opt_out = file(app).map(|p| load(&p).opt_out).unwrap_or(false);
    PingSetting {
        available,
        enabled: available && !opt_out,
    }
}

/// Turning the ping off forgets the install id and the counted hits; turning it on again makes a new id.
pub fn set_enabled<R: Runtime>(app: &AppHandle<R>, enabled: bool) {
    update(app, |s| {
        s.opt_out = !enabled;
        if !enabled {
            s.install_id.clear();
            s.limits.clear();
        }
    });
}

pub fn limit_hit<R: Runtime>(app: &AppHandle<R>, raw: &str) {
    if !available(app) {
        return;
    }
    if let Some(name) = limit_name(raw) {
        update(app, |s| add_hit(s, name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_is_utc() {
        assert_eq!(utc_day(0), 0);
        assert_eq!(utc_day(86_399), 0);
        assert_eq!(utc_day(1_796_342_400), 20_791); // 2026-12-04T00:00:00Z
    }

    #[test]
    fn env_switch() {
        assert!(env_opt_out(Some("1")));
        assert!(env_opt_out(Some("yes")));
        assert!(!env_opt_out(Some("0")));
        assert!(!env_opt_out(Some("")));
        assert!(!env_opt_out(None));
    }

    #[test]
    fn limit_names_are_short_slugs() {
        assert_eq!(limit_name("values").as_deref(), Some("values"));
        assert_eq!(
            limit_name("More than 20 polled values").as_deref(),
            Some("more-than-20-polled-valu")
        );
        assert_eq!(limit_name("  SDO writes ").as_deref(), Some("sdo-writes"));
        assert_eq!(limit_name("pcap export!").as_deref(), Some("pcap-export"));
        assert_eq!(limit_name("--").as_deref(), None);
        assert_eq!(limit_name("").as_deref(), None);
    }

    fn state() -> PingState {
        PingState {
            install_id: "0b0e4a3c-6f1d-4c55-9a51-3c1b2d4e5f60".into(),
            ..Default::default()
        }
    }

    #[test]
    fn url_carries_only_the_documented_fields() {
        let mut s = state();
        add_hit(&mut s, "values".into());
        add_hit(&mut s, "values".into());
        add_hit(&mut s, "profiles".into());
        assert_eq!(
            ping_url(
                "https://dl-modbus-poll.voltrus.id/ping",
                "1.4.0",
                "mac",
                &s,
                false
            ),
            "https://dl-modbus-poll.voltrus.id/ping?v=1.4.0&os=mac&id=0b0e4a3c-6f1d-4c55-9a51-3c1b2d4e5f60&pro=0&hits=3&limits=profiles:1,values:2"
        );
        assert_eq!(
            ping_url(
                "https://dl-x.voltrus.id/ping",
                "2.0.0+build&x=1",
                "windows",
                &state(),
                true
            ),
            "https://dl-x.voltrus.id/ping?v=2.0.0buildx1&os=windows&id=0b0e4a3c-6f1d-4c55-9a51-3c1b2d4e5f60&pro=1&hits=0"
        );
    }

    #[test]
    fn once_per_day_and_never_when_opted_out() {
        let mut s = state();
        assert!(due(&s, 100));
        mark_sent(&mut s, 100, &BTreeMap::new());
        assert!(!due(&s, 100));
        assert!(due(&s, 101));
        s.opt_out = true;
        assert!(!due(&s, 101));
    }

    #[test]
    fn sent_hits_are_subtracted_and_new_ones_kept() {
        let mut s = state();
        add_hit(&mut s, "tags".into());
        let sent = s.limits.clone();
        add_hit(&mut s, "tags".into());
        add_hit(&mut s, "devices".into());
        mark_sent(&mut s, 5, &sent);
        assert_eq!(
            s.limits,
            BTreeMap::from([("devices".to_string(), 1), ("tags".to_string(), 1)])
        );
        let rest = s.limits.clone();
        mark_sent(&mut s, 6, &rest);
        assert!(s.limits.is_empty());
    }

    #[test]
    fn hits_are_not_counted_when_opted_out_and_names_are_capped() {
        let mut s = state();
        s.opt_out = true;
        add_hit(&mut s, "tags".into());
        assert!(s.limits.is_empty());
        s.opt_out = false;
        for i in 0..30 {
            add_hit(&mut s, format!("n{i}"));
        }
        assert_eq!(s.limits.len(), MAX_NAMES);
    }

    #[test]
    fn state_file_round_trips_and_tolerates_garbage() {
        let dir = std::env::temp_dir().join(format!("mt-store-ping-{}", std::process::id()));
        let path = dir.join(FILE);
        let mut s = state();
        add_hit(&mut s, "values".into());
        save(&path, &s);
        assert_eq!(load(&path), s);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(load(&path), PingState::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
