//! Sign in with Voltrus, and Voltrus Tools Pro from the account.
//!
//! Pro is the Voltrus Connect entitlement of the user's Voltrus account: one
//! subscription unlocks Voltrus Tools and the Connect services. The app signs
//! in with OAuth code + PKCE (client `voltrus-tools`, redirect
//! `voltrus-voltrus-tools://connect`, or `voltrus-tools-mas://connect` in the
//! Mac App Store build; `ASWebAuthenticationSession` on macOS, the system
//! browser and the deep link elsewhere) and reads
//! `GET /api/connect/me`: `entitlement` and `fallback.cutoff`.
//!
//! The rules, as for licence keys ([`crate::license`]):
//!
//! - The tokens and the last `/me` answer ([`AccountState`]) live in a
//!   [`Vault`]: the Keychain on macOS, Windows Credential Manager on
//!   Windows, files in `account/` beside `licence.json` elsewhere. So a
//!   subscriber is Pro at launch, offline included.
//! - Only a definitive answer changes Pro: `/me` answering (active or not),
//!   or the server ending the session (refresh token rejected, a second 401).
//!   An unreachable server, a 5xx or garbage keeps the saved state.
//! - App Store builds post each subscription's signed transaction to
//!   `POST /api/connect/app-store/transactions` after a purchase, a restore
//!   and at launch, so the account knows about it.
//!
//! [`Account`] is the blocking front the app calls from a background thread;
//! builds without the `connect` feature get none.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::AccountEntitlement;
#[cfg(feature = "connect")]
use crate::{Pro, ProSource, ms_to_seconds};

/// The Connect client id of Voltrus Tools.
pub const CLIENT_ID: &str = "voltrus-tools";
/// The sign-in redirect's URL scheme in the direct download (licence-key
/// builds on macOS, Windows and Linux) and source builds.
pub const DIRECT_CALLBACK_SCHEME: &str = "voltrus-voltrus-tools";
/// The sign-in redirect's URL scheme in the Mac App Store build. Its own, so
/// that with both copies on one Mac, macOS never hands one copy's redirect to
/// the other (which holds no sign-in to finish): the App Store bundle claims
/// only this one, the direct download only [`DIRECT_CALLBACK_SCHEME`].
pub const STORE_CALLBACK_SCHEME: &str = "voltrus-tools-mas";
/// The URL scheme of this build's sign-in redirect.
pub const CALLBACK_SCHEME: &str = if cfg!(feature = "store") {
    STORE_CALLBACK_SCHEME
} else {
    DIRECT_CALLBACK_SCHEME
};
/// This build's sign-in redirect, registered for [`CLIENT_ID`] in the console.
pub const REDIRECT_URI: &str = if cfg!(feature = "store") {
    "voltrus-tools-mas://connect"
} else {
    "voltrus-voltrus-tools://connect"
};
/// The Keychain service of the sign-in's items on macOS (and the
/// Credential Manager service on Windows).
#[cfg_attr(
    not(all(feature = "connect", any(target_os = "macos", windows))),
    allow(dead_code)
)]
const SERVICE: &str = "com.joyodigitama.voltrus-tools.connect";
/// The vault item holding the last [`AccountState`].
#[cfg_attr(not(feature = "connect"), allow(dead_code))]
const STATE_ITEM: &str = "account";
/// The vault item holding the last signed entitlement that carried a
/// fallback cutoff. It outlives the session (a sign-out, or the server
/// ending it after a long time offline): the fallback is permanent.
#[cfg_attr(not(feature = "connect"), allow(dead_code))]
const FALLBACK_ITEM: &str = "fallback";

/// The `pro` section of `store.json`: where to sign in and where to
/// subscribe. Prices are never built in: see [`crate::pricing`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProConfig {
    #[serde(default = "default_api_base")]
    pub api_base: String,
    /// The pricing page "Subscribe" and "See plans" open in licence-key
    /// builds.
    pub subscribe_url: String,
}

fn default_api_base() -> String {
    "https://console.voltrus.id".to_owned()
}

#[derive(Deserialize)]
struct StoreJson {
    pro: ProConfig,
}

impl ProConfig {
    /// The configuration built into the app from `store.json`.
    pub fn bundled() -> Self {
        Self::parse(include_str!("../store.json")).unwrap_or_else(|_| Self {
            api_base: default_api_base(),
            subscribe_url: crate::pricing::PLANS_URL.to_owned(),
        })
    }

    fn parse(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str::<StoreJson>(json).map(|store| store.pro)
    }

    /// The console page where the signed-in user deletes the Voltrus
    /// account (confirmed there with an emailed code), the same page the
    /// explorers open (`mt-connect`'s `delete_account_url`).
    pub fn delete_account_url(&self) -> String {
        format!(
            "{}/app/settings?delete=1",
            self.api_base.trim_end_matches('/')
        )
    }
}

/// The signed-in account as last confirmed by `/me`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountState {
    pub email: String,
    #[serde(default)]
    pub entitlement: AccountEntitlement,
    /// StoreKit's `appAccountToken` for purchases bound to this account.
    #[serde(default)]
    pub app_account_token: Option<String>,
    /// `/me`'s `signed_entitlement`: the only part of a saved state that is
    /// trusted ([`AccountState::trusted`]).
    #[serde(default)]
    pub signed: Option<String>,
    /// The account's user id, to tell the connections it created from the
    /// ones its teams share.
    #[serde(default)]
    pub user_id: String,
    /// The teams the account is in (`/me`), listed whatever the
    /// entitlement. Shown and offered for sharing only: the server checks
    /// membership and the entitlement on every write.
    #[serde(default)]
    pub teams: Vec<Team>,
}

/// A team the account is in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    /// `owner`, `member` or `billing_admin`.
    #[serde(default)]
    pub role: String,
}

impl Team {
    /// Whether the account sees and shares this team's connections: billing
    /// admins hold no seat and never do.
    pub fn shares(&self) -> bool {
        self.role != "billing_admin"
    }
}

#[cfg(feature = "connect")]
impl AccountState {
    /// What `/me` says: Pro while `entitlement.active`, and the fallback's
    /// cutoff (milliseconds there, seconds here).
    pub fn from_me(me: &mt_connect_core::Me) -> Self {
        let pro = me.entitlement.active.then(|| Pro {
            expires_at: me.entitlement.expires_at.map(ms_to_seconds),
            source: ProSource::from_api(&me.entitlement.source),
        });
        Self {
            email: me.user.email.clone(),
            entitlement: AccountEntitlement {
                pro,
                fallback_cutoff: me.fallback_cutoff().map(ms_to_seconds),
                lease_until: None,
            },
            app_account_token: me.app_account_token.clone(),
            signed: me.signed_entitlement.clone(),
            user_id: me.user.id.clone(),
            teams: me
                .teams
                .iter()
                .map(|team| Team {
                    id: team.id.clone(),
                    name: team.name.clone(),
                    role: team.role.clone().unwrap_or_default(),
                })
                .collect(),
        }
    }

    /// The state as saved on disk, with its entitlement taken from the
    /// signed copy only: an edited file, a missing or bad signature gives no
    /// Pro and no fallback until `/me` answers again. The account's Pro then
    /// lasts until the token's lease runs out.
    pub fn trusted(self) -> Self {
        self.trusted_with(&crate::signed::PUBLIC_KEY)
    }

    fn trusted_with(mut self, key: &[u8; 32]) -> Self {
        self.entitlement = self
            .signed
            .as_deref()
            .and_then(|token| crate::signed::verify_with(key, token))
            .map_or_else(AccountEntitlement::default, |signed| {
                entitlement_from(&signed, self.entitlement.pro.map(|pro| pro.source))
            });
        self
    }
}

/// The entitlement in a verified token. The source is only shown, never
/// decides anything, so it may come from the unsigned copy.
#[cfg(feature = "connect")]
fn entitlement_from(
    signed: &crate::signed::Payload,
    source: Option<ProSource>,
) -> AccountEntitlement {
    AccountEntitlement {
        pro: signed.active.then(|| Pro {
            expires_at: signed.expires_at.map(ms_to_seconds),
            source: source.unwrap_or(ProSource::Console),
        }),
        fallback_cutoff: signed.fallback_cutoff.map(ms_to_seconds),
        lease_until: Some(ms_to_seconds(signed.until)),
    }
}

/// What [`Account::link_transactions`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Linked {
    /// Transactions the account took (now attached to it, also when they
    /// were bought under another Voltrus account).
    pub linked: usize,
    /// The first refusal worth telling the user.
    pub refusal: Option<String>,
    /// Some transaction couldn't be posted (offline, 5xx): try later.
    pub unreachable: bool,
}

/// What [`Account::adopt_shared_sign_in`] found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adopted {
    /// The account as saved by the copy that signed in.
    pub state: AccountState,
    /// StoreKit's answer, when it gave one.
    pub snapshot: Option<crate::Snapshot>,
    /// The subscriptions in it posted to the account.
    pub linked: Linked,
    /// `/me` after the link.
    pub refresh: Refresh,
}

/// The answer to [`Account::refresh`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refresh {
    /// `/me` answered; saved.
    Fresh(AccountState),
    /// The server ended the session (or there was none): signed out here.
    SignedOut,
    /// No verdict (offline, 5xx, garbage): the saved state stays.
    Unreachable(String),
}

/// How a sign-in redirect ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInError {
    /// A redirect that isn't the sign-in this app started: ignore it.
    Foreign,
    Failed(String),
}

impl std::fmt::Display for SignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Foreign => f.write_str("The sign-in response did not match this request."),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

/// How the in-app sign-in sheet ended (macOS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebOutcome {
    /// The redirect, to pass to [`Account::complete_sign_in`].
    Callback(String),
    Cancelled,
    Failed(String),
}

