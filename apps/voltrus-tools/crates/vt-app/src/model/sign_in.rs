//! What signing in with Voltrus needs from outside the app: the account's
//! PKCE calls and the macOS sign-in sheet (`ASWebAuthenticationSession`),
//! both behind traits so tests drive [`AppModel::sign_in`] without the
//! Keychain, the network or a browser.
//!
//! On a Mac whose default browser is Chromium-based, macOS lets that browser
//! host the sheet's session, and it can fail without a word: the page shows
//! but its redirect never comes back, or after the "wants to use
//! console.voltrus.id to sign in" prompt no window appears at all. Neither
//! case has a signal the app can trust: the presentation anchor is asked for
//! the prompt itself, before the browser is involved, and `start` returns
//! true in both. So the app never switches on its own (it could pull the
//! sheet from under someone typing a password); after
//! [`BROWSER_OFFER_AFTER`] without an answer it offers "Continue in your
//! browser" ([`AppModel::continue_sign_in_in_browser`]), which closes the
//! sheet and starts a new sign-in in the browser, back through the deep link.
//!
//! [`AppModel::sign_in`]: super::AppModel::sign_in
//! [`AppModel::continue_sign_in_in_browser`]: super::AppModel::continue_sign_in_in_browser

use std::time::Duration;

use gpui::Window;
use vt_store::account::{Account, Refresh, SignInError, WebOutcome};

/// How long the sheet may stay without an answer before the browser is
/// offered. Long enough for the sheet to appear on a slow Mac, short enough
/// that someone staring at "Signing in…" gets a way out.
pub const BROWSER_OFFER_AFTER: Duration = Duration::from_secs(7);

/// The toast when the sheet is slow and no sheet with the account row is up.
pub const SHEET_SLOW: &str = "Sign-in window didn't open? Continue in your browser instead.";

/// The account's sign-in calls ([`Account`] in the app). Blocking: run
/// [`SignInAccount::complete_sign_in`] off the UI thread.
pub trait SignInAccount: Send + Sync {
    /// Start a sign-in with a fresh PKCE state: the authorize URL, with this
    /// build's redirect. Replaces any sign-in in progress.
    fn begin_sign_in(&self) -> Result<String, String>;
    /// Drop the sign-in in progress.
    fn abandon_sign_in(&self);
    /// Whether `url` is this build's sign-in redirect.
    fn owns_callback(&self, url: &str) -> bool;
    /// Finish the sign-in in progress from its redirect; a redirect with
    /// another state is [`SignInError::Foreign`] and leaves it waiting.
    fn complete_sign_in(&self, url: &str) -> Result<Refresh, SignInError>;
}

impl SignInAccount for Account {
    fn begin_sign_in(&self) -> Result<String, String> {
        Self::begin_sign_in(self)
    }

    fn abandon_sign_in(&self) {
        Self::abandon_sign_in(self);
    }

    fn owns_callback(&self, url: &str) -> bool {
        Self::owns_callback(self, url)
    }

    fn complete_sign_in(&self, url: &str) -> Result<Refresh, SignInError> {
        Self::complete_sign_in(self, url)
    }
}

/// The in-app sign-in sheet. Main thread only.
pub trait WebSession {
    /// Whether this system has the sheet (macOS sold builds).
    fn available(&self) -> bool;
    /// Open `url` in the sheet on `window`; `on_done` runs once, on the main
    /// thread, unless the sheet is [`WebSession::cancel`]led first.
    fn start(
        &self,
        window: &Window,
        url: &str,
        on_done: Box<dyn Fn(WebOutcome)>,
    ) -> Result<(), String>;
    /// Close the open sheet without calling its `on_done`.
    fn cancel(&self);
}

/// `ASWebAuthenticationSession` on macOS; nothing elsewhere.
pub struct SystemSession;

impl WebSession for SystemSession {
    fn available(&self) -> bool {
        vt_store::account::has_web_sign_in()
    }

    fn start(
        &self,
        window: &Window,
        url: &str,
        on_done: Box<dyn Fn(WebOutcome)>,
    ) -> Result<(), String> {
        vt_store::account::web_sign_in(window, url, on_done)
    }

    fn cancel(&self) {
        vt_store::account::cancel_web_sign_in();
    }
}
