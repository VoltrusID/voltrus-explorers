//! The update notice of the direct download: a quiet banner under the tab
//! bar, "Voltrus Tools X.Y.Z is available · What's new · Download", when the
//! download worker has a newer version (`vt_store::update_check`). Nothing
//! is downloaded or installed by the app: "Download" opens the newest DMG
//! (installer on Windows, AppImage on Linux) in the browser.
//!
//! Not compiled into the Mac App Store build (`store`).

use std::path::PathBuf;

use async_channel::Receiver;
use gpui::{Context, Window};
use vt_app_core::store;
use vt_store::update_check;

use super::AppModel;

const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The check's state in the model.
pub struct UpdateNotice {
    /// `update-check.json` beside `licence.json`; `None` in tests and when
    /// there is no data folder.
    path: Option<PathBuf>,
    /// "Check for updates once a day" (Settings).
    pub enabled: bool,
    /// The version the banner offers.
    pub offer: Option<String>,
    /// Tests: show Settings' check box whatever the build and system.
    #[cfg(test)]
    pub(crate) force: bool,
}

impl UpdateNotice {
    pub fn new() -> Self {
        let path = if cfg!(test) {
            None
        } else {
            store::default_path()
                .ok()
                .map(|path| path.with_file_name(update_check::FILE))
        };
        let state = path.as_deref().map(update_check::load).unwrap_or_default();
        let mut notice = Self {
            enabled: state.enabled,
            offer: None,
            path,
            #[cfg(test)]
            force: false,
        };
        // A newer version seen at an earlier launch today shows at once.
        if notice.checks() {
            notice.offer = update_check::notice(&state, CURRENT);
        }
        notice
    }

    /// Whether this copy checks: the direct download (Mac, Windows, Linux),
    /// with a data folder. Settings shows the check box only then.
    pub fn checks(&self) -> bool {
        #[cfg(test)]
        if self.force {
            return true;
        }
        update_check::available() && update_check::target().is_some() && self.path.is_some()
    }
}

impl AppModel {
    /// The launch's check, in the background with a short timeout: at most
    /// once a day, nothing when turned off, silent when offline. Not run in
    /// demo or preview launches.
    pub fn start_update_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cfg!(test) || !self.update.checks() || !self.update.enabled {
            return;
        }
        let (Some(path), Some(target)) = (self.update.path.clone(), update_check::target()) else {
            return;
        };
        #[cfg(feature = "license")]
        {
            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs() as i64);
                let offer = update_check::run(&path, now, CURRENT, target, update_check::fetch);
                let _ = tx.send_blocking(offer);
            });
            self.await_update_answer(rx, window, cx);
        }
        #[cfg(not(feature = "license"))]
        let _ = (path, target, window, cx);
    }

    /// The check's answer, shown in this window as soon as it arrives: the
    /// model takes the offer and the window is asked for a full redraw, so
    /// the banner appears in the running window, not only at the next
    /// launch.
    #[cfg_attr(
        not(feature = "license"),
        allow(dead_code, reason = "only the direct download checks")
    )]
    pub(crate) fn await_update_answer(
        &mut self,
        answer: Receiver<Option<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(offer) = answer.recv().await {
                let _ = this.update_in(cx, |model, window, cx| {
                    if model.show_update(offer, cx) {
                        window.refresh();
                    }
                });
            }
        })
        .detach();
    }

    /// Show the banner for `offer` (or hide it): the check's answer.
    #[cfg_attr(
        not(feature = "license"),
        allow(dead_code, reason = "only the direct download checks")
    )]
    /// Whether the banner changed.
    pub fn show_update(&mut self, offer: Option<String>, cx: &mut Context<Self>) -> bool {
        let offer = offer.filter(|version| update_check::newer(version, CURRENT));
        if self.update.enabled && self.update.offer != offer {
            self.update.offer = offer;
            cx.notify();
            return true;
        }
        false
    }

    /// The banner's ✕: hidden for this version, for good.
    pub fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.update.offer.take() else {
            return;
        };
        if let Some(path) = &self.update.path {
            update_check::dismiss(path, &version);
        }
        cx.notify();
    }

    /// Settings' "Check for updates once a day". Off hides the banner too.
    pub fn set_update_check(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.update.enabled = match &self.update.path {
            Some(path) => update_check::set_enabled(path, enabled).enabled,
            None => enabled,
        };
        // On again: the next launch checks.
        if !enabled {
            self.update.offer = None;
        }
        cx.notify();
    }

    /// "Download": the newest DMG (installer, AppImage), in the browser.
    pub fn open_update_download(&self, cx: &mut Context<Self>) {
        cx.open_url(&update_check::download_url());
    }

    /// "What's new": the offered version's release notes, in the browser.
    pub fn open_update_notes(&self, cx: &mut Context<Self>) {
        if let Some(version) = &self.update.offer {
            cx.open_url(&update_check::notes_url(version));
        }
    }
}