/// Open the console's sign-in page in `ASWebAuthenticationSession`, as a
/// sheet on `window` (gpui's `Window` qualifies). `on_done` runs once, on the
/// main thread. Call on the main thread. Elsewhere than macOS (or without
/// the `connect` feature) it fails: open the URL in the browser and wait for
/// the deep link instead.
pub fn web_sign_in(
    window: &impl raw_window_handle::HasWindowHandle,
    authorize_url: &str,
    on_done: impl Fn(WebOutcome) + 'static,
) -> Result<(), String> {
    #[cfg(all(feature = "connect", target_os = "macos"))]
    {
        use mt_connect_core::web_auth;
        use raw_window_handle::RawWindowHandle;
        let handle = window.window_handle().map_err(|e| e.to_string())?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return Err("The main window is not available.".to_owned());
        };
        let url = mt_connect_core::Url::parse(authorize_url).map_err(|e| e.to_string())?;
        web_auth::start(
            appkit.ns_view.as_ptr(),
            &url,
            CALLBACK_SCHEME,
            move |outcome| {
                on_done(match outcome {
                    web_auth::Outcome::Callback(url) => WebOutcome::Callback(url.to_string()),
                    web_auth::Outcome::Cancelled => WebOutcome::Cancelled,
                    web_auth::Outcome::Failed(message) => WebOutcome::Failed(message),
                });
            },
        )
    }
    #[cfg(not(all(feature = "connect", target_os = "macos")))]
    {
        let _ = (window, authorize_url, on_done);
        Err("The sign-in sheet needs macOS.".to_owned())
    }
}

/// Close the sign-in sheet [`web_sign_in`] opened, without calling its
/// `on_done`: a completion that still comes from it is dropped. For giving
/// up on a sheet that never appeared (seen on Macs whose default browser
/// hosts the session) and signing in through the browser instead. Call on
/// the main thread; nothing happens when no sheet is open, or off macOS.
pub fn cancel_web_sign_in() {
    #[cfg(all(feature = "connect", target_os = "macos"))]
    mt_connect_core::web_auth::cancel();
}

/// Whether [`web_sign_in`] can show the sign-in sheet on this system.
pub const fn has_web_sign_in() -> bool {
    cfg!(all(feature = "connect", target_os = "macos"))
}

/// The Voltrus account: blocking, so call it off the UI thread.
pub struct Account {
    #[cfg(feature = "connect")]
    runtime: tokio::runtime::Runtime,
    #[cfg(feature = "connect")]
    inner: client::Client,
}

impl Account {
    /// The account client, keeping its secrets in the Keychain on macOS and
    /// under `data_dir/account` elsewhere. `None` in builds without the
    /// `connect` feature, or when no HTTP runtime could start.
    pub fn open(config: &ProConfig, data_dir: PathBuf) -> Option<Self> {
        #[cfg(feature = "connect")]
        {
            Self::with(&config.api_base, client::platform_vault(data_dir))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = (config, data_dir);
            None
        }
    }

    #[cfg(feature = "connect")]
    fn with(api_base: &str, vault: Box<dyn mt_connect_core::vault::Vault>) -> Option<Self> {
        Self::with_key(api_base, vault, crate::signed::PUBLIC_KEY)
    }

    /// With the key that verifies signed entitlements (tests sign with
    /// their own).
    #[cfg(feature = "connect")]
    fn with_key(
        api_base: &str,
        vault: Box<dyn mt_connect_core::vault::Vault>,
        key: [u8; 32],
    ) -> Option<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("voltrus-account")
            .enable_all()
            .build()
            .ok()?;
        let inner = client::Client::new(api_base, vault, key)?;
        Some(Self { runtime, inner })
    }

    /// The saved account, without asking the server: Pro at launch, offline
    /// included. `None` when signed out.
    pub fn saved(&self) -> Option<AccountState> {
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.saved())
        }
        #[cfg(not(feature = "connect"))]
        {
            None
        }
    }

    /// Start a sign-in: the console's authorize URL to open.
    pub fn begin_sign_in(&self) -> Result<String, String> {
        #[cfg(feature = "connect")]
        {
            self.inner.begin_sign_in()
        }
        #[cfg(not(feature = "connect"))]
        {
            Err("This build of Voltrus Tools has no sign-in.".to_owned())
        }
    }

    /// The user closed the sign-in sheet.
    pub fn abandon_sign_in(&self) {
        #[cfg(feature = "connect")]
        self.inner.abandon_sign_in();
    }

    /// Whether `url` is the sign-in redirect (deep link) of this app.
    pub fn owns_callback(&self, url: &str) -> bool {
        #[cfg(feature = "connect")]
        {
            self.inner.owns_callback(url)
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = url;
            false
        }
    }

    /// Finish a sign-in from its redirect, then read `/me`.
    pub fn complete_sign_in(&self, url: &str) -> Result<Refresh, SignInError> {
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.complete_sign_in(url))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = url;
            Err(SignInError::Failed(
                "This build of Voltrus Tools has no sign-in.".to_owned(),
            ))
        }
    }

    /// Ask `/me` again.
    pub fn refresh(&self) -> Refresh {
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.refresh())
        }
        #[cfg(not(feature = "connect"))]
        {
            Refresh::SignedOut
        }
    }

    /// App Store builds: post each signed subscription transaction (its
    /// original transaction) to the signed-in account,
    /// `POST /api/connect/app-store/transactions`. The subscription belongs
    /// to the Apple ID, so the console attaches it to this account even when
    /// it was bought under another Voltrus account (Restore Purchases after
    /// signing in with a different account); that account loses Pro.
    /// Failures to reach the server are reported, not retried: the next
    /// launch posts again.
    pub fn link_transactions(&self, signed: &[String]) -> Linked {
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.link_transactions(signed))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = signed;
            Linked::default()
        }
    }

    /// A sign-in another copy of Voltrus Tools on this Mac (the direct
    /// download beside the App Store build, or the other way round) saved in
    /// the Keychain they share while this copy was signed out. Call it only
    /// while signed out here: it reads the saved session again, and when it
    /// now holds an account, posts the subscriptions in `snapshot`
    /// (StoreKit's answer; asked only then, and only in App Store builds) to
    /// it and asks `/me`. So an App Store subscription bought before signing
    /// in joins the account now, not at the next launch. `None` while there
    /// is still no account.
    pub fn adopt_shared_sign_in(
        &self,
        snapshot: impl FnOnce() -> Result<crate::Snapshot, crate::StoreError>,
    ) -> Option<Adopted> {
        #[cfg(feature = "connect")]
        {
            let state = self.runtime.block_on(self.inner.reload_saved())?;
            eprintln!("account: signed in through another copy of Voltrus Tools on this computer");
            let mut linked = Linked::default();
            let snapshot = if crate::store_build() {
                let snapshot = snapshot()
                    .inspect_err(|e| eprintln!("account: the App Store did not answer: {e}"))
                    .ok();
                let transactions = snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.transactions.as_slice())
                    .unwrap_or_default();
                linked = self.link_found(transactions, "a sign-in in another copy");
                snapshot
            } else {
                None
            };
            let refresh = self.refresh();
            Some(Adopted {
                state,
                snapshot,
                linked,
                refresh,
            })
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = snapshot;
            None
        }
    }

    /// [`Account::link_transactions`], logging when StoreKit found nothing
    /// to link `after` something (a sign-in): the console then never hears
    /// of a subscription.
    pub fn link_found(&self, signed: &[String], after: &str) -> Linked {
        if signed.is_empty() {
            eprintln!("account: no App Store subscription to link after {after}");
            return Linked::default();
        }
        self.link_transactions(signed)
    }

    /// The fallback cutoff (Unix seconds) kept on this Mac from the last
    /// signed entitlement that had one, signed in or not. Verified against
    /// the console's key on every read.
    pub fn kept_fallback(&self) -> Option<i64> {
        #[cfg(feature = "connect")]
        {
            self.inner.kept_fallback()
        }
        #[cfg(not(feature = "connect"))]
        {
            None
        }
    }

    /// One sync pass of the saved connections (see [`crate::cloud`]). Asks
    /// the server nothing unless `entitlements` allow cloud services at
    /// `now`: an active subscription or Team seat.
    pub fn sync_profiles(
        &self,
        entitlements: &crate::Entitlements,
        now: i64,
        request: crate::cloud::SyncRequest,
    ) -> Result<crate::cloud::SyncResult, crate::cloud::SyncError> {
        if !entitlements.cloud_services(now) {
            return Err(crate::cloud::SyncError::NotEntitled);
        }
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.sync_profiles(request))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = request;
            Err(crate::cloud::SyncError::SignedOut)
        }
    }

    /// The assistant's flag, entitlement and quota for this account
    /// (`GET /api/connect/ai/status`). Asks nothing without cloud services.
    pub fn ai_status(
        &self,
        entitlements: &crate::Entitlements,
        now: i64,
    ) -> Result<crate::ai::AiStatus, crate::ai::AiError> {
        if !entitlements.cloud_services(now) {
            return Err(crate::ai::AiError::NotEntitled);
        }
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.ai_status())
        }
        #[cfg(not(feature = "connect"))]
        {
            Err(crate::ai::AiError::SignedOut)
        }
    }

    /// The assistant's status for a signed-in account, whatever its plan:
    /// the free AI imports are everyone's (`GET /api/connect/ai/status`).
    pub fn assist_status(&self) -> Result<crate::ai::AiStatus, crate::ai::AiError> {
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.ai_status())
        }
        #[cfg(not(feature = "connect"))]
        {
            Err(crate::ai::AiError::SignedOut)
        }
    }

    /// A dropped PDF manual's register rows and page text
    /// (`POST /api/connect/ai/assist/extract?mode=pdf_rows`). The console
    /// decides who may (AI Plus, grandfathered Pro, or a free import) and
    /// counts it. `pdf` goes as the raw body (up to 24 MB, no base64).
    pub fn assist_extract(&self, pdf: &[u8]) -> Result<serde_json::Value, crate::ai::AiError> {
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.assist_extract(pdf))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = pdf;
            Err(crate::ai::AiError::SignedOut)
        }
    }

    /// Which column of a register list holds what
    /// (`POST /api/connect/ai/assist/extract`, mode `map_columns`): only the
    /// header and a few sample rows are sent. Same rules as a PDF.
    pub fn assist_map_columns(
        &self,
        header: &[String],
        sample: &[Vec<String>],
    ) -> Result<serde_json::Value, crate::ai::AiError> {
        #[cfg(feature = "connect")]
        {
            let payload = serde_json::json!({
                "mode": "map_columns",
                "table": { "header": header, "sample_rows": sample },
            });
            self.runtime.block_on(self.inner.assist_json(&payload))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = (header, sample);
            Err(crate::ai::AiError::SignedOut)
        }
    }

    /// One chat turn of the assistant (`POST /api/connect/ai/assist/turn`):
    /// the request JSON in, the event-stream body out. AI Plus only; the
    /// console refuses others with `ai_plus_required`.
    pub fn assist_turn(&self, request: &serde_json::Value) -> Result<String, crate::ai::AiError> {
        let mut body = String::new();
        self.assist_turn_stream(request, &mut |piece| {
            body.push_str(piece);
            true
        })?;
        Ok(body)
    }

    /// [`Account::assist_turn`] as it arrives: each piece of the body goes
    /// to `chunk`, which returns `false` to stop reading.
    pub fn assist_turn_stream(
        &self,
        request: &serde_json::Value,
        chunk: &mut dyn FnMut(&str) -> bool,
    ) -> Result<(), crate::ai::AiError> {
        #[cfg(feature = "connect")]
        {
            self.runtime
                .block_on(self.inner.assist_turn_stream(request, chunk))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = (request, chunk);
            Err(crate::ai::AiError::SignedOut)
        }
    }

    /// One register-map lookup (see [`crate::ai`]). Asks the server nothing
    /// unless `entitlements` allow cloud services at `now`: an active
    /// subscription or Team seat.
    pub fn register_map(
        &self,
        entitlements: &crate::Entitlements,
        now: i64,
        request: &crate::ai::RegisterMapRequest,
    ) -> Result<crate::ai::RegisterMapAnswer, crate::ai::AiError> {
        if !entitlements.cloud_services(now) {
            return Err(crate::ai::AiError::NotEntitled);
        }
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.register_map(request))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = request;
            Err(crate::ai::AiError::SignedOut)
        }
    }

    /// The Voltrus Remote sites of this account and its teams (see
    /// [`crate::remote`]). Asks nothing without cloud services.
    pub fn remote_sites(
        &self,
        entitlements: &crate::Entitlements,
        now: i64,
    ) -> Result<Vec<crate::remote::RemoteSite>, crate::remote::RemoteError> {
        if !entitlements.cloud_services(now) {
            return Err(crate::remote::RemoteError::NotEntitled);
        }
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.remote_sites())
        }
        #[cfg(not(feature = "connect"))]
        {
            Err(crate::remote::RemoteError::SignedOut)
        }
    }

    /// How to join Remote site `site_id` from this computer. Asks nothing
    /// without cloud services.
    pub fn remote_join(
        &self,
        entitlements: &crate::Entitlements,
        now: i64,
        site_id: &str,
    ) -> Result<crate::remote::RemoteJoin, crate::remote::RemoteError> {
        if !entitlements.cloud_services(now) {
            return Err(crate::remote::RemoteError::NotEntitled);
        }
        if !crate::remote::safe_id(site_id) {
            return Err(crate::remote::RemoteError::NotFound);
        }
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.remote_join(site_id))
        }
        #[cfg(not(feature = "connect"))]
        {
            Err(crate::remote::RemoteError::SignedOut)
        }
    }

    /// Sign out here and, best effort, revoke the grant on the server.
    pub fn sign_out(&self) {
        #[cfg(feature = "connect")]
        self.runtime.block_on(self.inner.sign_out());
    }
}

