//! Sign in with Voltrus, and Voltrus Tools Pro from the account.
//!
//! Pro is the Voltrus Connect entitlement of the user's Voltrus account: one
//! subscription unlocks Voltrus Tools and the Connect services. The app signs
//! in with OAuth code + PKCE (client `voltrus-tools`, redirect
//! `voltrus-voltrus-tools://connect`; `ASWebAuthenticationSession` on macOS,
//! the system browser and the deep link elsewhere) and reads
//! `GET /api/connect/me`: `entitlement` and `fallback.cutoff`.
//!
//! The rules, as for licence keys ([`crate::license`]):
//!
//! - The tokens and the last `/me` answer ([`AccountState`]) live in a
//!   [`Vault`]: the Keychain on macOS, files in `account/` beside
//!   `licence.json` elsewhere (a Windows Credential Manager vault can take
//!   its place later). So a subscriber is Pro at launch, offline included.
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
/// The URL scheme of the sign-in redirect, `voltrus-voltrus-tools`.
pub const CALLBACK_SCHEME: &str = "voltrus-voltrus-tools";
/// The sign-in redirect registered for [`CLIENT_ID`].
pub const REDIRECT_URI: &str = "voltrus-voltrus-tools://connect";
/// The Keychain service of the sign-in's items on macOS.
#[cfg_attr(not(all(feature = "connect", target_os = "macos")), allow(dead_code))]
const SERVICE: &str = "com.joyodigitama.voltrus-tools.connect";
/// The vault item holding the last [`AccountState`].
#[cfg_attr(not(feature = "connect"), allow(dead_code))]
const STATE_ITEM: &str = "account";

/// The `pro` section of `store.json`: where to sign in, where to subscribe,
/// and the prices shown in the direct download.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProConfig {
    #[serde(default = "default_api_base")]
    pub api_base: String,
    /// The pricing page "Subscribe" opens in licence-key builds.
    pub subscribe_url: String,
    /// Display prices, e.g. `$12/month` and `$99/year`.
    #[serde(default)]
    pub monthly: Option<String>,
    #[serde(default)]
    pub yearly: Option<String>,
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
            subscribe_url: "https://voltrus.id/voltrus-tools/#pricing".to_owned(),
            monthly: None,
            yearly: None,
        })
    }

    fn parse(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str::<StoreJson>(json).map(|store| store.pro)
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
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("voltrus-account")
            .enable_all()
            .build()
            .ok()?;
        let inner = client::Client::new(api_base, vault)?;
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

    /// App Store builds: link each signed subscription transaction to the
    /// account. Returns the first refusal worth telling the user (another
    /// account owns the subscription, ...); failures to reach the server are
    /// silent, the next launch posts again.
    pub fn link_transactions(&self, signed: &[String]) -> Option<String> {
        #[cfg(feature = "connect")]
        {
            self.runtime.block_on(self.inner.link_transactions(signed))
        }
        #[cfg(not(feature = "connect"))]
        {
            let _ = signed;
            None
        }
    }

    /// Sign out here and, best effort, revoke the grant on the server.
    pub fn sign_out(&self) {
        #[cfg(feature = "connect")]
        self.runtime.block_on(self.inner.sign_out());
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

    use super::{AccountState, CLIENT_ID, REDIRECT_URI, Refresh, STATE_ITEM, SignInError};

    /// The Keychain on macOS; files in `data_dir/account` elsewhere.
    pub fn platform_vault(data_dir: PathBuf) -> Box<dyn Vault> {
        #[cfg(target_os = "macos")]
        {
            let _ = data_dir;
            Box::new(mt_connect_core::vault::KeychainVault::new(super::SERVICE))
        }
        #[cfg(not(target_os = "macos"))]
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
    }

    impl Client {
        pub fn new(api_base: &str, vault: Box<dyn Vault>) -> Option<Self> {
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
            Some(Self { session, vault })
        }

        /// The saved state, trusted only as far as its signature goes.
        fn load_state(&self) -> Option<AccountState> {
            self.vault
                .get(STATE_ITEM)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<AccountState>(&raw).ok())
                .map(AccountState::trusted)
        }

        fn store_state(&self, state: &AccountState) {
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

        pub async fn link_transactions(&self, signed: &[String]) -> Option<String> {
            #[derive(Deserialize)]
            struct Refusal {
                #[serde(default)]
                error: Option<String>,
            }
            let mut refusal = None;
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
                        eprintln!("account: linking a subscription: {e}");
                        continue;
                    }
                };
                if res.ok() {
                    continue;
                }
                let code = serde_json::from_str::<Refusal>(&res.body)
                    .ok()
                    .and_then(|r| r.error);
                let message = match code.as_deref() {
                    Some("already_linked") => Some(
                        "This App Store subscription belongs to another Voltrus account. Sign in \
                         with that account to use it."
                            .to_owned(),
                    ),
                    Some("account_mismatch") => Some(
                        "This App Store subscription was bought for another Voltrus account. Sign \
                         in with that account to use it."
                            .to_owned(),
                    ),
                    _ => {
                        eprintln!("account: linking a subscription: {}", res.error());
                        None
                    }
                };
                if refusal.is_none() {
                    refusal = message;
                }
            }
            refusal
        }

        pub async fn sign_out(&self) {
            if let Err(e) = self.session.sign_out().await {
                eprintln!("account: {e}");
            }
            self.forget_state();
        }
    }

    #[cfg(test)]
    impl Client {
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
        assert_eq!(
            config.subscribe_url,
            "https://voltrus.id/voltrus-tools/#pricing"
        );
        assert!(config.monthly.is_some() && config.yearly.is_some());
        assert_eq!(
            ProConfig::parse(include_str!("../store.json")).ok(),
            Some(config)
        );
    }

    #[test]
    fn the_redirect_follows_the_connect_convention() {
        assert_eq!(REDIRECT_URI, format!("{CALLBACK_SCHEME}://connect"));
        assert_eq!(CALLBACK_SCHEME, format!("voltrus-{CLIENT_ID}"));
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
        assert_eq!(query["redirect_uri"], "voltrus-voltrus-tools://connect");
        assert_eq!(query["code_challenge_method"], "S256");

        assert_eq!(
            account.complete_sign_in("voltrus-modbus-poll://connect?code=x&state=y"),
            Err(SignInError::Foreign)
        );
        let callback = format!(
            "voltrus-voltrus-tools://connect?code=c1&state={}",
            query["state"]
        );
        assert!(account.owns_callback(&callback));
        let Ok(Refresh::Fresh(state)) = account.complete_sign_in(&callback) else {
            panic!("expected a signed-in account");
        };
        assert_eq!(state.email, "ops@plant.example");
        let token = server.requests.lock()[0].form();
        assert_eq!(token["client_id"], "voltrus-tools");
        assert_eq!(token["redirect_uri"], "voltrus-voltrus-tools://connect");
        assert_eq!(token["code"], "c1");

        account.sign_out();
        assert_eq!(account.saved(), None);
        assert_eq!(server.count("POST", "/api/connect/revoke"), 1);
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
        assert_eq!(account.link_transactions(&["ok".to_owned()]), None);
        let refusal = account
            .link_transactions(&["bad".to_owned(), "theirs".to_owned(), "ok".to_owned()])
            .unwrap();
        assert!(refusal.contains("another Voltrus account"), "{refusal}");
        assert_eq!(server.count("POST", LINK), 4);
        let posted = server.requests.lock()[0].json();
        assert_eq!(posted["signed_transaction"], "ok");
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
