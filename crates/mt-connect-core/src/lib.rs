//! Voltrus Connect client core, without a UI framework.
//!
//! Sign in with a Voltrus account (OAuth 2.0 code + PKCE, see the console's `docs/connect-api.md` §1), keep the
//! tokens in a [`vault::Vault`] (the Keychain on macOS and iOS), refresh them, make authorized requests and read
//! `/api/connect/me`. [`profiles`] and [`sync`] keep an app's saved profiles in step with the server. [`web_auth`] runs the sign-in in `ASWebAuthenticationSession` on macOS and iOS; elsewhere the
//! app opens the system browser and hands the `voltrus-<slug>://connect` deep link to
//! [`session::Session::complete_sign_in`].
//!
//! [`ai`] is the Connect AI assistant client (register maps, diagnosis, ...).
//!
//! Used by `mt-connect` (the Tauri explorer apps) and by Voltrus Tools (GPUI).

pub mod ai;
pub mod api;
pub mod error;
pub mod model;
pub mod pkce;
pub mod profiles;
pub mod session;
pub mod sync;
pub mod vault;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod web_auth;

#[cfg(any(test, feature = "testutil"))]
pub mod testutil;

pub use error::ConnectError;
pub use reqwest::Method;
pub use url::Url;
pub use model::Me;
pub use session::Session;

/// The console every app signs in to.
pub const DEFAULT_API_BASE: &str = "https://console.voltrus.id";

/// The redirect URI registered for `client_id`: `voltrus-<client_id>://connect`.
pub fn redirect_uri(client_id: &str) -> String {
    format!("voltrus-{client_id}://connect")
}