#[cfg(all(test, feature = "connect"))]
impl Account {
    /// An account signed in at an earlier launch, against `base`.
    pub(crate) fn signed_in_for_test(base: &str) -> Self {
        let account = Self::with(
            base,
            Box::new(mt_connect_core::vault::MemoryVault::default()),
        )
        .expect("a client");
        let far = mt_connect_core::session::system_now() + 3600;
        account
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);
        account
    }

    /// An account over `other`'s vault that verifies with the console's key.
    fn open_for_test(other: &Self) -> Self {
        Self {
            runtime: tokio::runtime::Runtime::new().expect("a runtime"),
            inner: other.inner.real_key_for_test().expect("a client"),
        }
    }
}

#[cfg(feature = "connect")]
mod client {
    use std::path::PathBuf;
    use std::sync::Arc;

    use mt_connect_core::api::Api;
    use mt_connect_core::vault::Vault;
    use mt_connect_core::{ConnectError, Me, Method, Session, Url};
    use serde::Deserialize;
    use serde_json::json;

    use super::{
        AccountState, CLIENT_ID, FALLBACK_ITEM, Linked, REDIRECT_URI, Refresh, STATE_ITEM,
        SignInError,
    };
    use crate::ms_to_seconds;
    use crate::signed::{Payload, verify_with};

    /// The Keychain on macOS; Credential Manager on Windows (moving in the
    /// files an earlier release kept in `data_dir/account`); files in
    /// `data_dir/account` elsewhere.
    pub fn platform_vault(data_dir: PathBuf) -> Box<dyn Vault> {
        #[cfg(target_os = "macos")]
        {
            let _ = data_dir;
            Box::new(mt_connect_core::vault::KeychainVault::new(super::SERVICE))
        }
        #[cfg(windows)]
        {
            use crate::credentials::{CredentialStore, WindowsCredentials, migrate_dir};
            let store = CredentialStore::new(super::SERVICE, WindowsCredentials);
            migrate_dir(&data_dir.join("account"), &store);
            Box::new(store)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Box::new(mt_connect_core::vault::FileVault::new(
                data_dir.join("account"),
            ))
        }
    }

    /// One vault shared by the session (tokens) and the saved state.
    #[derive(Clone)]
    pub struct Shared(Arc<dyn Vault>);

    impl Vault for Shared {
        fn get(&self, key: &str) -> Result<Option<String>, ConnectError> {
            self.0.get(key)
        }
        fn set(&self, key: &str, value: &str) -> Result<(), ConnectError> {
            self.0.set(key, value)
        }
        fn delete(&self, key: &str) -> Result<(), ConnectError> {
            self.0.delete(key)
        }
    }

    pub struct Client {
        session: Session,
        vault: Shared,
        /// Verifies signed entitlements.
        key: [u8; 32],
    }

    impl Client {
        pub fn new(api_base: &str, vault: Box<dyn Vault>, key: [u8; 32]) -> Option<Self> {
            let vault = Shared(Arc::from(vault));
            let api = Api::new(api_base).ok()?;
            let device = format!("Voltrus Tools on {}", std::env::consts::OS);
            let session = Session::new(
                api,
                Box::new(vault.clone()),
                CLIENT_ID,
                REDIRECT_URI,
                &device,
            );
            Some(Self {
                session,
                vault,
                key,
            })
        }

        /// The saved state, trusted only as far as its signature goes.
        fn load_state(&self) -> Option<AccountState> {
            self.vault
                .get(STATE_ITEM)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<AccountState>(&raw).ok())
                .map(|state| state.trusted_with(&self.key))
        }

        fn kept_token(&self) -> Option<Payload> {
            self.vault
                .get(FALLBACK_ITEM)
                .ok()
                .flatten()
                .and_then(|token| verify_with(&self.key, &token))
        }

        pub fn kept_fallback(&self) -> Option<i64> {
            self.kept_token()
                .and_then(|payload| payload.fallback_cutoff)
                .map(ms_to_seconds)
        }

        /// Keep a fresh signed entitlement's fallback beyond the session. A
        /// fresh answer for the same user without one (a refund) drops it;
        /// another account's answer leaves the kept one alone.
        fn keep_fallback(&self, state: &AccountState) {
            let Some((token, fresh)) = state
                .signed
                .as_deref()
                .and_then(|token| verify_with(&self.key, token).map(|p| (token, p)))
            else {
                return;
            };
            let result = if fresh.fallback_cutoff.is_some() {
                self.vault.set(FALLBACK_ITEM, token)
            } else if self.kept_token().is_some_and(|kept| kept.sub == fresh.sub) {
                self.vault.delete(FALLBACK_ITEM)
            } else {
                Ok(())
            };
            if let Err(e) = result {
                eprintln!("account: {e}");
            }
        }

        fn store_state(&self, state: &AccountState) {
            self.keep_fallback(state);
            match serde_json::to_string(state) {
                Ok(raw) => {
                    if let Err(e) = self.vault.set(STATE_ITEM, &raw) {
                        eprintln!("account: {e}");
                    }
                }
                Err(e) => eprintln!("account: {e}"),
            }
        }

        fn forget_state(&self) {
            if let Err(e) = self.vault.delete(STATE_ITEM) {
                eprintln!("account: {e}");
            }
        }

        pub async fn saved(&self) -> Option<AccountState> {
            match self.session.is_signed_in().await {
                Ok(true) => Some(self.load_state().unwrap_or_default()),
                Ok(false) => None,
                // The Keychain is locked or unreadable: the state is unknown,
                // so trust what is saved.
                Err(e) => {
                    eprintln!("account: {e}");
                    self.load_state()
                }
            }
        }

        /// The saved account, read from the vault again (another copy of the
        /// app may have signed in through it).
        pub async fn reload_saved(&self) -> Option<AccountState> {
            match self.session.reload().await {
                Ok(true) => Some(self.load_state().unwrap_or_default()),
                Ok(false) => None,
                Err(e) => {
                    eprintln!("account: {e}");
                    None
                }
            }
        }

        pub fn begin_sign_in(&self) -> Result<String, String> {
            self.session
                .begin_sign_in()
                .map(|url| url.to_string())
                .map_err(|e| e.to_string())
        }

        pub fn abandon_sign_in(&self) {
            self.session.abandon_sign_in();
        }

        pub fn owns_callback(&self, url: &str) -> bool {
            Url::parse(url).is_ok_and(|url| self.session.owns_callback(&url))
        }

        pub async fn complete_sign_in(&self, url: &str) -> Result<Refresh, SignInError> {
            let url = Url::parse(url).map_err(|_| SignInError::Foreign)?;
            if !self.session.owns_callback(&url) {
                return Err(SignInError::Foreign);
            }
            match self.session.complete_sign_in(&url).await {
                Ok(()) => Ok(self.refresh().await),
                Err(ConnectError::ForeignCallback) => Err(SignInError::Foreign),
                Err(e) => Err(SignInError::Failed(e.to_string())),
            }
        }

        pub async fn refresh(&self) -> Refresh {
            match self
                .session
                .request(Method::GET, "/api/connect/me", None)
                .await
            {
                Ok(res) if res.ok() => match serde_json::from_str::<Me>(&res.body) {
                    Ok(me) => {
                        let state = AccountState::from_me(&me);
                        self.store_state(&state);
                        Refresh::Fresh(state)
                    }
                    Err(e) => Refresh::Unreachable(format!("Unexpected answer from Voltrus: {e}")),
                },
                // A 4xx or 5xx other than a rejected session is no verdict
                // on the subscription.
                Ok(res) => Refresh::Unreachable(res.error().to_string()),
                Err(ConnectError::NotSignedIn) => {
                    self.forget_state();
                    Refresh::SignedOut
                }
                Err(e) => Refresh::Unreachable(e.to_string()),
            }
        }

        pub async fn link_transactions(&self, signed: &[String]) -> Linked {
            #[derive(Deserialize)]
            struct Refusal {
                #[serde(default)]
                error: Option<String>,
            }
            let mut report = Linked::default();
            for jws in signed {
                let body = json!({ "signed_transaction": jws });
                let res = match self
                    .session
                    .request(
                        Method::POST,
                        "/api/connect/app-store/transactions",
                        Some(&body),
                    )
                    .await
                {
                    Ok(res) => res,
                    Err(e) => {
                        eprintln!("account: linking a subscription failed: {e}");
                        report.unreachable = true;
                        continue;
                    }
                };
                if res.ok() {
                    report.linked += 1;
                    continue;
                }
                let code = serde_json::from_str::<Refusal>(&res.body)
                    .ok()
                    .and_then(|r| r.error);
                // The status and the console's code only: never the
                // transaction or a token.
                eprintln!(
                    "account: linking a subscription was refused: HTTP {} ({})",
                    res.status,
                    code.as_deref().unwrap_or("no code")
                );
                let message = match code.as_deref() {
                    Some("moved_recently") => Some(
                        "This App Store subscription moved to another Voltrus account in the \
                         last 24 hours, so it can't move again yet. Try again tomorrow, or write \
                         to support@voltrus.id."
                            .to_owned(),
                    ),
                    Some("already_linked") => Some(
                        "This App Store subscription belongs to another Voltrus account. Sign in \
                         with that account to use it."
                            .to_owned(),
                    ),
                    _ => {
                        if res.status >= 500 {
                            report.unreachable = true;
                        }
                        None
                    }
                };
                if report.refusal.is_none() {
                    report.refusal = message;
                }
            }
            report
        }

        pub async fn sync_profiles(
            &self,
            request: crate::cloud::SyncRequest,
        ) -> Result<crate::cloud::SyncResult, crate::cloud::SyncError> {
            use crate::cloud::SyncError;
            // The plain types mirror the Connect engine's field for field.
            let request: mt_connect_core::sync::SyncRequest = serde_json::to_value(request)
                .and_then(serde_json::from_value)
                .map_err(|e| SyncError::Unreachable(e.to_string()))?;
            let result = mt_connect_core::sync::run(&self.session, CLIENT_ID, request)
                .await
                .map_err(|e| match e {
                    ConnectError::NotSignedIn => SyncError::SignedOut,
                    e => SyncError::Unreachable(e.to_string()),
                })?;
            serde_json::to_value(result)
                .and_then(serde_json::from_value)
                .map_err(|e| SyncError::Unreachable(e.to_string()))
        }

        pub async fn ai_status(&self) -> Result<crate::ai::AiStatus, crate::ai::AiError> {
            let value = mt_connect_core::ai::status(&self.session)
                .await
                .map_err(ai_error)?;
            Ok(crate::ai::AiStatus::from_json(&value))
        }

        pub async fn assist_extract(
            &self,
            pdf: &[u8],
        ) -> Result<serde_json::Value, crate::ai::AiError> {
            mt_connect_core::ai::run_bytes(
                &self.session,
                "assist_extract",
                "?mode=pdf_rows",
                "application/pdf",
                pdf,
            )
            .await
            .map_err(ai_error)
        }

        pub async fn assist_json(
            &self,
            payload: &serde_json::Value,
        ) -> Result<serde_json::Value, crate::ai::AiError> {
            mt_connect_core::ai::run(&self.session, "assist_extract", payload)
                .await
                .map_err(ai_error)
        }

        pub async fn assist_turn_stream(
            &self,
            request: &serde_json::Value,
            chunk: &mut dyn FnMut(&str) -> bool,
        ) -> Result<(), crate::ai::AiError> {
            mt_connect_core::ai::run_stream(&self.session, "assist_turn", request, chunk)
                .await
                .map_err(ai_error)
        }

        pub async fn register_map(
            &self,
            request: &crate::ai::RegisterMapRequest,
        ) -> Result<crate::ai::RegisterMapAnswer, crate::ai::AiError> {
            let payload = serde_json::to_value(request)
                .map_err(|e| crate::ai::AiError::Invalid(e.to_string()))?;
            let value = mt_connect_core::ai::run(&self.session, "register_map", &payload)
                .await
                .map_err(ai_error)?;
            crate::ai::RegisterMapAnswer::from_json(&value)
        }

        pub async fn remote_sites(
            &self,
        ) -> Result<Vec<crate::remote::RemoteSite>, crate::remote::RemoteError> {
            #[derive(Deserialize)]
            struct Items {
                items: Vec<crate::remote::RemoteSite>,
            }
            let res = self
                .session
                .request(Method::GET, "/api/connect/remote/sites", None)
                .await
                .map_err(remote_error)?;
            Ok(res.json::<Items>().map_err(remote_error)?.items)
        }

        pub async fn remote_join(
            &self,
            site_id: &str,
        ) -> Result<crate::remote::RemoteJoin, crate::remote::RemoteError> {
            let res = self
                .session
                .request(
                    Method::GET,
                    &format!("/api/connect/remote/sites/{site_id}/join"),
                    None,
                )
                .await
                .map_err(remote_error)?;
            res.json().map_err(remote_error)
        }

        pub async fn sign_out(&self) {
            if let Err(e) = self.session.sign_out().await {
                eprintln!("account: {e}");
            }
            self.forget_state();
        }
    }

    fn remote_error(error: ConnectError) -> crate::remote::RemoteError {
        match error {
            ConnectError::NotSignedIn => crate::remote::RemoteError::SignedOut,
            ConnectError::Api {
                status, message, ..
            } => crate::remote::from_status(status, message),
            e => crate::remote::RemoteError::Unreachable(e.to_string()),
        }
    }

    fn ai_error(failure: mt_connect_core::ai::AiFailure) -> crate::ai::AiError {
        crate::ai::AiError::from_refusal(
            failure.status,
            &failure.code,
            &failure.message,
            failure.quota.as_ref(),
        )
    }

    #[cfg(test)]
    impl Client {
        /// A client over the same vault, verifying with the console's key.
        pub fn real_key_for_test(&self) -> Option<Self> {
            let api = Api::new("http://127.0.0.1:1").ok()?;
            let session = Session::new(
                api,
                Box::new(self.vault.clone()),
                CLIENT_ID,
                REDIRECT_URI,
                "test",
            );
            Some(Self {
                session,
                vault: self.vault.clone(),
                key: crate::signed::PUBLIC_KEY,
            })
        }

        pub fn session_for_test(&self) -> &Session {
            &self.session
        }

        pub fn vault_for_test(&self) -> Shared {
            self.vault.clone()
        }

        pub fn store_state_for_test(&self) {
            self.store_state(&AccountState {
                email: "ops@plant.example".to_owned(),
                ..AccountState::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_config_names_the_console_and_the_pricing_page() {
        let config = ProConfig::bundled();
        assert_eq!(config.api_base, "https://console.voltrus.id");
        assert_eq!(config.subscribe_url, crate::pricing::PLANS_URL);
        assert_eq!(
            ProConfig::parse(include_str!("../store.json")).ok(),
            Some(config)
        );
    }

    #[test]
    fn delete_account_opens_the_console_settings_of_the_configured_console() {
        assert_eq!(
            ProConfig::bundled().delete_account_url(),
            "https://console.voltrus.id/app/settings?delete=1"
        );
        let staging = ProConfig {
            api_base: "https://staging.console.example/".to_owned(),
            subscribe_url: String::new(),
        };
        assert_eq!(
            staging.delete_account_url(),
            "https://staging.console.example/app/settings?delete=1"
        );
    }

    #[test]
    fn the_redirect_follows_the_connect_convention() {
        assert_eq!(REDIRECT_URI, format!("{CALLBACK_SCHEME}://connect"));
        assert_eq!(DIRECT_CALLBACK_SCHEME, format!("voltrus-{CLIENT_ID}"));
        assert_ne!(STORE_CALLBACK_SCHEME, DIRECT_CALLBACK_SCHEME);
    }

    #[test]
    fn each_build_has_its_own_redirect() {
        if cfg!(feature = "store") {
            assert_eq!(CALLBACK_SCHEME, "voltrus-tools-mas");
            assert_eq!(REDIRECT_URI, "voltrus-tools-mas://connect");
        } else {
            assert_eq!(CALLBACK_SCHEME, "voltrus-voltrus-tools");
            assert_eq!(REDIRECT_URI, "voltrus-voltrus-tools://connect");
        }
    }

    #[test]
    #[cfg(not(feature = "connect"))]
    fn builds_without_the_feature_have_no_account() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Account::open(&ProConfig::bundled(), dir.path().to_owned()).is_none());
    }
}

#[cfg(test)]
#[cfg(feature = "connect")]
mod client_tests {
    use mt_connect_core::testutil::{MockServer, Reply, json};
    use mt_connect_core::vault::MemoryVault;
    use serde_json::json;

    use super::*;

    const ME: &str = "/api/connect/me";
    const LINK: &str = "/api/connect/app-store/transactions";
    /// 2027-01-01T00:00:00Z
    const EXPIRES_MS: i64 = 1_798_761_600_000;

    fn me(active: bool, fallback: Option<serde_json::Value>) -> serde_json::Value {
        let mut body = json!({
            "user": { "id": "u1", "email": "ops@plant.example", "email_verified": true },
            "client_id": "voltrus-tools",
            "entitlement": {
                "active": active,
                "source": if active { "console" } else { "none" },
                "expires_at": if active { json!(EXPIRES_MS) } else { json!(null) },
            },
            "teams": [],
            "app_account_token": "6f1c2b9e-0000-4000-8000-000000000001",
        });
        if let Some(fallback) = fallback {
            body["fallback"] = fallback;
        }
        body
    }

    /// An account signed in at an earlier launch: tokens valid for a while.
    fn signed_in(base: &str) -> Account {
        let vault = MemoryVault::default();
        let account = Account::with(base, Box::new(vault)).unwrap();
        let far = mt_connect_core::session::system_now() + 3600;
        account
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);
        account
    }

    fn server_rt() -> tokio::runtime::Runtime {
        tokio::runtime::Runtime::new().unwrap()
    }

    fn start(
        rt: &tokio::runtime::Runtime,
        handler: impl Fn(&mt_connect_core::testutil::Req) -> Reply + Send + Sync + 'static,
    ) -> MockServer {
        rt.block_on(MockServer::start(handler))
    }

    #[test]
    fn me_maps_to_pro_and_the_fallback_in_seconds() {
        let parsed: mt_connect_core::Me =
            serde_json::from_value(me(true, Some(json!({ "cutoff": 1_767_225_600_000_i64 }))))
                .unwrap();
        let state = AccountState::from_me(&parsed);
        assert_eq!(state.email, "ops@plant.example");
        assert_eq!(
            state.entitlement.pro,
            Some(Pro {
                expires_at: Some(1_798_761_600),
                source: ProSource::Console
            })
        );
        assert_eq!(state.entitlement.fallback_cutoff, Some(1_767_225_600));
        assert_eq!(
            state.app_account_token.as_deref(),
            Some("6f1c2b9e-0000-4000-8000-000000000001")
        );

        // Today's server: no `fallback` field, inactive entitlement.
        let parsed: mt_connect_core::Me = serde_json::from_value(me(false, None)).unwrap();
        let state = AccountState::from_me(&parsed);
        assert_eq!(state.entitlement, AccountEntitlement::default());
    }

    #[test]
    fn refresh_saves_the_answer_for_the_next_launch() {
        let rt = server_rt();
        let server = start(&rt, |r| match r.path.as_str() {
            ME => json(200, me(true, Some(json!({ "cutoff": null })))),
            _ => json(404, json!({})),
        });
        let account = signed_in(&server.base);
        let Refresh::Fresh(state) = account.refresh() else {
            panic!("expected a fresh answer");
        };
        assert!(state.entitlement.pro.is_some());
        assert_eq!(state.entitlement.fallback_cutoff, None);
        // Saved for the next launch, but without a signed_entitlement (this
        // test server has no signing key) the saved copy grants nothing.
        let saved = account.saved().unwrap();
        assert_eq!(saved.email, state.email);
        assert_eq!(saved.entitlement, AccountEntitlement::default());
        let me_request = server.requests.lock()[0].clone();
        assert_eq!(me_request.authorization.as_deref(), Some("Bearer a1"));
    }

    #[test]
    fn an_unreachable_server_keeps_the_saved_state() {
        let rt = server_rt();
        let server = start(&rt, |_| json(200, me(true, None)));
        let account = signed_in(&server.base);
        assert!(matches!(account.refresh(), Refresh::Fresh(_)));
        let saved = account.saved();

        // Same vault, a dead server, then 5xx and garbage: no verdict.
        let vault = account.inner.vault_for_test();
        let offline = Account::with("http://127.0.0.1:1", Box::new(vault.clone())).unwrap();
        assert!(matches!(offline.refresh(), Refresh::Unreachable(_)));
        assert_eq!(offline.saved(), saved);
        for reply in [(500, "{\"error\":\"server_error\"}"), (200, "<html>")] {
            let broken = start(&rt, move |_| Reply(reply.0, reply.1.to_owned()));
            let account = Account::with(&broken.base, Box::new(vault.clone())).unwrap();
            assert!(
                matches!(account.refresh(), Refresh::Unreachable(_)),
                "{reply:?}"
            );
            assert_eq!(account.saved(), saved);
        }
    }

    #[test]
    fn a_definitive_inactive_answer_removes_pro() {
        let rt = server_rt();
        let server = start(&rt, |_| json(200, me(false, None)));
        let account = signed_in(&server.base);
        let Refresh::Fresh(state) = account.refresh() else {
            panic!("expected a fresh answer");
        };
        assert_eq!(state.entitlement.pro, None);
        assert_eq!(account.saved().unwrap().entitlement.pro, None);
    }

    #[test]
    fn a_revoked_session_signs_out_and_forgets_the_state() {
        let rt = server_rt();
        let server = start(&rt, |r| match r.path.as_str() {
            "/api/connect/token" => json(400, json!({ "error": "invalid_grant" })),
            _ => json(
                401,
                json!({ "error": "invalid_token", "message": "revoked" }),
            ),
        });
        let account = signed_in(&server.base);
        account.inner.store_state_for_test();
        assert!(account.saved().is_some());
        assert_eq!(account.refresh(), Refresh::SignedOut);
        assert_eq!(account.saved(), None);
    }

    #[test]
    fn signed_out_there_is_no_saved_account_and_no_request() {
        let rt = server_rt();
        let server = start(&rt, |_| json(200, me(true, None)));
        let account = Account::with(&server.base, Box::new(MemoryVault::default())).unwrap();
        assert_eq!(account.saved(), None);
        assert_eq!(account.refresh(), Refresh::SignedOut);
        assert!(server.requests.lock().is_empty());
    }

    #[test]
    fn sign_in_uses_the_tools_client_and_redirect() {
        let rt = server_rt();
        let server = start(&rt, |r| match r.path.as_str() {
            "/api/connect/token" => json(
                200,
                json!({ "access_token": "a1", "refresh_token": "r1", "expires_in": 900 }),
            ),
            ME => json(200, me(true, None)),
            _ => json(404, json!({})),
        });
        let account = Account::with(&server.base, Box::new(MemoryVault::default())).unwrap();
        let authorize = mt_connect_core::Url::parse(&account.begin_sign_in().unwrap()).unwrap();
        let query: std::collections::HashMap<_, _> = authorize.query_pairs().into_owned().collect();
        assert_eq!(authorize.path(), "/connect/authorize");
        assert_eq!(query["client_id"], "voltrus-tools");
        // The App Store build signs in on its own scheme, the direct
        // download (licence-key build) on the one it always had.
        let (redirect, other) = if cfg!(feature = "store") {
            (
                "voltrus-tools-mas://connect",
                "voltrus-voltrus-tools://connect",
            )
        } else {
            (
                "voltrus-voltrus-tools://connect",
                "voltrus-tools-mas://connect",
            )
        };
        assert_eq!(query["redirect_uri"], redirect);
        assert_eq!(query["code_challenge_method"], "S256");

        assert_eq!(
            account.complete_sign_in("voltrus-modbus-poll://connect?code=x&state=y"),
            Err(SignInError::Foreign)
        );
        // The other copy's redirect, even with this sign-in's state, is not
        // this copy's.
        assert!(!account.owns_callback(&format!("{other}?code=c1&state={}", query["state"])));
        let callback = format!("{redirect}?code=c1&state={}", query["state"]);
        assert!(account.owns_callback(&callback));
        let Ok(Refresh::Fresh(state)) = account.complete_sign_in(&callback) else {
            panic!("expected a signed-in account");
        };
        assert_eq!(state.email, "ops@plant.example");
        let token = server.requests.lock()[0].form();
        assert_eq!(token["client_id"], "voltrus-tools");
        assert_eq!(token["redirect_uri"], redirect);
        assert_eq!(token["code"], "c1");

        account.sign_out();
        assert_eq!(account.saved(), None);
        assert_eq!(server.count("POST", "/api/connect/revoke"), 1);
    }

    /// The browser fallback abandons the sheet's sign-in and starts a new
    /// one: a fresh PKCE state on this build's own redirect. The abandoned
    /// sheet's redirect, arriving late (from the sheet or as a deep link),
    /// is foreign and leaves the new sign-in waiting; the browser's redirect
    /// then completes it.
    #[test]
    fn a_restarted_sign_in_ignores_the_abandoned_ones_redirect() {
        let rt = server_rt();
        let server = start(&rt, |r| match r.path.as_str() {
            "/api/connect/token" => json(
                200,
                json!({ "access_token": "a1", "refresh_token": "r1", "expires_in": 900 }),
            ),
            ME => json(200, me(true, None)),
            _ => json(404, json!({})),
        });
        let account = Account::with(&server.base, Box::new(MemoryVault::default())).unwrap();
        let query = |url: &str| -> std::collections::HashMap<String, String> {
            mt_connect_core::Url::parse(url)
                .unwrap()
                .query_pairs()
                .into_owned()
                .collect()
        };
        let sheet = query(&account.begin_sign_in().unwrap());
        account.abandon_sign_in();
        let browser = query(&account.begin_sign_in().unwrap());
        assert_eq!(browser["redirect_uri"], REDIRECT_URI);
        assert_ne!(browser["state"], sheet["state"], "a fresh state");
        assert_ne!(browser["code_challenge"], sheet["code_challenge"]);

        let late = format!("{REDIRECT_URI}?code=old&state={}", sheet["state"]);
        assert!(
            account.owns_callback(&late),
            "the app's redirect, so it is tried"
        );
        assert_eq!(account.complete_sign_in(&late), Err(SignInError::Foreign));
        assert_eq!(server.count("POST", "/api/connect/token"), 0);

        let callback = format!("{REDIRECT_URI}?code=c1&state={}", browser["state"]);
        let Ok(Refresh::Fresh(state)) = account.complete_sign_in(&callback) else {
            panic!("the browser's redirect signs in");
        };
        assert_eq!(state.email, "ops@plant.example");
        assert_eq!(server.requests.lock()[0].form()["code"], "c1");
    }

    #[test]
    fn subscriptions_are_linked_and_refusals_explained() {
        let rt = server_rt();
        let server = start(&rt, |r| {
            let jws = r.json()["signed_transaction"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            match jws.as_str() {
                "ok" => json(
                    200,
                    json!({ "entitlement": { "active": true, "source": "app_store", "expires_at": EXPIRES_MS } }),
                ),
                "theirs" => json(
                    409,
                    json!({ "error": "already_linked", "message": "linked" }),
                ),
                _ => json(
                    400,
                    json!({ "error": "invalid_signed_transaction", "message": "bad" }),
                ),
            }
        });
        let account = signed_in(&server.base);
        assert_eq!(
            account.link_transactions(&["ok".to_owned()]),
            Linked {
                linked: 1,
                ..Linked::default()
            }
        );
        let report =
            account.link_transactions(&["bad".to_owned(), "theirs".to_owned(), "ok".to_owned()]);
        let refusal = report.refusal.unwrap();
        assert!(refusal.contains("another Voltrus account"), "{refusal}");
        assert_eq!(report.linked, 1);
        assert!(!report.unreachable);
        assert_eq!(server.count("POST", LINK), 4);
        let posted = server.requests.lock()[0].json();
        assert_eq!(posted["signed_transaction"], "ok");
    }
}

/// Two copies of Voltrus Tools on one Mac share the Keychain: one signing in
/// gives the other an account it never signed in to.
#[cfg(test)]
#[cfg(feature = "connect")]
mod shared_sign_in_tests {
    use std::sync::Arc;

    use mt_connect_core::ConnectError;
    use mt_connect_core::testutil::{MockServer, json};
    use mt_connect_core::vault::{MemoryVault, Vault};
    use serde_json::json;

    use super::*;
    use crate::StoreError;

    /// One Keychain, two apps.
    #[derive(Clone, Default)]
    struct Keychain(Arc<MemoryVault>);

    impl Vault for Keychain {
        fn get(&self, key: &str) -> Result<Option<String>, ConnectError> {
            self.0.get(key)
        }
        fn set(&self, key: &str, value: &str) -> Result<(), ConnectError> {
            self.0.set(key, value)
        }
        fn delete(&self, key: &str) -> Result<(), ConnectError> {
            self.0.delete(key)
        }
    }

    fn me() -> serde_json::Value {
        json!({
            "user": { "id": "u1", "email": "ops@plant.example", "email_verified": true },
            "client_id": "voltrus-tools",
            "entitlement": { "active": true, "source": "app_store", "expires_at": 1_798_761_600_000_i64 },
            "teams": [],
        })
    }

    fn console() -> (tokio::runtime::Runtime, MockServer) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start(|r| match r.path.as_str() {
            "/api/connect/me" => json(200, me()),
            "/api/connect/app-store/transactions" => json(
                200,
                json!({ "entitlement": { "active": true, "source": "app_store", "expires_at": 1_798_761_600_000_i64 } }),
            ),
            _ => json(404, json!({})),
        }));
        (rt, server)
    }

    #[cfg(feature = "store")]
    fn snapshot(transactions: &[&str]) -> crate::Snapshot {
        crate::Snapshot {
            transactions: transactions.iter().map(|t| (*t).to_owned()).collect(),
            ..crate::Snapshot::default()
        }
    }

    #[test]
    #[cfg(feature = "store")]
    fn an_account_gained_through_the_other_copy_links_the_snapshot() {
        let (_rt, server) = console();
        let keychain = Keychain::default();
        let store_copy = Account::with(&server.base, Box::new(keychain.clone())).unwrap();
        let direct_copy = Account::with(&server.base, Box::new(keychain)).unwrap();
        // Launched signed out.
        assert_eq!(store_copy.saved(), None);
        let asked = std::cell::Cell::new(false);
        let nothing_yet = store_copy.adopt_shared_sign_in(|| {
            asked.set(true);
            Ok(snapshot(&["jws-pro"]))
        });
        assert_eq!(nothing_yet, None);
        assert!(
            !asked.get(),
            "StoreKit is asked only once there is an account"
        );
        assert!(server.requests.lock().is_empty());

        // The direct download signs in while the App Store copy runs.
        let far = mt_connect_core::session::system_now() + 3600;
        direct_copy
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);
        direct_copy.inner.store_state_for_test();

        let adopted = store_copy
            .adopt_shared_sign_in(|| Ok(snapshot(&["jws-pro", "jws-ai"])))
            .expect("the shared sign-in is picked up");
        assert_eq!(adopted.state.email, "ops@plant.example");
        assert_eq!(adopted.linked.linked, 2);
        assert_eq!(adopted.linked.refusal, None);
        let Refresh::Fresh(state) = &adopted.refresh else {
            panic!("expected /me's answer, got {:?}", adopted.refresh);
        };
        assert!(state.entitlement.pro.is_some());
        let requests = server.requests.lock();
        let posted: Vec<_> = requests
            .iter()
            .filter(|r| r.path == "/api/connect/app-store/transactions")
            .map(|r| {
                assert_eq!(r.authorization.as_deref(), Some("Bearer a1"));
                r.json()["signed_transaction"].as_str().unwrap().to_owned()
            })
            .collect();
        assert_eq!(posted, ["jws-pro", "jws-ai"]);
        assert_eq!(requests.last().unwrap().path, "/api/connect/me");
    }

    /// StoreKit unavailable (or, in the direct download, no App Store at
    /// all): the account is still taken and asked.
    #[test]
    fn without_storekit_the_account_is_still_taken() {
        let (_rt, server) = console();
        let keychain = Keychain::default();
        let this_copy = Account::with(&server.base, Box::new(keychain.clone())).unwrap();
        assert_eq!(this_copy.saved(), None);
        let far = mt_connect_core::session::system_now() + 3600;
        Account::with(&server.base, Box::new(keychain))
            .unwrap()
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);

        let asked = std::cell::Cell::new(false);
        let adopted = this_copy
            .adopt_shared_sign_in(|| {
                asked.set(true);
                Err(StoreError::Failed("offline".to_owned()))
            })
            .unwrap();
        assert_eq!(asked.get(), cfg!(feature = "store"));
        assert_eq!(adopted.snapshot, None);
        assert_eq!(adopted.linked, Linked::default());
        assert!(matches!(adopted.refresh, Refresh::Fresh(_)));
        assert_eq!(
            server.count("POST", "/api/connect/app-store/transactions"),
            0
        );
        assert_eq!(server.count("GET", "/api/connect/me"), 1);
    }
}

/// Items C and D against a mock console: the fallback outlives the session,
/// and Restore Purchases re-attaches a subscription bought under another
/// account.
#[cfg(test)]
#[cfg(feature = "connect")]
mod restore_and_fallback_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use mt_connect_core::testutil::{MockServer, json};
    use mt_connect_core::vault::{MemoryVault, Vault as _};
    use serde_json::json;

    use super::*;
    use crate::signed::testkey::{public, sign};

    const CUTOFF_MS: i64 = 1_767_225_600_000;

    fn token(sub: &str, active: bool, cutoff: Option<i64>) -> String {
        sign(
            &json!({ "v": 1, "sub": sub, "active": active, "expires_at": null,
                      "fallback_cutoff": cutoff, "iat": 1_764_806_400_000_i64,
                      "until": 1_768_694_400_000_i64 }),
        )
    }

    fn me(sub: &str, cutoff: Option<i64>) -> serde_json::Value {
        json!({
            "user": { "id": sub, "email": "ops@plant.example", "email_verified": true },
            "entitlement": { "active": false, "source": "none", "expires_at": null },
            "teams": [],
            "fallback": { "cutoff": cutoff },
            "signed_entitlement": token(sub, false, cutoff),
        })
    }

    fn signed_in(base: &str, vault: MemoryVault) -> Account {
        let account = Account::with_key(base, Box::new(vault), public()).unwrap();
        let far = mt_connect_core::session::system_now() + 3600;
        account
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);
        account
    }

    #[test]
    fn the_fallback_outlives_a_session_the_server_ended() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let revoked = Arc::new(AtomicBool::new(false));
        let flag = revoked.clone();
        let server = rt.block_on(MockServer::start(move |r| {
            if flag.load(Ordering::SeqCst) {
                return match r.path.as_str() {
                    "/api/connect/token" => json(400, json!({ "error": "invalid_grant" })),
                    _ => json(401, json!({ "error": "invalid_token" })),
                };
            }
            json(200, me("u1", Some(CUTOFF_MS)))
        }));
        let vault = MemoryVault::default();
        let account = signed_in(&server.base, vault);
        assert!(matches!(account.refresh(), Refresh::Fresh(_)));
        assert_eq!(account.kept_fallback(), Some(CUTOFF_MS / 1000));
        // Saved and trusted through its signature: the fallback, no Pro.
        let saved = account.saved().unwrap();
        assert_eq!(saved.entitlement.fallback_cutoff, Some(CUTOFF_MS / 1000));
        assert_eq!(saved.entitlement.pro, None);

        // A year offline, then the refresh token is refused: signed out, the
        // saved state is gone, the fallback isn't.
        revoked.store(true, Ordering::SeqCst);
        assert_eq!(account.refresh(), Refresh::SignedOut);
        assert_eq!(account.saved(), None);
        assert_eq!(account.kept_fallback(), Some(CUTOFF_MS / 1000));
        assert_eq!(
            AccountEntitlement::default()
                .keep_fallback(account.kept_fallback())
                .fallback_cutoff,
            Some(CUTOFF_MS / 1000)
        );
        // Signing out keeps it too.
        account.sign_out();
        assert_eq!(account.kept_fallback(), Some(CUTOFF_MS / 1000));
    }

    #[test]
    fn a_kept_fallback_follows_its_own_account_only() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let answer = Arc::new(std::sync::Mutex::new(me("u1", Some(CUTOFF_MS))));
        let shared = answer.clone();
        let server = rt.block_on(MockServer::start(move |_| {
            json(200, shared.lock().unwrap().clone())
        }));
        let account = signed_in(&server.base, MemoryVault::default());
        account.refresh();
        assert_eq!(account.kept_fallback(), Some(CUTOFF_MS / 1000));
        // Another account without a fallback signs in here: kept.
        *answer.lock().unwrap() = me("u2", None);
        account.refresh();
        assert_eq!(account.kept_fallback(), Some(CUTOFF_MS / 1000));
        // The same account, now without one (refunded): dropped.
        *answer.lock().unwrap() = me("u1", None);
        account.refresh();
        assert_eq!(account.kept_fallback(), None);
    }

    #[test]
    fn a_forged_kept_fallback_is_ignored() {
        let vault = MemoryVault::default();
        let account = Account::with_key("http://127.0.0.1:1", Box::new(vault), public()).unwrap();
        account
            .inner
            .vault_for_test()
            .set(FALLBACK_ITEM, "eyJ2IjoxfQ.AAAA")
            .unwrap();
        assert_eq!(account.kept_fallback(), None);
        // The real console key doesn't accept the test key's token either.
        let real = Account::open_for_test(&account);
        real.inner
            .vault_for_test()
            .set(FALLBACK_ITEM, &token("u1", false, Some(CUTOFF_MS)))
            .unwrap();
        assert_eq!(real.kept_fallback(), None);
    }

    /// Restore Purchases while signed in to account B, the subscription
    /// bought under account A: the app posts the original transaction to B,
    /// which the console re-attaches. A second move within a day is refused
    /// and explained.
    #[test]
    fn restore_posts_the_transactions_for_the_signed_in_account() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let moved = Arc::new(AtomicBool::new(false));
        let flag = moved.clone();
        let server = rt.block_on(MockServer::start(move |r| {
            assert_eq!(r.authorization.as_deref(), Some("Bearer a1"));
            if flag.swap(true, Ordering::SeqCst) {
                json(409, json!({ "error": "moved_recently", "message": "moved" }))
            } else {
                json(200, json!({
                    "entitlement": { "active": true, "source": "app_store", "expires_at": 1_798_761_600_000_i64 },
                    "linked": { "original_transaction_id": "2000000123", "product_id": crate::PRO_YEARLY,
                                "environment": "Production", "expires_at": 1_798_761_600_000_i64, "auto_renew": true }
                }))
            }
        }));
        let account = signed_in(&server.base, MemoryVault::default());
        let first = account.link_transactions(&["jws-of-the-subscription".to_owned()]);
        assert_eq!(first.linked, 1);
        assert_eq!(first.refusal, None);
        let body = server.requests.lock()[0].json();
        assert_eq!(
            body,
            json!({ "signed_transaction": "jws-of-the-subscription" })
        );
        assert_eq!(
            server.requests.lock()[0].path,
            "/api/connect/app-store/transactions"
        );

        let again = account.link_transactions(&["jws-of-the-subscription".to_owned()]);
        assert_eq!(again.linked, 0);
        assert!(again.refusal.unwrap().contains("24 hours"));
    }

    #[test]
    fn an_unreachable_console_is_reported_not_refused() {
        let account = Account::with_key(
            "http://127.0.0.1:1",
            Box::new(MemoryVault::default()),
            public(),
        )
        .unwrap();
        let far = mt_connect_core::session::system_now() + 3600;
        account
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);
        let report = account.link_transactions(&["jws".to_owned()]);
        assert!(report.unreachable);
        assert_eq!(report.linked, 0);
        assert_eq!(report.refusal, None);
    }
}

#[cfg(test)]
#[cfg(feature = "connect")]
mod trust_tests {
    use super::*;
    use crate::signed::testkey::{public, sign};
    use serde_json::json;

    const EXPIRES_MS: i64 = 1_798_761_600_000;
    const UNTIL_MS: i64 = 1_768_694_400_000;

    fn token(active: bool, cutoff: Option<i64>) -> String {
        sign(
            &json!({ "v": 1, "sub": "u1", "active": active, "expires_at": EXPIRES_MS,
                      "fallback_cutoff": cutoff, "iat": UNTIL_MS - 45 * 86_400_000, "until": UNTIL_MS }),
        )
    }

    fn forged_pro() -> AccountEntitlement {
        AccountEntitlement {
            pro: Some(Pro {
                expires_at: None,
                source: ProSource::AppStore,
            }),
            fallback_cutoff: Some(4_102_444_800),
            lease_until: None,
        }
    }

    #[test]
    fn a_saved_state_without_a_valid_token_grants_nothing() {
        let unsigned = AccountState {
            email: "a@b.co".into(),
            entitlement: forged_pro(),
            ..Default::default()
        };
        assert_eq!(
            unsigned.clone().trusted_with(&public()).entitlement,
            AccountEntitlement::default()
        );
        let garbage = AccountState {
            signed: Some("x.y".into()),
            ..unsigned
        };
        assert_eq!(
            garbage.trusted_with(&public()).entitlement,
            AccountEntitlement::default()
        );
    }

    #[test]
    fn the_entitlement_comes_from_the_token_not_the_file() {
        // The file claims never-expiring Pro and a far fallback; the token says otherwise.
        let saved = AccountState {
            entitlement: forged_pro(),
            signed: Some(token(true, None)),
            ..Default::default()
        };
        let got = saved.trusted_with(&public()).entitlement;
        assert_eq!(
            got,
            AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(EXPIRES_MS / 1000),
                    source: ProSource::AppStore
                }),
                fallback_cutoff: None,
                lease_until: Some(UNTIL_MS / 1000),
            }
        );
        let lapsed = AccountState {
            signed: Some(token(false, Some(1_767_225_600_000))),
            ..Default::default()
        };
        let got = lapsed.trusted_with(&public()).entitlement;
        assert_eq!(got.pro, None);
        assert_eq!(got.fallback_cutoff, Some(1_767_225_600));
    }
}

/// Synced connections through the account, against a mock console.
#[cfg(test)]
#[cfg(feature = "connect")]
mod sync_tests {
    use std::sync::{Arc, Mutex};

    use mt_connect_core::testutil::{MockServer, Req, json};
    use mt_connect_core::vault::MemoryVault;
    use serde_json::{Value, json};

    use super::*;
    use crate::cloud::{Link, LocalProfile, Op, SyncError, SyncRequest};
    use crate::{Entitlements, Pro, ProSource};

    const NOW: i64 = 1_780_000_000;

    /// Server rows, with the console's version rules.
    #[derive(Default)]
    struct Rows {
        rows: Vec<Value>,
        seq: i64,
    }

    impl Rows {
        fn put(&mut self, id: &str, name: &str, team: Option<&str>, data: Value, version: i64) {
            self.seq += 1;
            self.rows.retain(|r| r["id"] != id);
            self.rows.push(
                json!({ "id": id, "app": CLIENT_ID, "name": name, "team_id": team,
                "owner_id": "u2", "data": data, "version": version, "seq": self.seq,
                "deleted": false, "can_edit": team.is_none() }),
            );
        }
        fn tombstone(&mut self, id: &str) {
            self.seq += 1;
            let version = self
                .rows
                .iter()
                .find(|r| r["id"] == id)
                .and_then(|r| r["version"].as_i64())
                .unwrap_or(0)
                + 1;
            self.rows.retain(|r| r["id"] != id);
            self.rows
                .push(json!({ "id": id, "app": CLIENT_ID, "deleted": true,
                "version": version, "seq": self.seq }));
        }
    }

    fn handle(rows: &Mutex<Rows>, r: &Req) -> mt_connect_core::testutil::Reply {
        let mut f = rows.lock().unwrap();
        let (path, query) = r.path.split_once('?').unwrap_or((r.path.as_str(), ""));
        match (r.method.as_str(), path) {
            ("GET", "/api/connect/profiles") => {
                assert!(query.contains("app=voltrus-tools"), "{query}");
                let since = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("since="))
                    .and_then(|s| s.parse::<i64>().ok());
                let items: Vec<&Value> = f
                    .rows
                    .iter()
                    .filter(|row| match since {
                        Some(s) => row["seq"].as_i64().unwrap_or(0) > s,
                        None => row["deleted"] != true,
                    })
                    .collect();
                json(200, json!({ "items": items, "cursor": f.seq }))
            }
            ("PUT", p) => {
                let id = p.rsplit('/').next().unwrap_or_default().to_owned();
                let body = r.json();
                let base = body["base_version"].as_i64().unwrap_or(0);
                let existing = f.rows.iter().find(|row| row["id"] == id.as_str()).cloned();
                match existing {
                    Some(row) if row["version"].as_i64() != Some(base) => json(
                        409,
                        json!({ "error": "version_conflict", "message": "stale", "current": row }),
                    ),
                    other => {
                        let version =
                            other.map_or(1, |row| row["version"].as_i64().unwrap_or(0) + 1);
                        f.put(
                            &id,
                            body["name"].as_str().unwrap_or_default(),
                            body["team_id"].as_str(),
                            body["data"].clone(),
                            version,
                        );
                        let row = f.rows.iter().find(|row| row["id"] == id.as_str()).cloned();
                        json(200, row.unwrap_or_default())
                    }
                }
            }
            ("DELETE", p) => {
                let id = p.rsplit('/').next().unwrap_or_default().to_owned();
                f.tombstone(&id);
                json(200, json!({ "id": id, "deleted": true }))
            }
            _ => json(404, json!({ "error": "not_found", "message": "route" })),
        }
    }

    fn setup() -> (
        tokio::runtime::Runtime,
        MockServer,
        Arc<Mutex<Rows>>,
        Account,
    ) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let rows = Arc::new(Mutex::new(Rows::default()));
        let shared = rows.clone();
        let server = rt.block_on(MockServer::start(move |r| handle(&shared, r)));
        let account = Account::with(&server.base, Box::new(MemoryVault::default())).unwrap();
        let far = mt_connect_core::session::system_now() + 3600;
        account
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);
        (rt, server, rows, account)
    }

    fn subscribed() -> Entitlements {
        Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(NOW + 86_400),
                    source: ProSource::Console,
                }),
                ..AccountEntitlement::default()
            },
            ..Entitlements::default()
        }
    }

    fn local(key: &str, data: Value, link: Option<(&str, i64)>, dirty: bool) -> LocalProfile {
        LocalProfile {
            key: key.into(),
            name: key.into(),
            data,
            team_id: None,
            link: link.map(|(id, version)| Link {
                id: id.into(),
                version,
            }),
            dirty,
        }
    }

    #[test]
    fn without_cloud_services_nothing_reaches_the_server() {
        let (_rt, server, _rows, account) = setup();
        let lapsed = Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(NOW - 30 * 86_400),
                    source: ProSource::Console,
                }),
                ..AccountEntitlement::default()
            },
            ..Entitlements::default()
        };
        let cases = [
            ("Community", Entitlements::default()),
            (
                "trial",
                Entitlements {
                    trial_started: Some(NOW - 86_400),
                    ..Entitlements::default()
                },
            ),
            (
                "old unlock",
                Entitlements {
                    unlocked: true,
                    ..Entitlements::default()
                },
            ),
            (
                "fallback licence",
                Entitlements {
                    account: AccountEntitlement {
                        fallback_cutoff: Some(NOW),
                        ..AccountEntitlement::default()
                    },
                    ..Entitlements::default()
                },
            ),
            ("lapsed subscription", lapsed),
        ];
        for (name, entitlements) in cases {
            let request = SyncRequest {
                locals: vec![local("PLC", json!({}), None, true)],
                deleted: vec!["11111111-1111-4111-8111-111111111111".into()],
                cursor: None,
                full: true,
            };
            assert_eq!(
                account.sync_profiles(&entitlements, NOW, request),
                Err(SyncError::NotEntitled),
                "{name}"
            );
        }
        assert!(server.requests.lock().is_empty(), "no request at all");
    }

    #[test]
    fn a_subscriber_uploads_downloads_and_conflicts() {
        let (_rt, server, rows, account) = setup();
        let team = "22222222-2222-4222-8222-222222222222";
        let stale = "33333333-3333-4333-8333-333333333333";
        {
            let mut rows = rows.lock().unwrap();
            rows.put(team, "Line 3 PLC", Some("t1"), json!({ "v": 1 }), 1);
            rows.put(stale, "Boiler", None, json!({ "v": "theirs" }), 4);
        }
        let request = SyncRequest {
            locals: vec![
                local("1", json!({ "v": "new" }), None, true),
                local("2", json!({ "v": "mine" }), Some((stale, 3)), true),
            ],
            deleted: vec![],
            cursor: None,
            full: true,
        };
        let result = account.sync_profiles(&subscribed(), NOW, request).unwrap();
        let Op::Saved { key, profile } = &result.ops[0] else {
            panic!("{:?}", result.ops)
        };
        assert_eq!((key.as_str(), profile.version), ("1", 1));
        let uploaded = profile.id.clone();
        assert!(
            matches!(&result.ops[1], Op::Conflict { key, server: Some(server) } if key == "2" && server.version == 4)
        );
        assert!(
            matches!(&result.ops[2], Op::Added { profile } if profile.id == team && !profile.can_edit && profile.team_id.as_deref() == Some("t1"))
        );
        let listed = result.listed.unwrap();
        assert!(listed.contains(&team.to_owned()) && listed.contains(&stale.to_owned()));
        let put = server
            .requests
            .lock()
            .iter()
            .find(|r| r.method == "PUT")
            .cloned()
            .unwrap();
        assert_eq!(put.json()["app"], CLIENT_ID);

        // A tombstone deletes the untouched copy on the next pass.
        let cursor = result.cursor;
        rows.lock().unwrap().tombstone(team);
        let request = SyncRequest {
            locals: vec![
                local("1", json!({ "v": "new" }), Some((&uploaded, 1)), false),
                local("3", json!({ "v": 1 }), Some((team, 1)), false),
            ],
            deleted: vec![],
            cursor,
            full: false,
        };
        let result = account.sync_profiles(&subscribed(), NOW, request).unwrap();
        assert_eq!(result.ops, vec![Op::Removed { key: "3".into() }]);
        assert_eq!(result.listed, None);
    }
}

#[cfg(test)]
#[cfg(feature = "connect")]
mod remote_tests {
    use mt_connect_core::testutil::{MockServer, Reply, Req, json};
    use mt_connect_core::vault::MemoryVault;
    use serde_json::json;

    use super::*;
    use crate::remote::RemoteError;
    use crate::{Entitlements, Pro, ProSource};

    const NOW: i64 = 1_780_000_000;
    const SITE: &str = "8d6f0c1e-1111-4111-8111-111111111111";

    fn console(r: &Req) -> Reply {
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", "/api/connect/remote/sites") => json(
                200,
                json!({ "items": [
                    { "id": SITE, "name": "Plant A gateway", "team_id": null,
                      "login_server": "https://hs.plant-a.example.com",
                      "subnets": ["192.168.10.0/24"], "version": 1, "can_edit": true },
                    { "id": "team-site", "name": "Line 3", "team_id": "t1",
                      "login_server": "https://hs.line3.example.com", "dashboard_url": "https://remote.line3.example.com",
                      "subnets": [], "version": 2, "can_edit": false },
                ]}),
            ),
            ("GET", p) if p == format!("/api/connect/remote/sites/{SITE}/join") => json(
                200,
                json!({
                    "site_id": SITE, "name": "Plant A gateway",
                    "login_server": "https://hs.plant-a.example.com", "dashboard_url": null,
                    "subnets": ["192.168.10.0/24"], "needs_enrolment_key": true,
                    "tailscale_command": "tailscale up --login-server=https://hs.plant-a.example.com --authkey=<ENROLMENT_KEY> --accept-routes",
                    "args": ["tailscale", "up", "--login-server=https://hs.plant-a.example.com", "--authkey=<ENROLMENT_KEY>", "--accept-routes"],
                    "steps": ["Install the Tailscale client on this computer."],
                    "limits": ["Voltrus cannot issue this key."]
                }),
            ),
            _ => json(
                404,
                json!({ "error": "not_found", "message": "Site not found" }),
            ),
        }
    }

    fn setup(handler: fn(&Req) -> Reply) -> (tokio::runtime::Runtime, MockServer, Account) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start(handler));
        let account = Account::with(&server.base, Box::new(MemoryVault::default())).unwrap();
        let far = mt_connect_core::session::system_now() + 3600;
        account
            .inner
            .session_for_test()
            .seed_tokens_for_test("a1", "r1", far);
        (rt, server, account)
    }

    fn subscribed() -> Entitlements {
        Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(NOW + 86_400),
                    source: ProSource::Console,
                }),
                ..AccountEntitlement::default()
            },
            ..Entitlements::default()
        }
    }

    #[test]
    fn a_subscriber_lists_sites_and_gets_the_join_steps() {
        let (_rt, server, account) = setup(console);
        let sites = account.remote_sites(&subscribed(), NOW).unwrap();
        assert_eq!(sites.len(), 2);
        assert_eq!(sites[1].team_id.as_deref(), Some("t1"));
        let join = account.remote_join(&subscribed(), NOW, SITE).unwrap();
        assert!(join.needs_enrolment_key);
        assert_eq!(join.args[3], "--authkey=<ENROLMENT_KEY>");
        assert_eq!(
            account.remote_join(&subscribed(), NOW, "11111111-0000-4000-8000-000000000000"),
            Err(RemoteError::NotFound)
        );
        let requests = server.requests.lock();
        assert!(
            requests
                .iter()
                .all(|r| r.authorization.as_deref() == Some("Bearer a1"))
        );
    }

    #[test]
    fn without_cloud_services_nothing_reaches_the_server() {
        let (_rt, server, account) = setup(console);
        let cases = [
            ("Community", Entitlements::default()),
            (
                "trial",
                Entitlements {
                    trial_started: Some(NOW - 86_400),
                    ..Entitlements::default()
                },
            ),
            (
                "fallback licence",
                Entitlements {
                    account: AccountEntitlement {
                        fallback_cutoff: Some(NOW),
                        ..AccountEntitlement::default()
                    },
                    ..Entitlements::default()
                },
            ),
            (
                "lapsed subscription",
                Entitlements {
                    account: AccountEntitlement {
                        pro: Some(Pro {
                            expires_at: Some(NOW - 30 * 86_400),
                            source: ProSource::Console,
                        }),
                        ..AccountEntitlement::default()
                    },
                    ..Entitlements::default()
                },
            ),
        ];
        for (name, entitlements) in cases {
            assert_eq!(
                account.remote_sites(&entitlements, NOW),
                Err(RemoteError::NotEntitled),
                "{name}"
            );
            assert_eq!(
                account.remote_join(&entitlements, NOW, SITE),
                Err(RemoteError::NotEntitled),
                "{name}"
            );
        }
        // A path the console would not have made is never sent.
        assert_eq!(
            account.remote_join(&subscribed(), NOW, "../me"),
            Err(RemoteError::NotFound)
        );
        assert!(server.requests.lock().is_empty(), "no request at all");
    }

    #[test]
    fn the_console_refusing_is_not_entitled() {
        let (_rt, _server, account) = setup(|_| {
            json(
                402,
                json!({ "error": { "code": "entitlement_required", "message": "Subscribe" } }),
            )
        });
        assert_eq!(
            account.remote_sites(&subscribed(), NOW),
            Err(RemoteError::NotEntitled)
        );
    }
}
