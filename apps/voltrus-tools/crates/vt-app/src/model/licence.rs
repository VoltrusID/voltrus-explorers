//! The licence inside the app: the gate in front of the engine, the Pro and
//! About sheets, and the StoreKit, Voltrus account and licence-key calls
//! behind them.
//!
//! Source builds are [`Licence::Unrestricted`] and never ask anything. Sold
//! builds start from the cached licence and the saved Voltrus account (so a
//! subscriber or buyer is unlocked at once, also offline), then ask the
//! account (`/me`) at launch and every 24 hours. Store builds also ask
//! StoreKit, follow its updates and link subscriptions to the account.
//! Licence-key builds start the trial on this Mac when the user asks, and
//! still honour a saved legacy key, validated once per launch. Once the
//! licence stops allowing work (trial not started or over, Pro lapsed),
//! [`GatedEngine`] lets only commands that stop sessions through: whatever
//! path tries to connect, simulate or write is refused and the Pro sheet
//! opens.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, KeyBinding, SharedString, Subscription, Window,
    actions,
};
use vt_app_core::{Appearance, ConnectionId, store};
use vt_engine::EngineHandle;
use vt_protocol::{Command as EngineCommand, Protocol, Role, SessionId};
use vt_store::account::{
    Account, AccountState, Linked, ProConfig, Refresh, SignInError, WebOutcome,
};
use vt_store::license::{ActivateError, Keys, LicenseConfig};
use vt_store::pricing::Plans;
use vt_store::{
    AccountEntitlement, Cache, Entitlements, Feature, Licence, Outcome, PRO_MONTHLY, PRO_YEARLY,
    Prices, Pro, ProSource, Snapshot, StoreError, TRIAL_PRODUCT, app_store,
};
use vt_ui::text_input::{InputEvent, TextInput};

use super::sign_in::{BROWSER_OFFER_AFTER, SHEET_SLOW, SignInAccount, SystemSession, WebSession};
use super::{AppModel, ToastAction};

actions!(
    licence,
    [
        /// The sheet's main button: start the trial, unlock, or close.
        LicenceConfirm,
        LicenceDismiss,
        /// The Pro sheet's Monthly card (←).
        LicenceMonthly,
        /// The Pro sheet's Yearly card (→).
        LicenceYearly,
        ShowAbout,
        ShowUnlock,
    ]
);

/// Key context of the unlock and About sheets.
pub const LICENCE: &str = "Licence";

pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("enter", LicenceConfirm, Some(LICENCE)),
        KeyBinding::new("escape", LicenceDismiss, Some(LICENCE)),
        KeyBinding::new("left", LicenceMonthly, Some(LICENCE)),
        KeyBinding::new("right", LicenceYearly, Some(LICENCE)),
    ]
}

// ── The gate ─────────────────────────────────────────────────────────────

/// Community's free clients: Modbus (TCP and RTU), MQTT, OPC UA and the
/// historian (within its limits: [`super::historian::read_limit`]). Every
/// simulator and every other protocol is Pro.
pub fn is_free(protocol: Protocol, role: Role) -> bool {
    role == Role::Client
        && matches!(
            protocol,
            Protocol::Modbus | Protocol::Mqtt | Protocol::Opcua | Protocol::Historian
        )
}

/// What a session of `protocol` in `role` needs.
pub fn feature_of(protocol: Protocol, role: Role) -> Feature {
    match role {
        _ if is_free(protocol, role) => Feature::FreeClient,
        Role::Client => Feature::ProClient,
        Role::Simulator => Feature::Simulator,
    }
}

/// What a refused action wanted, for the upsell sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upsell {
    /// A client or simulator of a Pro protocol (or any simulator).
    Protocol(Protocol, Role),
    /// "Start demo plant" or a protocol's demo.
    Demo,
    /// A historian beyond Community's limits.
    Historian(super::historian::HistorianLimit),
    /// Adding a map from the register library.
    RegisterLibrary,
    /// The network scan.
    NetworkScan,
    /// Comparing a drawing's I/O list with a PLC.
    DrawingDrift,
    /// Another Pro action.
    Pro,
}

/// The session a command acts on; `None` for the engine-wide ones. No
/// wildcard: a new command doesn't compile here until the gate knows it.
fn session_of(command: &EngineCommand) -> Option<SessionId> {
    match command {
        EngineCommand::Shutdown => None,
        EngineCommand::Open { session, .. }
        | EngineCommand::Close { session }
        | EngineCommand::Write { session, .. }
        | EngineCommand::Lock { session, .. }
        | EngineCommand::Mute { session, .. }
        | EngineCommand::Publish { session, .. }
        | EngineCommand::Relinquish { session, .. }
        | EngineCommand::DiscoverBacnet { session, .. }
        | EngineCommand::Dnp3 { session, .. }
        | EngineCommand::DiscoverEnip { session, .. }
        | EngineCommand::CipRequest { session, .. }
        | EngineCommand::SerialSend { session, .. }
        | EngineCommand::SerialLog { session, .. }
        | EngineCommand::ListSerialPorts { session }
        | EngineCommand::ReadS7Plc { session }
        | EngineCommand::Nats { session, .. }
        | EngineCommand::ScanBle { session, .. }
        | EngineCommand::Ble { session, .. }
        | EngineCommand::Opcua { session, .. }
        | EngineCommand::Can { session, .. }
        | EngineCommand::Cfx { session, .. }
        | EngineCommand::ListCanAdapters { session }
        | EngineCommand::ScanNetwork { session, .. }
        | EngineCommand::OpcuaInventory { session, .. }
        | EngineCommand::Historian { session, .. } => Some(*session),
    }
}

/// What the licence lets reach the engine, shared by the model and its
/// [`GatedEngine`].
///
/// With Pro (or the trial, the fallback, the old unlock, a source build)
/// everything passes. In Community only the free clients do: opening a
/// Modbus, MQTT or OPC UA client, and every later command of a session
/// opened that way. Stopping, shutting down and the editors' local lookups
/// (serial ports, CAN adapters, an OPC UA server's endpoints) always pass.
#[derive(Debug, Default)]
pub struct Gate {
    pro: Cell<bool>,
    /// Sessions of free clients, open or opening: they keep running when
    /// the trial ends.
    free: RefCell<HashSet<SessionId>>,
    /// Sessions of "Try demo" about to open: free when they stay on this
    /// computer.
    demo: RefCell<HashSet<SessionId>>,
    refused: Cell<Option<Upsell>>,
}

impl Gate {
    /// A gate that lets everything through with `pro`, else Community.
    pub fn new(pro: bool) -> Self {
        Self {
            pro: Cell::new(pro),
            ..Self::default()
        }
    }

    pub fn is_open(&self) -> bool {
        self.pro.get()
    }

    fn set_open(&self, pro: bool) {
        self.pro.set(pro);
    }

    /// Whether `command` may reach the engine. A refusal is remembered until
    /// [`Gate::take_refused`], which opens the upsell sheet.
    pub fn admit(&self, command: &EngineCommand) -> bool {
        let pro = self.pro.get();
        let refuse = |upsell: Upsell| {
            self.refused.set(Some(upsell));
            false
        };
        match command {
            EngineCommand::Close { session } => {
                self.free.borrow_mut().remove(session);
                true
            }
            EngineCommand::Shutdown
            | EngineCommand::ListSerialPorts { .. }
            | EngineCommand::ListCanAdapters { .. }
            | EngineCommand::Opcua {
                request: vt_protocol::OpcuaRequest::Endpoints { .. },
                ..
            }
            | EngineCommand::Historian {
                request: vt_protocol::HistorianRequest::Probe { .. },
                ..
            } => true,
            // Community's historian: three tags from the last seven days, no export.
            EngineCommand::Historian { session, request }
                if !pro && self.free.borrow().contains(session) =>
            {
                use super::historian::{HistorianLimit, read_limit, wall_ms};
                match request {
                    vt_protocol::HistorianRequest::Read { tags, start_ms, .. } => {
                        match read_limit(tags.len(), *start_ms, wall_ms()) {
                            Some(limit) => refuse(Upsell::Historian(limit)),
                            None => true,
                        }
                    }
                    vt_protocol::HistorianRequest::Export { .. } => {
                        refuse(Upsell::Historian(HistorianLimit::Export))
                    }
                    _ => true,
                }
            }
            EngineCommand::ScanNetwork { .. } => pro || refuse(Upsell::NetworkScan),
            // An OPC UA inventory export browses and reads like the free OPC UA client does.
            EngineCommand::OpcuaInventory { .. } => true,
            EngineCommand::Open { session, spec } => {
                let (protocol, role) = (spec.protocol(), spec.role());
                let demo =
                    self.demo.borrow_mut().remove(session) && vt_app_core::demo::on_loopback(spec);
                let free = is_free(protocol, role) || demo;
                if free {
                    self.free.borrow_mut().insert(*session);
                } else {
                    self.free.borrow_mut().remove(session);
                }
                free || pro || refuse(Upsell::Protocol(protocol, role))
            }
            other => {
                pro || session_of(other)
                    .is_some_and(|session| self.free.borrow().contains(&session))
                    || refuse(Upsell::Pro)
            }
        }
    }

    /// Let `session`, a demo connection's, open in Community too when it
    /// runs on this computer only.
    pub fn allow_demo(&self, session: SessionId) {
        self.demo.borrow_mut().insert(session);
    }

    /// What was refused since the last call, if anything.
    pub fn take_refused(&self) -> Option<Upsell> {
        self.refused.take()
    }
}

/// The engine as the model sees it: every command passes the assistant's
/// gate (`vt_assist::gate::AssistGate`: an assistant's writes and scans wait
/// for the user's confirmation), then the licence gate.
pub struct GatedEngine {
    engine: EngineHandle,
    gate: Rc<Gate>,
    assist: Rc<vt_assist::gate::AssistGate>,
}

impl GatedEngine {
    pub fn new(
        engine: EngineHandle,
        gate: Rc<Gate>,
        assist: Rc<vt_assist::gate::AssistGate>,
    ) -> Self {
        Self {
            engine,
            gate,
            assist,
        }
    }

    /// Queue a command. Returns `false` when the assistant's gate parks or
    /// refuses it, the licence refuses it, or the engine has shut down.
    pub fn send(&self, command: EngineCommand) -> bool {
        self.assist.admit(&command) && self.gate.admit(&command) && self.engine.send(command)
    }
}

// ── State ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sheet {
    /// Voltrus Tools Pro: start the trial, the plans, sign in, restore.
    Unlock,
    /// A short note in front of a Pro feature Community doesn't include:
    /// the price, "Start trial" or "Upgrade", and "See plans".
    Upsell(Upsell),
    /// Version, licence state and the software licence.
    About,
    /// Settings (⌘,): appearance, the usage ping, the Voltrus account and
    /// the data folder.
    Settings,
    /// AI Plus, the per-seat AI add-on: what it adds, its App Store plans
    /// (store builds) or the console checkout (the direct download).
    AiPlus,
}

/// How often a running app asks the Voltrus account again.
const ACCOUNT_CHECK: Duration = Duration::from_secs(24 * 3600);

/// What the App Store, the Voltrus account (or the licence server) is busy
/// with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    Trial,
    Restore,
    /// Signing in with Voltrus.
    SignIn,
    SignOut,
    /// Asking the account for its subscription again.
    Check,
    /// Store builds: buying Pro monthly or yearly.
    Monthly,
    Yearly,
    /// Store builds: buying AI Plus monthly or yearly.
    AiPlusMonthly,
    AiPlusYearly,
    /// Licence-key builds: activating the key in the field.
    Activate,
    /// Licence-key builds: moving the key here from another Mac.
    Move,
    /// Licence-key builds: removing the key from this Mac.
    RemoveKey,
}

/// A fixed licence for screenshots and trying the sheets in a source build
/// (`--licence-preview <name>`). Store builds ignore the flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    /// The unlock sheet before the trial.
    NotStarted,
    /// The demo plant running with 9 trial days left in the status bar.
    Trial,
    /// Community after the trial: the trial-ended sheet.
    Expired,
    /// Community: an S7 client opened, the upsell sheet in front of it.
    Upsell,
    /// The About sheet of an unlocked copy.
    Unlocked,
    /// The demo plant running when the trial ends: the simulator stops, the
    /// Modbus client keeps going, and starting the simulator again is
    /// refused with the upsell sheet.
    Gate,
    /// The Pro sheet of a signed-in subscriber.
    Pro,
    /// The Pro sheet of a lapsed subscriber whose fallback covers this build.
    Fallback,
    /// The AI Plus sheet of a signed-in Pro subscriber whose free AI imports
    /// are used (the App Review screenshot of the in-app purchase). Prices
    /// come from `VOLTRUS_TOOLS_AI_PLUS_PRICES` ("<monthly>|<yearly>", the
    /// App Store's display prices), else none, as offline.
    AiPlus,
}

impl Preview {
    pub const NAMES: &'static [&'static str] = &[
        "not-started",
        "trial",
        "expired",
        "upsell",
        "unlocked",
        "gate",
        "pro",
        "fallback",
        "ai-plus",
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "not-started" => Self::NotStarted,
            "trial" => Self::Trial,
            "expired" => Self::Expired,
            "upsell" => Self::Upsell,
            "unlocked" => Self::Unlocked,
            "gate" => Self::Gate,
            "pro" => Self::Pro,
            "fallback" => Self::Fallback,
            "ai-plus" => Self::AiPlus,
            _ => return None,
        })
    }
}

pub struct Licensing {
    pub licence: Licence,
    /// Whether cloud services (sync, team sharing, AI register mapping) may
    /// be used: an active subscription or Team seat only
    /// ([`vt_store::Entitlements::cloud_services`]).
    pub cloud: bool,
    pub prices: Prices,
    pub sheet: Option<Sheet>,
    pub busy: Option<Busy>,
    /// What just happened, under the sheet's buttons; `true` for a failure.
    pub notice: Option<(SharedString, bool)>,
    pub focus: FocusHandle,
    /// Focus moves when the window next draws (the gate trips without one).
    focus_sheet: bool,
    focus_main: bool,
    pub gate: Rc<Gate>,
    cache: Cache,
    /// `licence.json` beside the workspace; `None` if there's no data folder.
    cache_path: Option<PathBuf>,
    /// A preview licence: nothing is asked, bought or saved.
    preview: bool,
    /// Licence-key builds: the key client; `None` elsewhere.
    keys: Option<Arc<Keys>>,
    /// The unlock sheet's licence key field (licence-key builds).
    pub key_input: Entity<TextInput>,
    /// The server said the key is active on another Mac: offer to move it.
    pub seat_limit: bool,
    /// A button that asks again before it acts (move, remove key).
    pub confirm: Option<Busy>,
    /// Licence-key builds: the legacy licence key field is shown.
    pub show_key: bool,
    /// Voltrus Tools Pro: the console, the pricing page and the plans.
    pub pro_config: ProConfig,
    /// The Voltrus account client (sold builds); `None` elsewhere.
    pub(super) account: Option<Arc<Account>>,
    /// The account's sign-in calls: [`Self::account`], or a fake in tests.
    pub(super) sign_in: Option<Arc<dyn SignInAccount>>,
    /// The macOS sign-in sheet, or a fake in tests.
    pub(super) web: Rc<dyn WebSession>,
    /// Sign-in sheets started this session, numbering each one.
    sheet_starts: u64,
    /// The sign-in sheet that is open, by its number: only its answer
    /// counts. `None` when no sheet is open (cancelled for the browser
    /// included), so a late answer from a closed one is dropped.
    pub(super) open_sheet: Option<u64>,
    /// The open sheet hasn't answered for [`BROWSER_OFFER_AFTER`]: the
    /// account row offers "Continue in your browser".
    pub offer_browser: bool,
    /// The signed-in Voltrus account, as last confirmed; `None` when signed
    /// out.
    pub user: Option<AccountState>,
    /// Store builds: the AI Plus subscription to buy once the sign-in it
    /// needs ends (Pro needs none).
    pub(super) pending_purchase: Option<&'static str>,
    /// Store builds: the Pro plan whose card is selected, which the buy
    /// button buys ([`PRO_MONTHLY`] or [`PRO_YEARLY`]).
    pub plan: &'static str,
    /// Tests: the product a preview's buy button would have bought.
    #[cfg(all(test, not(any(feature = "store", feature = "license"))))]
    pub(crate) previewed_purchase: Option<&'static str>,
    /// When the account was last asked, for the daily check.
    last_sync: Option<Instant>,
    /// A refused App Store link was reported this session.
    link_refusal_shown: bool,
    /// The Keychain is being read for a sign-in another copy made
    /// ([`AppModel::adopt_shared_sign_in`]).
    adopting: bool,
    /// App Store builds: the next StoreKit answer is the one asked for right
    /// after a sign-in here; its subscriptions go to the new account.
    link_after_sign_in: bool,
    /// `usage-ping.json` beside `licence.json`.
    ping_path: Option<PathBuf>,
    /// "Send anonymous daily usage ping" (About sheet).
    pub ping_enabled: bool,
    /// The UTC day this session last started the ping for.
    ping_day: Option<i64>,
    /// The first-launch usage-ping notice is up. The ping waits until it is
    /// dismissed (or the next launch).
    pub ping_notice: bool,
    /// Tests: ping as a sold build does, with the state file in a temporary folder.
    #[cfg(test)]
    test_pings: bool,
    _key_events: Subscription,
}

impl Licensing {
    pub fn new(window: &mut Window, cx: &mut Context<AppModel>) -> Self {
        let cache_path = store::default_path()
            .ok()
            .map(|path| path.with_file_name("licence.json"));
        let mut cache = cache_path.as_deref().map(Cache::load).unwrap_or_default();
        if !vt_store::store_build() {
            // Only StoreKit sets this, and it is in the editable cache file:
            // builds without StoreKit never take it from there.
            cache.entitlements.store_pro = None;
        }
        let config = LicenseConfig::bundled();
        let data_dir = cache_path.as_deref().and_then(|path| path.parent());
        let ping_path = data_dir.map(|dir| dir.join(vt_store::ping::FILE));
        let keys = data_dir
            .and_then(|dir| Keys::open(&config, dir.to_owned()))
            .map(Arc::new);
        let pro_config = ProConfig::bundled();
        let account = data_dir
            .filter(|_| vt_store::sells())
            .and_then(|dir| Account::open(&pro_config, dir.to_owned()))
            .map(Arc::new);
        // The account saved with the sign-in (Keychain on macOS), not the
        // editable cache file: Pro at once, offline included. `/me` is asked
        // after launch.
        let user = account.as_ref().and_then(|account| account.saved());
        // The fallback kept from an earlier sign-in counts signed out too.
        let kept = account.as_ref().and_then(|account| account.kept_fallback());
        cache.set_account(
            user.as_ref()
                .map(|user| user.entitlement)
                .unwrap_or_default()
                .keep_fallback(kept),
        );
        let mut prices = Prices::default();
        if vt_store::license_build() {
            // The key in the Keychain is the unlock, not the editable cache
            // file; the server validates it after launch.
            cache.entitlements.unlocked = keys.as_ref().is_some_and(|keys| keys.saved());
            // The last prices the console gave; asked again after launch.
            // Nothing cached: the plans show without a number.
            if let Some(plans) = data_dir.and_then(Plans::load) {
                prices = plans.prices();
            }
        }
        let now = unix_now();
        let licence = if vt_store::sells() {
            cache.licence(now)
        } else {
            Licence::Unrestricted
        };
        let cloud = vt_store::sells() && cache.entitlements.cloud_services(cache.high_water);
        let key_input = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Paste your licence key")
                .mono()
        });
        let key_events = cx.subscribe_in(
            &key_input,
            window,
            |model, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submitted => model.activate_key(false, cx),
                InputEvent::Cancelled => model.close_licence_sheet(window, cx),
                InputEvent::Changed => {
                    model.licensing.seat_limit = false;
                    model.licensing.confirm = None;
                    cx.notify();
                }
                InputEvent::Blurred => {}
            },
        );
        Self {
            licence,
            cloud,
            prices,
            sheet: None,
            busy: None,
            notice: None,
            focus: cx.focus_handle(),
            focus_sheet: false,
            focus_main: false,
            gate: Rc::new(Gate::new(licence.pro_features())),
            cache,
            cache_path,
            preview: false,
            keys,
            key_input,
            seat_limit: false,
            confirm: None,
            show_key: false,
            pro_config,
            sign_in: account
                .clone()
                .map(|account| account as Arc<dyn SignInAccount>),
            web: Rc::new(SystemSession),
            sheet_starts: 0,
            open_sheet: None,
            offer_browser: false,
            account,
            user,
            pending_purchase: None,
            plan: PRO_YEARLY,
            #[cfg(all(test, not(any(feature = "store", feature = "license"))))]
            previewed_purchase: None,
            last_sync: None,
            link_refusal_shown: false,
            adopting: false,
            link_after_sign_in: false,
            ping_enabled: ping_path
                .as_deref()
                .is_none_or(|path| vt_store::ping::load(path).enabled),
            ping_path,
            ping_day: None,
            ping_notice: false,
            #[cfg(test)]
            test_pings: false,
            _key_events: key_events,
        }
    }

    /// Whether this copy has Voltrus sign-in (sold builds, and previews).
    pub fn has_account(&self) -> bool {
        self.sign_in.is_some() || self.preview
    }

    /// Whether the open sheet shows the account row (Sign in, and "Continue
    /// in your browser" when the sign-in sheet is slow).
    pub fn shows_account_row(&self) -> bool {
        self.has_account()
            && self.licence != Licence::Unrestricted
            && self
                .sheet
                .is_some_and(|sheet| !matches!(sheet, Sheet::Upsell(_)))
    }

    /// Whether this copy is sold (or previews a store copy).
    pub fn sells(&self) -> bool {
        vt_store::sells() || self.preview
    }

    /// Whether the Pro sheet's plan cards pick the plan the buy button buys:
    /// copies that buy through the App Store (and their previews). Licence-key
    /// builds subscribe on voltrus.id, where the plan is chosen.
    pub fn picks_plan(&self) -> bool {
        self.sells() && !self.uses_keys()
    }

    /// Whether this copy unlocks with a licence key instead of the App Store.
    pub fn uses_keys(&self) -> bool {
        vt_store::license_build() && !self.preview
    }

    /// Whether the licence is really judged and saved (not a preview).
    pub(super) fn live(&self) -> bool {
        vt_store::sells() && !self.preview
    }

    /// The account's entitlement with the fallback kept on this Mac.
    fn with_kept_fallback(&self, entitlement: AccountEntitlement) -> AccountEntitlement {
        entitlement.keep_fallback(
            self.account
                .as_ref()
                .and_then(|account| account.kept_fallback()),
        )
    }

    /// Whether Community lacks `protocol` in `role` here (a Pro badge, the
    /// upsell instead of the tool).
    pub fn locked(&self, protocol: Protocol, role: Role) -> bool {
        !self.licence.allows(feature_of(protocol, role))
    }

    /// Whether the demo plants are locked.
    pub fn demo_locked(&self) -> bool {
        !self.licence.allows(Feature::DemoPlant)
    }

    /// Whether the network scan is locked.
    pub fn scan_locked(&self) -> bool {
        !self.licence.allows(Feature::NetworkScan)
    }

    /// Whether this copy sends the daily usage ping (sold builds, not
    /// turned off by `VOLTRUS_NO_PING`): the About sheet shows its check box.
    pub fn pings(&self) -> bool {
        #[cfg(test)]
        if self.test_pings {
            return self.ping_path.is_some();
        }
        self.live()
            && self.ping_path.is_some()
            && vt_store::ping::available(std::env::var("VOLTRUS_NO_PING").ok().as_deref())
    }

    /// The account client and what it is entitled to now, when a sync pass
    /// may run: a live sold build, signed in, with cloud services.
    /// The signed-in Voltrus account of a sold copy, whatever its plan
    /// (the free AI imports are everyone's).
    pub(crate) fn signed_in_account(&self) -> Option<Arc<Account>> {
        if !self.live() {
            return None;
        }
        self.user.as_ref()?;
        self.account.clone()
    }

    pub(crate) fn cloud_account(&self) -> Option<(Arc<Account>, Entitlements, i64, String)> {
        if !self.live() || !self.cloud {
            return None;
        }
        let user = self.user.as_ref()?;
        let account = self.account.clone()?;
        Some((
            account,
            self.cache.entitlements,
            self.cache.high_water,
            user.user_id.clone(),
        ))
    }

    /// Show cloud services for `user` without asking anyone (demo
    /// screenshots): `cloud` on, or lapsed.
    /// Demo runs: a sold copy on Community, signed out, so the screenshots
    /// show the Pro badges.
    /// Tests: the usage ping's state file, in a temporary folder.
    #[cfg(test)]
    #[cfg_attr(
        any(feature = "store", feature = "license"),
        allow(dead_code, reason = "the interaction tests run in source builds")
    )]
    pub(crate) fn test_ping_path(&mut self, path: PathBuf) {
        self.ping_enabled = vt_store::ping::load(&path).enabled;
        self.ping_path = Some(path);
        self.test_pings = true;
    }

    /// Tests: sign in through `account` and `web` instead of the Keychain,
    /// the network and `ASWebAuthenticationSession`.
    #[cfg(test)]
    #[cfg_attr(
        any(feature = "store", feature = "license"),
        allow(dead_code, reason = "the interaction tests run in source builds")
    )]
    pub(crate) fn test_sign_in(
        &mut self,
        account: Arc<dyn SignInAccount>,
        web: Rc<dyn WebSession>,
    ) {
        self.sign_in = Some(account);
        self.web = web;
    }

    pub(crate) fn preview_community(&mut self) {
        self.preview = true;
        self.user = None;
        self.cloud = false;
    }

    pub(crate) fn preview_cloud(&mut self, user: AccountState, cloud: bool) {
        self.preview = true;
        self.user = Some(user);
        self.cloud = cloud;
    }
}

/// What the usage-ping notice links to.
pub const PING_PRIVACY_URL: &str = "https://voltrus.id/voltrus-tools/privacy/";

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.as_secs().try_into().unwrap_or(i64::MAX)
        })
}

/// Run a blocking App Store call on its own thread and hand the answer to the
/// model.
pub(super) fn off_thread<T: Send + 'static>(
    cx: &mut Context<AppModel>,
    job: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut AppModel, T, &mut Context<AppModel>) + 'static,
) {
    let (answer, answered) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = answer.send_blocking(job());
    });
    cx.spawn(async move |this, cx| {
        if let Ok(result) = answered.recv().await {
            let _ = this.update(cx, |model, cx| done(model, result, cx));
        }
    })
    .detach();
}

/// StoreKit's transaction updates, from its thread to the model.
static UPDATES: OnceLock<async_channel::Sender<()>> = OnceLock::new();

/// URLs the system asked the app to open (the sign-in redirect as a deep
/// link), from before the model exists until it reads them.
static OPEN_URLS: OnceLock<(
    async_channel::Sender<String>,
    async_channel::Receiver<String>,
)> = OnceLock::new();

fn open_urls() -> &'static (
    async_channel::Sender<String>,
    async_channel::Receiver<String>,
) {
    OPEN_URLS.get_or_init(|| async_channel::bounded(8))
}

/// `Application::on_open_urls`: queue each URL for the model.
pub fn deliver_urls(urls: Vec<String>) {
    for url in urls {
        let _ = open_urls().0.try_send(url);
    }
}

extern "C" fn store_updated() {
    if let Some(updates) = UPDATES.get() {
        let _ = updates.try_send(());
    }
}

/// The toast after buying Pro without a Voltrus account.
pub(crate) const PRO_WELCOME_SIGNED_OUT: &str = "Welcome to Voltrus Tools Pro. Thank you! No \
     account needed. Sign in any time to sync your connections across computers.";

/// What choosing a plan does in a store build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PurchaseStep {
    /// Buy through StoreKit now, with the account's `appAccountToken` when
    /// signed in. Pro never needs an account (App Review 5.1.1(v)).
    Buy(Option<String>),
    /// AI Plus, signed out: it runs on Voltrus servers for an account, so
    /// the purchase waits for a sign-in.
    SignIn,
    /// AI Plus, signed in, but `/me` hasn't given the account token yet.
    NoToken,
}

/// What buying `product` takes for `user` (`None`: signed out).
pub(crate) fn purchase_step(product: &str, user: Option<&AccountState>) -> PurchaseStep {
    let token = user.and_then(|user| user.app_account_token.clone());
    if !vt_store::AI_PLUS.contains(&product) {
        // Signed in without a token yet, Pro is bought unbound: the
        // transaction is posted to the account afterwards and linked by its
        // original transaction.
        return PurchaseStep::Buy(token);
    }
    match (user, token) {
        (None, _) => PurchaseStep::SignIn,
        (Some(_), None) => PurchaseStep::NoToken,
        (Some(_), Some(token)) => PurchaseStep::Buy(Some(token)),
    }
}

/// What Restore Purchases says, and whether it is a failure.
fn restore_message(
    licence: Licence,
    found_subscription: bool,
    email: Option<&str>,
    refusal: Option<String>,
) -> (String, bool) {
    if let Some(refusal) = refusal {
        return (refusal, true);
    }
    let message = match licence {
        Licence::Pro { .. } if found_subscription => match email {
            Some(email) => format!("Restored: Voltrus Tools Pro is active on {email}."),
            None => "Restored: Voltrus Tools Pro is active.".to_owned(),
        },
        Licence::Pro { .. } => "Voltrus Tools Pro is active.".to_owned(),
        Licence::Unlocked => "Restored: Voltrus Tools is unlocked.".to_owned(),
        Licence::Trial { days_left, .. } => {
            format!("Restored your trial: {} left.", plural_days(days_left))
        }
        _ if found_subscription => {
            "The App Store subscription was restored, but Voltrus could not confirm it yet. Try \
             Check again in a moment."
                .to_owned()
        }
        _ => "No active subscription was found for this Apple ID.".to_owned(),
    };
    (message, false)
}

/// What Restore Purchases adds about an AI Plus subscription it found.
fn ai_plus_restore_line(found: bool, signed_in: bool, active: bool) -> Option<&'static str> {
    match (found, signed_in, active) {
        (false, ..) => None,
        (true, false, _) => Some("AI Plus was found: sign in with your Voltrus account to use it."),
        (true, true, true) => Some("Restored: AI Plus is active."),
        (true, true, false) => Some(
            "AI Plus was restored, but Voltrus could not confirm it yet. Try Check again in a \
             moment.",
        ),
    }
}

/// "1 day", "9 days".
pub(crate) fn plural_days(days: i64) -> String {
    if days == 1 {
        "1 day".to_owned()
    } else {
        format!("{days} days")
    }
}

// ── Model ────────────────────────────────────────────────────────────────

impl AppModel {
    /// Store builds: ask StoreKit now, whenever a transaction arrives, and
    /// re-check the trial every minute. Licence-key builds: validate the
    /// saved key once, and re-check the trial every minute.
    pub(super) fn start_licensing(&mut self, cx: &mut Context<Self>) {
        if !self.licensing.live() {
            return;
        }
        let urls = open_urls().1.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(url) = urls.recv().await {
                if this
                    .update(cx, |model, cx| model.complete_sign_in(url, false, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        if self.licensing.uses_keys() {
            self.every_minute(cx);
            self.validate_key(cx);
            self.sync_account(Vec::new(), cx);
            self.refresh_prices(cx);
            return;
        }
        let (updates, updated) = async_channel::bounded(1);
        if UPDATES.set(updates).is_ok() {
            app_store::listen(store_updated);
        }
        cx.spawn(async move |this, cx| {
            while updated.recv().await.is_ok() {
                if this
                    .update(cx, |model, cx| model.refresh_licence(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        self.every_minute(cx);
        self.refresh_licence(cx);
    }

    /// The day's anonymous usage ping, in the background: at most once per
    /// UTC day, nothing when turned off, silent when offline.
    fn maybe_ping(&mut self) {
        if !self.licensing.pings() || !self.licensing.ping_enabled || self.licensing.ping_notice {
            return;
        }
        let Some(path) = self.licensing.ping_path.clone() else {
            return;
        };
        let day = vt_store::ping::utc_day(unix_now());
        if self.licensing.ping_day == Some(day) {
            return;
        }
        self.licensing.ping_day = Some(day);
        #[cfg(any(feature = "store", feature = "license"))]
        {
            let licence = self.licensing.licence;
            std::thread::spawn(move || {
                vt_store::ping::run(
                    &path,
                    day,
                    env!("CARGO_PKG_VERSION"),
                    licence,
                    vt_store::ping::new_install_id,
                    vt_store::ping::send,
                );
            });
        }
        #[cfg(not(any(feature = "store", feature = "license")))]
        let _ = path;
    }

    /// Settings ▸ Privacy's "Send anonymous daily usage ping".
    pub fn set_usage_ping(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(path) = self.licensing.ping_path.clone() else {
            return;
        };
        self.licensing.ping_enabled = vt_store::ping::set_enabled(&path, enabled).enabled;
        self.licensing.ping_notice = false;
        if enabled {
            self.licensing.ping_day = None;
        }
        cx.notify();
    }

    /// At launch: the usage-ping notice, once per install, in every build
    /// that pings, unless the ping is off (Settings or `VOLTRUS_NO_PING`).
    /// It is recorded as shown at once, so it never comes back; the ping
    /// itself waits until the notice is dismissed or the next launch. Not in
    /// demo or preview launches.
    pub fn start_ping_notice(&mut self, cx: &mut Context<Self>) {
        if !self.licensing.pings() || !self.licensing.ping_enabled {
            return;
        }
        let Some(path) = self.licensing.ping_path.clone() else {
            return;
        };
        if !vt_store::ping::needs_notice(&vt_store::ping::load(&path)) {
            return;
        }
        vt_store::ping::mark_notice_shown(&path);
        self.licensing.ping_notice = true;
        cx.notify();
    }

    /// The notice's "Got it" (or ✕): hidden; the next minute's check sends
    /// the day's ping.
    pub fn dismiss_ping_notice(&mut self, cx: &mut Context<Self>) {
        if !self.licensing.ping_notice {
            return;
        }
        self.licensing.ping_notice = false;
        cx.notify();
    }

    /// The notice's "Turn off": the same as unticking Settings ▸ Privacy.
    pub fn turn_off_ping_from_notice(&mut self, cx: &mut Context<Self>) {
        if self.licensing.pings() {
            self.set_usage_ping(false, cx);
        } else {
            // Demo and preview launches: nothing is saved.
            self.licensing.ping_notice = false;
            cx.notify();
        }
    }

    /// The notice's "Privacy": the Voltrus Tools privacy policy.
    pub fn open_ping_privacy(&self, cx: &mut Context<Self>) {
        cx.open_url(PING_PRIVACY_URL);
    }

    /// Re-check the trial and Pro every minute, so running sessions stop
    /// when they end, and ask the account again every 24 hours.
    fn every_minute(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if this
                    .update(cx, |model, cx| {
                        model.recheck_licence(cx);
                        // The first check of a day, after the licence and
                        // account had a minute to settle at launch.
                        model.maybe_ping();
                        let due = model
                            .licensing
                            .last_sync
                            .is_some_and(|last| last.elapsed() >= ACCOUNT_CHECK);
                        if due {
                            if model.licensing.uses_keys() {
                                model.sync_account(Vec::new(), cx);
                            } else {
                                // StoreKit first: its answer links the
                                // subscriptions, then asks the account.
                                model.refresh_licence(cx);
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Whether Pro features may be used now. If not, the upsell sheet opens
    /// and the caller should stop.
    pub fn licence_allows(&mut self, cx: &mut Context<Self>) -> bool {
        self.pro_allows(Upsell::Pro, cx)
    }

    /// [`AppModel::licence_allows`], with the upsell sheet about `upsell`.
    pub fn pro_allows(&mut self, upsell: Upsell, cx: &mut Context<Self>) -> bool {
        if self.licensing.gate.is_open() {
            return true;
        }
        self.open_licence_sheet(Sheet::Upsell(upsell), cx);
        false
    }

    /// Whether a session of `protocol` in `role` may run: Community's free
    /// clients always may. If not, the upsell sheet opens.
    pub fn session_allowed(
        &mut self,
        protocol: Protocol,
        role: Role,
        cx: &mut Context<Self>,
    ) -> bool {
        is_free(protocol, role) || self.pro_allows(Upsell::Protocol(protocol, role), cx)
    }

    /// The pricing page in the browser (licence-key and source builds), or
    /// the Pro sheet with the App Store's plans (store builds point nowhere
    /// else, App Review 3.1.1).
    pub fn see_plans(&mut self, cx: &mut Context<Self>) {
        if vt_store::store_build() {
            self.open_licence_sheet(Sheet::Unlock, cx);
        } else {
            cx.open_url(&self.licensing.pro_config.subscribe_url);
        }
    }

    pub fn open_licence_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        let licensing = &mut self.licensing;
        if licensing.sheet != Some(sheet) {
            licensing.notice = None;
        }
        licensing.sheet = Some(sheet);
        licensing.focus_sheet = true;
        cx.notify();
    }

    pub fn close_licence_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.licensing.sheet = None;
        self.licensing.notice = None;
        self.licensing.confirm = None;
        window.focus(&self.focus);
        cx.notify();
    }

    /// From the root view, which has the window: open the sheet after a
    /// refused command, and move focus to it (or back) so Enter and Esc
    /// reach the right place.
    pub fn sync_licence_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let licensing = &mut self.licensing;
        if let Some(upsell) = licensing.gate.take_refused()
            && licensing.sheet.is_none()
        {
            licensing.sheet = Some(Sheet::Upsell(upsell));
            licensing.notice = None;
            licensing.focus_sheet = true;
        }
        if std::mem::take(&mut licensing.focus_sheet) && licensing.sheet.is_some() {
            cx.defer_in(window, |model, window, cx| {
                // Licence-key builds with the key field open type the key
                // straight away; Enter then activates it.
                let licensing = &model.licensing;
                if licensing.uses_keys()
                    && licensing.show_key
                    && licensing.sheet == Some(Sheet::Unlock)
                    && !licensing.licence.paid()
                {
                    licensing.key_input.read(cx).focus(window);
                } else {
                    window.focus(&licensing.focus);
                }
            });
        }
        if std::mem::take(&mut licensing.focus_main) {
            cx.defer_in(window, |model, window, _| window.focus(&model.focus));
        }
    }

    /// Enter on a sheet: its main button.
    pub fn licence_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Licence-key builds: a typed key is activated first.
        if self.licensing.uses_keys()
            && self.licensing.show_key
            && self.licensing.sheet == Some(Sheet::Unlock)
            && !self.licensing.licence.paid()
            && !self.licensing.key_input.read(cx).value().trim().is_empty()
        {
            self.activate_key(false, cx);
            return;
        }
        if self.licensing.sheet == Some(Sheet::AiPlus) {
            if self.ai_plus_active() {
                self.close_licence_sheet(window, cx);
            } else {
                self.buy_ai_plus(vt_store::AI_PLUS_YEARLY, window, cx);
            }
            return;
        }
        match (self.licensing.sheet, self.licensing.licence) {
            (Some(Sheet::Unlock | Sheet::Upsell(_)), Licence::NotStarted) => self.start_trial(cx),
            (Some(Sheet::Upsell(_)), _) => self.open_licence_sheet(Sheet::Unlock, cx),
            (
                Some(Sheet::Unlock),
                Licence::Trial { .. } | Licence::Expired | Licence::Fallback { .. },
            ) => self.subscribe(self.licensing.plan, window, cx),
            _ => self.close_licence_sheet(window, cx),
        }
    }

    /// A Pro plan card (or ← and →): the plan the buy button buys.
    pub fn select_plan(&mut self, product: &'static str, cx: &mut Context<Self>) {
        let licensing = &mut self.licensing;
        if !licensing.picks_plan()
            || licensing.busy.is_some()
            || ![PRO_MONTHLY, PRO_YEARLY].contains(&product)
            || licensing.plan == product
        {
            return;
        }
        licensing.plan = product;
        cx.notify();
    }

    /// Licence-key builds: the Pro sheet with the key field open; the root view focuses the
    /// field ([`AppModel::sync_licence_sheet`]), so the key is typed and Enter activates it.
    pub fn enter_licence_key(&mut self, cx: &mut Context<Self>) {
        self.overlay = super::Overlay::None;
        self.licensing.show_key = true;
        self.open_licence_sheet(Sheet::Unlock, cx);
    }

    /// Licence-key builds: show or hide the legacy licence key field.
    pub fn toggle_key_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let licensing = &mut self.licensing;
        licensing.show_key = !licensing.show_key;
        if licensing.show_key {
            licensing.key_input.read(cx).focus(window);
        } else {
            window.focus(&licensing.focus);
        }
        cx.notify();
    }

    // ── Voltrus Tools Pro ───────────────────────────────────────────────

    /// Subscribe to Pro. Store builds buy `product` through the App Store
    /// straight away, signed in or not (App Review 5.1.1(v): Pro isn't
    /// account-based, so registering stays optional); licence-key builds
    /// open the pricing page.
    pub fn subscribe(
        &mut self,
        product: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.licensing.busy.is_some() {
            return;
        }
        if !self.licensing.live() {
            #[cfg(all(test, not(any(feature = "store", feature = "license"))))]
            {
                self.licensing.previewed_purchase = Some(product);
            }
            self.licensing.notice = Some(("A preview: nothing is bought.".into(), false));
            cx.notify();
            return;
        }
        if !vt_store::store_build() {
            self.open_subscribe_page(cx);
            return;
        }
        self.buy_in_store(product, window, cx);
    }

    /// Store builds: buy `product`, after a sign-in only when it is
    /// account-based (AI Plus, [`purchase_step`]).
    pub(super) fn buy_in_store(
        &mut self,
        product: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if purchase_step(product, self.licensing.user.as_ref()) == PurchaseStep::SignIn {
            self.licensing.pending_purchase = Some(product);
            self.sign_in(window, cx);
            return;
        }
        self.purchase_subscription(product, cx);
    }

    /// Store builds: buy `product`. Signed in, the purchase carries the
    /// account's `appAccountToken`; signed out, Pro is bought without one.
    /// StoreKit's verified purchase unlocks Pro at once on this Mac
    /// (`store_pro`); signed in, the signed transaction then goes to the
    /// account (signed out, it goes at the next sign-in).
    pub(super) fn purchase_subscription(&mut self, product: &'static str, cx: &mut Context<Self>) {
        let ai_plus = vt_store::AI_PLUS.contains(&product);
        let token = match purchase_step(product, self.licensing.user.as_ref()) {
            PurchaseStep::Buy(token) => token,
            PurchaseStep::SignIn | PurchaseStep::NoToken => {
                // AI Plus, and `/me` hasn't answered since the sign-in.
                self.licensing.notice = Some((
                    "Voltrus could not be reached to prepare the purchase. Check your internet \
                     connection and try again."
                        .into(),
                    true,
                ));
                self.sync_account(Vec::new(), cx);
                cx.notify();
                return;
            }
        };
        self.licensing.busy = Some(match product {
            PRO_MONTHLY => Busy::Monthly,
            vt_store::AI_PLUS_MONTHLY => Busy::AiPlusMonthly,
            vt_store::AI_PLUS_YEARLY => Busy::AiPlusYearly,
            _ => Busy::Yearly,
        });
        self.licensing.notice = None;
        cx.notify();
        off_thread(
            cx,
            move || app_store::purchase(product, token.as_deref()),
            move |model, result, cx| {
                model.licensing.busy = None;
                match result {
                    Ok(Outcome::Purchased { jws, .. }) if ai_plus => {
                        model.link_ai_plus(jws.into_iter().collect(), cx);
                    }
                    Ok(Outcome::Purchased {
                        original,
                        expires,
                        jws,
                    }) => {
                        model.licensing.cache.purchased(product, original, expires);
                        model.recheck_licence(cx);
                        if model.licensing.licence.pro_features() {
                            model.licensing.sheet = None;
                            model.licensing.focus_main = true;
                            let welcome = if model.licensing.user.is_some() {
                                "Welcome to Voltrus Tools Pro. Thank you!"
                            } else {
                                PRO_WELCOME_SIGNED_OUT
                            };
                            model.show_toast(welcome, false, cx);
                        }
                        model.sync_account(jws.into_iter().collect(), cx);
                    }
                    Ok(Outcome::Pending) => {
                        model.licensing.notice = Some((
                            "Waiting for approval. Voltrus Tools updates as soon as the purchase \
                             is approved."
                                .into(),
                            false,
                        ));
                    }
                    Ok(Outcome::Cancelled) | Err(StoreError::Cancelled) => {}
                    Err(StoreError::Failed(message)) => {
                        model.licensing.notice = Some((message.into(), true));
                    }
                }
                cx.notify();
            },
        );
    }

    /// Licence-key builds: the pricing page, in the browser.
    pub fn open_subscribe_page(&mut self, cx: &mut Context<Self>) {
        cx.open_url(&self.licensing.pro_config.subscribe_url);
        let message = match &self.licensing.user {
            Some(user) if !user.email.is_empty() => format!(
                "Subscribe on voltrus.id with {}, then choose Check again.",
                user.email
            ),
            Some(_) => {
                "Subscribe on voltrus.id with this Voltrus account, then choose Check again."
                    .to_owned()
            }
            None => "Subscribe on voltrus.id, then sign in here with the same Voltrus account."
                .to_owned(),
        };
        self.licensing.notice = Some((message.into(), false));
        cx.notify();
    }

    /// Sign in with Voltrus: the console's page in a sheet on macOS, in the
    /// browser elsewhere (the redirect comes back as a deep link). A sheet
    /// that stays silent for [`BROWSER_OFFER_AFTER`] gets "Continue in your
    /// browser" ([`Self::continue_sign_in_in_browser`]).
    pub fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.licensing.busy.is_some() {
            return;
        }
        if self.licensing.preview {
            self.licensing.notice = Some(("A preview: nobody signs in.".into(), false));
            cx.notify();
            return;
        }
        let Some(account) = self.licensing.sign_in.clone() else {
            return;
        };
        let url = match account.begin_sign_in() {
            Ok(url) => url,
            Err(message) => {
                self.licensing.pending_purchase = None;
                self.licensing.notice = Some((message.into(), true));
                cx.notify();
                return;
            }
        };
        self.licensing.busy = Some(Busy::SignIn);
        self.licensing.notice = None;
        self.licensing.offer_browser = false;
        cx.notify();
        let web = self.licensing.web.clone();
        if web.available() {
            self.licensing.sheet_starts += 1;
            let sheet = self.licensing.sheet_starts;
            let (done, finished) = async_channel::bounded(1);
            let started = web.start(
                window,
                &url,
                Box::new(move |outcome| {
                    let _ = done.try_send(outcome);
                }),
            );
            match started {
                Ok(()) => {
                    self.licensing.open_sheet = Some(sheet);
                    cx.spawn(async move |this, cx| {
                        if let Ok(outcome) = finished.recv().await {
                            let _ = this.update(cx, |model, cx| {
                                model.finish_web_sign_in(sheet, outcome, cx);
                            });
                        }
                    })
                    .detach();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(BROWSER_OFFER_AFTER).await;
                        let _ = this.update(cx, |model, cx| model.offer_browser_sign_in(sheet, cx));
                    })
                    .detach();
                    return;
                }
                // No sheet: the browser and the deep link instead.
                Err(message) => eprintln!("sign-in sheet: {message}"),
            }
        }
        self.sign_in_in_browser(&url, cx);
    }

    /// Open the authorize URL in the default browser; the redirect comes
    /// back as a deep link on this build's scheme.
    fn sign_in_in_browser(&mut self, url: &str, cx: &mut Context<Self>) {
        // The redirect may never come back (the user closes the tab): don't
        // hold the sheet busy; the deep link completes the sign-in whenever
        // it arrives.
        self.licensing.busy = None;
        crate::deep_link::ensure_registered();
        cx.open_url(url);
        self.licensing.notice = Some((
            "Finish signing in in your browser. Voltrus Tools continues when you come back.".into(),
            false,
        ));
        cx.notify();
    }

    /// The sign-in sheet `sheet` has been silent for [`BROWSER_OFFER_AFTER`]:
    /// offer the browser. The account row offers it when a sheet shows it,
    /// otherwise a toast does. Nothing switches by itself: the sheet may be
    /// up with someone typing a password in it.
    fn offer_browser_sign_in(&mut self, sheet: u64, cx: &mut Context<Self>) {
        if self.licensing.open_sheet != Some(sheet) {
            return;
        }
        self.licensing.offer_browser = true;
        if !self.licensing.shows_account_row() {
            self.show_toast_with(SHEET_SLOW, false, Some(ToastAction::SignInInBrowser), cx);
        }
        cx.notify();
    }

    /// "Continue in your browser": close the sign-in sheet, drop its PKCE
    /// state and sign in in the browser with a fresh one. Whatever the closed
    /// sheet still returns is ignored: its answer by [`Licensing::open_sheet`],
    /// its redirect (should a browser deliver it as a deep link) by its state.
    pub fn continue_sign_in_in_browser(&mut self, cx: &mut Context<Self>) {
        if self.licensing.open_sheet.is_none() {
            return;
        }
        self.end_sign_in_sheet();
        let Some(account) = self.licensing.sign_in.clone() else {
            return;
        };
        account.abandon_sign_in();
        match account.begin_sign_in() {
            Ok(url) => self.sign_in_in_browser(&url, cx),
            Err(message) => {
                self.licensing.busy = None;
                self.licensing.pending_purchase = None;
                self.licensing.notice = Some((message.into(), true));
                cx.notify();
            }
        }
    }

    /// Close the open sign-in sheet without waiting for its answer, and its
    /// offer of the browser.
    fn end_sign_in_sheet(&mut self) {
        if self.licensing.open_sheet.take().is_some() {
            self.licensing.web.cancel();
        }
        self.licensing.offer_browser = false;
        if self
            .toast
            .as_ref()
            .is_some_and(|toast| toast.action == Some(ToastAction::SignInInBrowser))
        {
            self.toast = None;
        }
    }

    /// The sign-in sheet `sheet` closed. An answer from a sheet that is no
    /// longer the open one (given up for the browser) is dropped.
    fn finish_web_sign_in(&mut self, sheet: u64, outcome: WebOutcome, cx: &mut Context<Self>) {
        if self.licensing.open_sheet != Some(sheet) {
            return;
        }
        self.licensing.open_sheet = None;
        self.end_sign_in_sheet();
        match outcome {
            WebOutcome::Callback(url) => {
                self.licensing.busy = None;
                self.complete_sign_in(url, true, cx);
            }
            WebOutcome::Cancelled | WebOutcome::Failed(_) => {
                if let Some(account) = &self.licensing.sign_in {
                    account.abandon_sign_in();
                }
                self.licensing.busy = None;
                self.licensing.pending_purchase = None;
                if let WebOutcome::Failed(message) = outcome {
                    self.licensing.notice = Some((message.into(), true));
                }
                cx.notify();
            }
        }
    }

    /// Exchange the sign-in redirect for tokens and read the account. A
    /// redirect that isn't this app's sign-in is ignored, unless the sheet
    /// returned it (`from_sheet`).
    pub(crate) fn complete_sign_in(
        &mut self,
        url: String,
        from_sheet: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.licensing.sign_in.clone() else {
            return;
        };
        if !account.owns_callback(&url) {
            return;
        }
        self.licensing.busy = Some(Busy::SignIn);
        cx.notify();
        off_thread(
            cx,
            move || account.complete_sign_in(&url),
            move |model, result, cx| {
                // A deep link answered the sign-in while the sheet is still
                // open (a browser hosting the sheet may hand the redirect to
                // the app that way): the sheet is done. A foreign redirect
                // leaves it, and the sign-in it waits for, alone.
                if !matches!(result, Err(SignInError::Foreign)) {
                    model.end_sign_in_sheet();
                }
                model.licensing.busy = model.licensing.open_sheet.map(|_| Busy::SignIn);
                if model.licensing.open_sheet.is_some() {
                    cx.notify();
                    return;
                }
                let pending = model.licensing.pending_purchase.take();
                match result {
                    Ok(Refresh::Fresh(state)) => {
                        let email = state.email.clone();
                        model.licensing.last_sync = Some(Instant::now());
                        model.take_refresh(Refresh::Fresh(state), cx);
                        if vt_store::store_build() {
                            // Pro bought before signing in (no account
                            // token): StoreKit's current subscriptions go to
                            // the account now, which links them by their
                            // original transaction, then `/me` is asked.
                            model.licensing.link_after_sign_in = true;
                            model.refresh_licence(cx);
                        }
                        let signed = if email.is_empty() {
                            "Signed in.".to_owned()
                        } else {
                            format!("Signed in as {email}.")
                        };
                        match (model.licensing.licence, pending) {
                            (_, Some(product)) if vt_store::AI_PLUS.contains(&product) => {
                                model.purchase_subscription(product, cx);
                            }
                            (Licence::Pro { .. }, _) => {
                                model.licensing.sheet = None;
                                model.licensing.focus_main = true;
                                model.show_toast(
                                    format!("{signed} Voltrus Tools Pro is active."),
                                    false,
                                    cx,
                                );
                            }
                            (_, Some(product)) => model.purchase_subscription(product, cx),
                            _ => {
                                model.licensing.notice = Some((
                                    format!("{signed} This account has no Pro subscription yet.")
                                        .into(),
                                    false,
                                ));
                            }
                        }
                    }
                    Ok(Refresh::Unreachable(_)) => {
                        // Signed in, but `/me` didn't answer: checked again
                        // at the next launch or check.
                        model.licensing.user = Some(AccountState::default());
                        model.licensing.last_sync = Some(Instant::now());
                        model.licensing.notice = Some((
                            "Signed in, but Voltrus could not be reached to check your \
                             subscription. Try Check again in a moment."
                                .into(),
                            true,
                        ));
                    }
                    Ok(Refresh::SignedOut) => {
                        model.licensing.notice =
                            Some(("The sign-in didn't complete. Try again.".into(), true));
                    }
                    Err(SignInError::Foreign) if !from_sheet => {}
                    Err(error) => {
                        model.licensing.notice = Some((error.to_string().into(), true));
                    }
                }
                cx.notify();
            },
        );
    }

    /// "Delete account…": open the console page that deletes the Voltrus
    /// account (App Review 5.1.1(v)). The console confirms it with an emailed
    /// code; this copy learns of it when the session stops answering.
    pub fn delete_account(&mut self, cx: &mut Context<Self>) {
        if self.licensing.user.is_none() {
            return;
        }
        cx.open_url(&self.licensing.pro_config.delete_account_url());
        self.licensing.notice = Some((
            "Confirm the deletion on console.voltrus.id in your browser.".into(),
            false,
        ));
        cx.notify();
    }

    /// Sign out of Voltrus here (the grant is revoked best effort). Pro from
    /// the account stops; a legacy unlock or StoreKit's own entitlement stay.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.licensing.busy.is_some() {
            return;
        }
        if !self.licensing.live() {
            self.licensing.notice = Some(("A preview: nobody signs out.".into(), false));
            cx.notify();
            return;
        }
        let Some(account) = self.licensing.account.clone() else {
            return;
        };
        self.licensing.busy = Some(Busy::SignOut);
        self.licensing.notice = None;
        cx.notify();
        off_thread(
            cx,
            move || account.sign_out(),
            |model, (), cx| {
                model.licensing.busy = None;
                model.licensing.user = None;
                let kept = model
                    .licensing
                    .with_kept_fallback(AccountEntitlement::default());
                model.licensing.cache.set_account(kept);
                model.recheck_licence(cx);
                model.licensing.notice = Some(("Signed out of Voltrus.".into(), false));
                cx.notify();
            },
        );
    }

    /// Ask the account for its subscription now (after subscribing in the
    /// browser).
    pub fn check_subscription(&mut self, cx: &mut Context<Self>) {
        if self.licensing.busy.is_some() || self.licensing.user.is_none() {
            return;
        }
        let Some(account) = self.licensing.account.clone() else {
            return;
        };
        self.licensing.busy = Some(Busy::Check);
        self.licensing.notice = None;
        self.licensing.last_sync = Some(Instant::now());
        cx.notify();
        off_thread(
            cx,
            move || account.refresh(),
            |model, refresh, cx| {
                model.licensing.busy = None;
                let unreachable = matches!(refresh, Refresh::Unreachable(_));
                model.take_refresh(refresh, cx);
                let message = match (unreachable, model.licensing.licence) {
                    (true, _) => Some((
                        "Voltrus could not be reached. Check your internet connection.".to_owned(),
                        true,
                    )),
                    (_, Licence::Pro { .. }) => {
                        model.licensing.sheet = None;
                        model.licensing.focus_main = true;
                        model.show_toast("Voltrus Tools Pro is active. Thank you!", false, cx);
                        None
                    }
                    _ if model.licensing.user.is_some() => Some((
                        "No Pro subscription on this account yet. It can take a minute after \
                         paying."
                            .to_owned(),
                        false,
                    )),
                    _ => None,
                };
                if let Some((message, failed)) = message {
                    model.licensing.notice = Some((message.into(), failed));
                }
                cx.notify();
            },
        );
    }

    /// Ask the account (`/me`) in the background, after linking the App
    /// Store subscriptions in `transactions`. Only a definitive answer
    /// changes Pro.
    fn sync_account(&mut self, transactions: Vec<String>, cx: &mut Context<Self>) {
        if !self.licensing.live() || self.licensing.user.is_none() {
            return;
        }
        let Some(account) = self.licensing.account.clone() else {
            return;
        };
        self.licensing.last_sync = Some(Instant::now());
        off_thread(
            cx,
            move || {
                let refusal = if transactions.is_empty() {
                    None
                } else {
                    account.link_transactions(&transactions).refusal
                };
                (account.refresh(), refusal)
            },
            |model, (refresh, refusal), cx| {
                model.take_refresh(refresh, cx);
                if let Some(message) = refusal
                    && !std::mem::replace(&mut model.licensing.link_refusal_shown, true)
                {
                    model.show_toast(message, true, cx);
                }
            },
        );
    }

    /// Adopt an answer from the account.
    fn take_refresh(&mut self, refresh: Refresh, cx: &mut Context<Self>) {
        match refresh {
            Refresh::Fresh(state) => {
                let entitlement = self.licensing.with_kept_fallback(state.entitlement);
                self.licensing.cache.set_account(entitlement);
                self.licensing.user = Some(state);
                self.recheck_licence(cx);
                // At launch, after a sign-in and daily: the teams or the
                // entitlement may have changed, so read the full list.
                self.request_sync(true, cx);
                if self.licensing.sheet == Some(Sheet::AiPlus) {
                    self.refresh_assist_status(cx);
                }
            }
            Refresh::SignedOut => {
                if self.licensing.user.take().is_some() {
                    let kept = self
                        .licensing
                        .with_kept_fallback(AccountEntitlement::default());
                    self.licensing.cache.set_account(kept);
                    self.recheck_licence(cx);
                    // Pro bought in the App Store on this Mac stays.
                    let message = if self.licensing.licence.pro_features() {
                        "You were signed out of Voltrus. Sign in again to sync your connections."
                    } else {
                        "You were signed out of Voltrus. Sign in again to use Voltrus Tools Pro."
                    };
                    self.show_toast(message, true, cx);
                }
            }
            Refresh::Unreachable(_) => {}
        }
        cx.notify();
    }

    /// Start the free trial: the free "14-day Trial" item in store builds,
    /// on this Mac in licence-key builds. (The one-time unlock is no longer
    /// sold; owned ones keep working.)
    pub fn start_trial(&mut self, cx: &mut Context<Self>) {
        if self.licensing.busy.is_some() {
            return;
        }
        if self.licensing.uses_keys() {
            self.start_trial_here(cx);
            return;
        }
        if !self.licensing.live() {
            self.licensing.notice = Some(("A preview: nothing is bought.".into(), false));
            cx.notify();
            return;
        }
        let product = TRIAL_PRODUCT;
        self.licensing.busy = Some(Busy::Trial);
        self.licensing.notice = None;
        cx.notify();
        off_thread(
            cx,
            move || app_store::purchase(product, None),
            move |model, result, cx| {
                model.licensing.busy = None;
                match result {
                    Ok(Outcome::Purchased {
                        original, expires, ..
                    }) => {
                        model.licensing.cache.purchased(product, original, expires);
                        model.recheck_licence(cx);
                        let message = match model.licensing.licence {
                            licence if licence.paid() => {
                                "Voltrus Tools is already unlocked.".to_owned()
                            }
                            Licence::Trial { days_left, .. } => format!(
                                "Your free trial has started: {} of every tool.",
                                plural_days(days_left)
                            ),
                            // A trial started long ago on this Mac.
                            _ => format!(
                                "Your free trial on {} has already ended.",
                                vt_protocol::THIS_COMPUTER
                            ),
                        };
                        if model.licensing.licence.pro_features() {
                            model.licensing.sheet = None;
                            model.licensing.focus_main = true;
                            model.show_toast(message, false, cx);
                        } else {
                            model.licensing.notice = Some((message.into(), true));
                        }
                    }
                    Ok(Outcome::Pending) => {
                        model.licensing.notice = Some((
                            "Waiting for approval. Voltrus Tools updates as soon as the purchase is approved."
                                .into(),
                            false,
                        ));
                    }
                    Ok(Outcome::Cancelled) | Err(StoreError::Cancelled) => {}
                    Err(StoreError::Failed(message)) => {
                        model.licensing.notice = Some((message.into(), true));
                    }
                }
                cx.notify();
            },
        );
    }

    /// Restore Purchases: StoreKit syncs with the App Store, then, signed
    /// in, the subscriptions' signed (original) transactions go to this
    /// Voltrus account, which takes them over even when they were bought
    /// under another account, and `/me` is asked again. The message says
    /// what came of it.
    pub fn restore_purchases(&mut self, cx: &mut Context<Self>) {
        if self.licensing.busy.is_some() || self.licensing.uses_keys() {
            return;
        }
        if !self.licensing.live() {
            self.licensing.notice = Some(("A preview: nothing is restored.".into(), false));
            cx.notify();
            return;
        }
        self.licensing.busy = Some(Busy::Restore);
        self.licensing.notice = None;
        cx.notify();
        let account = self
            .licensing
            .account
            .clone()
            .filter(|_| self.licensing.user.is_some());
        off_thread(
            cx,
            move || {
                let restored = app_store::restore();
                let linked = match (&restored, &account) {
                    (Ok(snapshot), Some(account)) if !snapshot.transactions.is_empty() => {
                        let linked = account.link_transactions(&snapshot.transactions);
                        Some((linked, account.refresh()))
                    }
                    (Ok(_), Some(account)) => Some((Linked::default(), account.refresh())),
                    _ => None,
                };
                // AI Plus: the console's answer once the restored subscription is linked.
                let ai = match (&restored, &account) {
                    (Ok(snapshot), Some(account)) if snapshot.ai_plus.is_some() => {
                        account.assist_status().ok()
                    }
                    _ => None,
                };
                (restored, linked, ai)
            },
            |model, (restored, linked, ai), cx| {
                model.licensing.busy = None;
                match restored {
                    Ok(snapshot) => {
                        let found = snapshot.entitlements.store_pro.is_some();
                        let ai_found = snapshot.ai_plus.is_some();
                        if let Some(status) = ai {
                            model.assistant.status = Some(status);
                        }
                        model.licensing.cache.update(&snapshot);
                        if snapshot.prices != Prices::default() {
                            model.licensing.prices = snapshot.prices;
                        }
                        let mut refusal = None;
                        if let Some((report, refresh)) = linked {
                            refusal = report.refusal;
                            model.licensing.last_sync = Some(Instant::now());
                            model.take_refresh(refresh, cx);
                        }
                        model.recheck_licence(cx);
                        let email = model
                            .licensing
                            .user
                            .as_ref()
                            .map(|user| user.email.clone())
                            .filter(|email| !email.is_empty());
                        let (mut message, failed) = restore_message(
                            model.licensing.licence,
                            found,
                            email.as_deref(),
                            refusal,
                        );
                        if let Some(line) = ai_plus_restore_line(
                            ai_found,
                            model.licensing.user.is_some(),
                            model.ai_plus_active(),
                        ) {
                            message = if !failed && message.starts_with("No active subscription") {
                                line.to_owned()
                            } else {
                                format!("{message} {line}")
                            };
                        }
                        model.licensing.notice = Some((message.into(), failed));
                    }
                    Err(StoreError::Cancelled) => {}
                    Err(StoreError::Failed(message)) => {
                        model.licensing.notice = Some((message.into(), true));
                    }
                }
                cx.notify();
            },
        );
    }

    // ── Licence keys ────────────────────────────────────────────────────

    /// Licence-key builds: the user started the trial. It is kept in the
    /// cache and the Keychain marks, so it neither restarts nor stretches.
    fn start_trial_here(&mut self, cx: &mut Context<Self>) {
        let started = self.licensing.cache.start_trial(unix_now());
        self.recheck_licence(cx);
        let message = match self.licensing.licence {
            Licence::Trial { days_left, .. } if started => format!(
                "Your free trial has started: {} of every tool.",
                plural_days(days_left)
            ),
            Licence::Trial { days_left, .. } => {
                format!(
                    "Your free trial is running: {} left.",
                    plural_days(days_left)
                )
            }
            Licence::Unlocked => "Voltrus Tools is unlocked.".to_owned(),
            _ => format!(
                "Your free trial on {} has already ended.",
                vt_protocol::THIS_COMPUTER
            ),
        };
        if self.licensing.licence.pro_features() {
            self.licensing.sheet = None;
            self.licensing.focus_main = true;
            self.show_toast(message, false, cx);
        } else {
            self.licensing.notice = Some((message.into(), true));
        }
        cx.notify();
    }

    /// Activate the key in the field; with `relocate`, move it here from the
    /// Mac that holds it (asks once more first).
    pub fn activate_key(&mut self, relocate: bool, cx: &mut Context<Self>) {
        let licensing = &mut self.licensing;
        let Some(keys) = licensing.keys.clone() else {
            return;
        };
        if licensing.busy.is_some() || licensing.licence == Licence::Unlocked {
            return;
        }
        let busy = if relocate { Busy::Move } else { Busy::Activate };
        if relocate && licensing.confirm != Some(Busy::Move) {
            licensing.confirm = Some(Busy::Move);
            cx.notify();
            return;
        }
        let key = licensing.key_input.read(cx).value().trim().to_owned();
        licensing.busy = Some(busy);
        licensing.confirm = None;
        licensing.notice = None;
        cx.notify();
        off_thread(
            cx,
            move || keys.activate(&key, relocate),
            |model, result: Result<(), ActivateError>, cx| {
                let licensing = &mut model.licensing;
                licensing.busy = None;
                match result {
                    Ok(()) => {
                        licensing.seat_limit = false;
                        licensing.cache.entitlements.unlocked = true;
                        licensing
                            .key_input
                            .update(cx, |input, cx| input.set_text("", cx));
                        model.recheck_licence(cx);
                        model.licensing.sheet = None;
                        model.licensing.focus_main = true;
                        model.show_toast("Voltrus Tools is unlocked. Thank you!", false, cx);
                    }
                    Err(error) => {
                        licensing.seat_limit = error.seat_limit;
                        licensing.notice = Some((error.message.into(), true));
                    }
                }
                cx.notify();
            },
        );
    }

    /// Release this Mac's seat and forget the key (asks once more first).
    pub fn remove_key(&mut self, cx: &mut Context<Self>) {
        let licensing = &mut self.licensing;
        let Some(keys) = licensing.keys.clone() else {
            return;
        };
        if licensing.busy.is_some() {
            return;
        }
        if licensing.confirm != Some(Busy::RemoveKey) {
            licensing.confirm = Some(Busy::RemoveKey);
            cx.notify();
            return;
        }
        licensing.busy = Some(Busy::RemoveKey);
        licensing.confirm = None;
        licensing.notice = None;
        cx.notify();
        off_thread(
            cx,
            move || keys.remove(),
            |model, result: Result<(), String>, cx| {
                model.licensing.busy = None;
                match result {
                    Ok(()) => {
                        model.licensing.cache.entitlements.unlocked = false;
                        model.recheck_licence(cx);
                        model.licensing.notice = Some((
                            format!(
                                "The licence key was removed from {}. You can activate it \
                                 on another one.",
                                vt_protocol::THIS_COMPUTER
                            )
                            .into(),
                            false,
                        ));
                    }
                    Err(message) => model.licensing.notice = Some((message.into(), true)),
                }
                cx.notify();
            },
        );
    }

    /// Validate the saved key once per launch. Only the server's explicit
    /// "not valid" removes the unlock; offline it stays.
    fn validate_key(&mut self, cx: &mut Context<Self>) {
        let Some(keys) = self.licensing.keys.clone() else {
            return;
        };
        if !self.licensing.cache.entitlements.unlocked {
            return;
        }
        off_thread(
            cx,
            move || keys.status(),
            |model, valid, cx| {
                if valid {
                    return;
                }
                model.licensing.cache.entitlements.unlocked = false;
                model.recheck_licence(cx);
                model.show_toast(
                    format!(
                        "The licence server no longer accepts the licence key on {}, so it \
                         was removed. Activate it again, or write to support@voltrus.id.",
                        vt_protocol::THIS_COMPUTER
                    ),
                    true,
                    cx,
                );
            },
        );
    }

    /// Ask StoreKit for the current entitlements and prices. Offline or
    /// unavailable, the cached licence stays.
    fn refresh_licence(&mut self, cx: &mut Context<Self>) {
        off_thread(cx, app_store::snapshot, |model, result, cx| match result {
            Ok(snapshot) => model.take_snapshot(snapshot, cx),
            // StoreKit unavailable: still ask the account.
            Err(error) => {
                if std::mem::take(&mut model.licensing.link_after_sign_in) {
                    eprintln!("account: the App Store did not answer after the sign-in: {error}");
                }
                model.sync_account(Vec::new(), cx);
            }
        });
    }

    /// Take StoreKit's answer, then link its subscriptions to the account
    /// and ask the account.
    fn take_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        self.licensing.cache.update(&snapshot);
        if snapshot.prices != Prices::default() {
            self.licensing.prices = snapshot.prices;
            cx.notify();
        }
        self.recheck_licence(cx);
        if std::mem::take(&mut self.licensing.link_after_sign_in)
            && snapshot.transactions.is_empty()
        {
            eprintln!("account: no App Store subscription to link after the sign-in");
        }
        self.sync_account(snapshot.transactions, cx);
    }

    /// Another copy of Voltrus Tools on this Mac (the direct download beside
    /// the App Store build, or the other way round) signed in through the
    /// Keychain they share while this one was signed out: take the account
    /// now, and in the App Store build link StoreKit's subscriptions to it
    /// (a subscription bought before signing in), instead of at the next
    /// launch. Called when the window becomes active, which is how the user
    /// comes back from the other copy: one Keychain read per activation while
    /// signed out here, nothing while signed in, no polling.
    pub(super) fn adopt_shared_sign_in(&mut self, cx: &mut Context<Self>) {
        let licensing = &self.licensing;
        if !licensing.live()
            || licensing.user.is_some()
            || licensing.busy.is_some()
            || licensing.adopting
        {
            return;
        }
        let Some(account) = licensing.account.clone() else {
            return;
        };
        self.licensing.adopting = true;
        off_thread(
            cx,
            move || account.adopt_shared_sign_in(app_store::snapshot),
            |model, adopted, cx| {
                model.licensing.adopting = false;
                let Some(adopted) = adopted else {
                    return;
                };
                // Signed in here meanwhile: that sign-in has its own answer.
                if model.licensing.user.is_some() || model.licensing.busy.is_some() {
                    return;
                }
                if let Some(snapshot) = &adopted.snapshot {
                    model.licensing.cache.update(snapshot);
                    if snapshot.prices != Prices::default() {
                        model.licensing.prices = snapshot.prices.clone();
                    }
                }
                if adopted.refresh == Refresh::SignedOut {
                    // The other copy's session is already over.
                    model.recheck_licence(cx);
                    cx.notify();
                    return;
                }
                let entitlement = model
                    .licensing
                    .with_kept_fallback(adopted.state.entitlement);
                model.licensing.cache.set_account(entitlement);
                model.licensing.user = Some(adopted.state);
                model.licensing.last_sync = Some(Instant::now());
                model.recheck_licence(cx);
                model.take_refresh(adopted.refresh, cx);
                if let Some(message) = adopted.linked.refusal
                    && !std::mem::replace(&mut model.licensing.link_refusal_shown, true)
                {
                    model.show_toast(message, true, cx);
                }
            },
        );
    }

    /// Licence-key builds: read Pro's prices from the console and cache
    /// them. Offline the cached ones (or none) stay.
    fn refresh_prices(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self
            .licensing
            .cache_path
            .as_deref()
            .and_then(|path| path.parent())
            .map(PathBuf::from)
        else {
            return;
        };
        off_thread(
            cx,
            move || {
                let json = vt_store::pricing::fetch()?;
                let plans = Plans::parse(&json)?;
                if let Err(error) = Plans::save(&dir, &json) {
                    eprintln!("prices: {error}");
                }
                Ok::<_, String>(plans)
            },
            |model, result, cx| match result {
                Ok(plans) => {
                    model.licensing.prices = plans.prices();
                    cx.notify();
                }
                Err(error) => eprintln!("prices: {error}"),
            },
        );
    }

    /// Judge the cached entitlements at the current time, and save them.
    fn recheck_licence(&mut self, cx: &mut Context<Self>) {
        if !self.licensing.live() {
            return;
        }
        let licence = self.licensing.cache.licence(unix_now());
        let had_cloud = self.licensing.cloud;
        self.licensing.cloud = self
            .licensing
            .cache
            .entitlements
            .cloud_services(self.licensing.cache.high_water);
        if had_cloud != self.licensing.cloud {
            // Renewed: sync resumes with the full list. Lapsed: the sidebar
            // shows sync off and team connections read-only.
            if !self.licensing.cloud {
                self.remote.lock();
            }
            self.request_sync(true, cx);
            cx.notify();
        }
        if let Some(path) = &self.licensing.cache_path {
            // Unsaved, the licence is still right this session; the next
            // check tries again.
            let _ = self.licensing.cache.save(path);
        }
        self.apply_licence(licence, cx);
    }

    /// Adopt `licence`. When it drops to Community (the trial or Pro
    /// ended), running sessions Community lacks stop, the free clients keep
    /// running, and the Pro sheet says so.
    pub(crate) fn apply_licence(&mut self, licence: Licence, cx: &mut Context<Self>) {
        if self.licensing.licence == licence {
            return;
        }
        let had_pro = self.licensing.licence.pro_features();
        self.licensing.licence = licence;
        self.licensing.gate.set_open(licence.pro_features());
        if had_pro && !licence.pro_features() {
            let locked: Vec<ConnectionId> = self
                .live
                .iter()
                .filter(|(_, live)| live.session.is_some())
                .map(|(connection, _)| *connection)
                .filter(|connection| {
                    self.workspace
                        .connection(*connection)
                        .is_none_or(|saved| !is_free(saved.spec.protocol(), saved.spec.role()))
                })
                .collect();
            for connection in locked {
                self.stop(connection);
            }
            self.open_licence_sheet(Sheet::Unlock, cx);
        }
        cx.notify();
    }

    /// Show a fixed licence (`--licence-preview`); see [`Preview`].
    pub fn preview_licence(
        &mut self,
        preview: Preview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const DAY: i64 = 86_400;
        // Like demo runs: the dark house theme, whatever the system says, so
        // screenshots are comparable.
        self.workspace.ui.appearance = Appearance::Dark;
        self.apply_theme(window, cx);
        let licensing = &mut self.licensing;
        licensing.preview = true;
        // Prices are never built in: a preview shows the console's answer
        // saved at `VOLTRUS_TOOLS_PRICES` (the screenshot script fetches it),
        // else the plans without a number, as offline.
        licensing.prices = std::env::var_os("VOLTRUS_TOOLS_PRICES")
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|json| Plans::parse(&json).ok())
            .map(|plans| plans.prices())
            .unwrap_or_default();
        let trial = Licence::Trial {
            ends: unix_now() + 9 * DAY - 3600,
            days_left: 9,
        };
        match preview {
            Preview::NotStarted => {
                self.apply_licence(Licence::NotStarted, cx);
                self.open_licence_sheet(Sheet::Unlock, cx);
            }
            Preview::Trial => {
                self.apply_licence(trial, cx);
                self.start_demo_plant(cx);
            }
            Preview::Expired => {
                self.apply_licence(Licence::Expired, cx);
                self.open_licence_sheet(Sheet::Unlock, cx);
            }
            Preview::Upsell => {
                self.apply_licence(Licence::Expired, cx);
                self.close_licence_sheet(window, cx);
                self.open_licence_sheet(
                    Sheet::Upsell(Upsell::Protocol(Protocol::S7, Role::Client)),
                    cx,
                );
            }
            Preview::Unlocked => {
                self.apply_licence(Licence::Unlocked, cx);
                self.open_licence_sheet(Sheet::About, cx);
            }
            Preview::Gate => {
                self.apply_licence(trial, cx);
                let started = self.start_demo_plant(cx);
                self.apply_licence(Licence::Expired, cx);
                self.close_licence_sheet(window, cx);
                // The client keeps polling; the simulator, Pro, is refused.
                if let Some((_, simulator)) = started {
                    self.connect(simulator, cx);
                }
            }
            Preview::AiPlus => {
                let prices = std::env::var("VOLTRUS_TOOLS_AI_PLUS_PRICES").unwrap_or_default();
                let mut prices = prices.split('|').map(str::trim).filter(|p| !p.is_empty());
                self.licensing.prices.ai_plus_monthly = prices.next().map(str::to_owned);
                self.licensing.prices.ai_plus_yearly = prices.next().map(str::to_owned);
                self.licensing.user = Some(AccountState {
                    email: "you@example.com".to_owned(),
                    ..AccountState::default()
                });
                self.apply_licence(
                    Licence::Pro {
                        expires_at: Some(unix_now() + 200 * DAY),
                        source: ProSource::AppStore,
                        grace: false,
                    },
                    cx,
                );
                self.assistant.status = Some(vt_store::ai::AiStatus {
                    enabled: true,
                    plan_mode: Some("addon".to_owned()),
                    free_left: Some(0),
                    free_limit: Some(3),
                    capacity: true,
                    ..vt_store::ai::AiStatus::default()
                });
                self.open_licence_sheet(Sheet::AiPlus, cx);
            }
            Preview::Pro | Preview::Fallback => {
                let user = AccountState {
                    email: "you@example.com".to_owned(),
                    ..AccountState::default()
                };
                self.licensing.user = Some(user);
                let licence = if preview == Preview::Pro {
                    let pro = Pro {
                        expires_at: Some(unix_now() + 200 * DAY),
                        source: ProSource::Console,
                    };
                    Licence::Pro {
                        expires_at: pro.expires_at,
                        source: pro.source,
                        grace: false,
                    }
                } else {
                    Licence::Fallback {
                        cutoff: unix_now() - 30 * DAY,
                    }
                };
                self.apply_licence(licence, cx);
                self.open_licence_sheet(Sheet::Unlock, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use vt_protocol::{
        Dnp3Action, EnipDiscoverSpec, ModbusMasterSpec, Protocol, Role, SessionId, SessionSpec,
    };

    use super::*;

    fn open() -> EngineCommand {
        EngineCommand::Open {
            session: SessionId(1),
            spec: SessionSpec::ModbusMaster(ModbusMasterSpec::default()),
        }
    }

    fn open_s7(session: u64) -> EngineCommand {
        EngineCommand::Open {
            session: SessionId(session),
            spec: SessionSpec::S7Client(Default::default()),
        }
    }

    #[test]
    fn an_open_gate_admits_everything() {
        let gate = Gate::new(true);
        assert!(gate.admit(&open()));
        assert!(gate.admit(&open_s7(2)));
        assert_eq!(gate.take_refused(), None);
    }

    #[test]
    fn community_runs_the_free_clients_and_their_commands() {
        let gate = Gate::new(Licence::Expired.pro_features());
        // A Modbus client opens, writes and closes.
        assert!(gate.admit(&open()));
        assert!(gate.admit(&EngineCommand::Write {
            session: SessionId(1),
            point: 0,
            value: 1.0,
        }));
        assert!(gate.admit(&EngineCommand::Close {
            session: SessionId(1)
        }));
        assert_eq!(gate.take_refused(), None);
        // Once closed, the session id grants nothing.
        assert!(!gate.admit(&EngineCommand::Write {
            session: SessionId(1),
            point: 0,
            value: 1.0,
        }));
        assert_eq!(gate.take_refused(), Some(Upsell::Pro));
        // An OPC UA server's endpoints, for the free client's editor.
        assert!(gate.admit(&EngineCommand::Opcua {
            session: SessionId(9),
            request: vt_protocol::OpcuaRequest::Endpoints {
                url: "opc.tcp://localhost:4840".into(),
            },
        }));
    }

    #[test]
    fn community_refuses_pro_protocols_and_asks_to_upgrade() {
        let gate = Gate::new(Licence::Expired.pro_features());
        assert!(!gate.admit(&open_s7(3)));
        // The root view takes the refusal and opens the upsell, once.
        assert_eq!(
            gate.take_refused(),
            Some(Upsell::Protocol(Protocol::S7, Role::Client))
        );
        assert_eq!(gate.take_refused(), None);
        // Its later commands are refused too.
        assert!(!gate.admit(&EngineCommand::ReadS7Plc {
            session: SessionId(3)
        }));
        assert!(gate.take_refused().is_some());
        // Stopping is never refused, and doesn't ask to upgrade.
        assert!(gate.admit(&EngineCommand::Close {
            session: SessionId(3)
        }));
        assert!(gate.admit(&EngineCommand::Shutdown));
        // Neither is listing serial ports or CAN adapters for the editor.
        assert!(gate.admit(&EngineCommand::ListSerialPorts {
            session: SessionId(2)
        }));
        assert!(gate.admit(&EngineCommand::ListCanAdapters {
            session: SessionId(3)
        }));
        assert_eq!(gate.take_refused(), None);
    }

    #[test]
    fn free_sessions_opened_during_the_trial_keep_running_after_it() {
        let gate = Gate::new(true);
        assert!(gate.admit(&open()));
        assert!(gate.admit(&open_s7(2)));
        gate.set_open(Licence::Expired.pro_features());
        assert!(gate.admit(&EngineCommand::Write {
            session: SessionId(1),
            point: 0,
            value: 2.0,
        }));
        assert!(!gate.admit(&EngineCommand::ReadS7Plc {
            session: SessionId(2)
        }));
    }

    #[test]
    fn the_gated_engine_drops_refused_commands() {
        let (engine, _events) = vt_engine::start().unwrap();
        let gate = Rc::new(Gate::new(false));
        let gated = GatedEngine::new(engine, gate.clone(), Rc::default());
        assert!(!gated.send(open_s7(1)));
        assert!(gate.take_refused().is_some());
        assert!(gated.send(EngineCommand::Close {
            session: SessionId(1)
        }));
        // Upgrading opens the gate for the same engine.
        gate.set_open(Licence::Unlocked.pro_features());
        assert!(gated.send(open_s7(1)));
        assert!(gated.send(EngineCommand::Shutdown));
    }

    /// A session of `protocol` in `role`, or `None` where the protocol has no
    /// such role (BLE has no simulator). No wildcard: a new protocol doesn't
    /// compile here until it has its own arm, so the gate test below covers
    /// it.
    fn spec_for(protocol: Protocol, role: Role) -> Option<SessionSpec> {
        Some(match (protocol, role) {
            (Protocol::Modbus, Role::Client) => SessionSpec::ModbusMaster(Default::default()),
            (Protocol::Modbus, Role::Simulator) => SessionSpec::ModbusSlave(Default::default()),
            (Protocol::Mqtt, Role::Client) => SessionSpec::MqttClient(Default::default()),
            (Protocol::Mqtt, Role::Simulator) => SessionSpec::MqttBroker(Default::default()),
            (Protocol::Bacnet, Role::Client) => SessionSpec::BacnetClient(Default::default()),
            (Protocol::Bacnet, Role::Simulator) => SessionSpec::BacnetDevice(Default::default()),
            (Protocol::Dnp3, Role::Client) => SessionSpec::Dnp3Master(Default::default()),
            (Protocol::Dnp3, Role::Simulator) => SessionSpec::Dnp3Outstation(Default::default()),
            (Protocol::Enip, Role::Client) => SessionSpec::EnipClient(Default::default()),
            (Protocol::Enip, Role::Simulator) => SessionSpec::EnipAdapter(Default::default()),
            (Protocol::Serial, Role::Client) => SessionSpec::SerialMonitor(Default::default()),
            (Protocol::Serial, Role::Simulator) => SessionSpec::SerialDevice(Default::default()),
            (Protocol::S7, Role::Client) => SessionSpec::S7Client(Default::default()),
            (Protocol::S7, Role::Simulator) => SessionSpec::S7Server(Default::default()),
            (Protocol::Opcua, Role::Client) => SessionSpec::OpcuaClient(Default::default()),
            (Protocol::Opcua, Role::Simulator) => SessionSpec::OpcuaServer(Default::default()),
            (Protocol::Nats, Role::Client) => SessionSpec::NatsClient(Default::default()),
            (Protocol::Nats, Role::Simulator) => SessionSpec::NatsServer(Default::default()),
            (Protocol::Ble, Role::Client) => SessionSpec::BleClient(Default::default()),
            // The BLE demo's peripherals are simulated behind its adapter.
            (Protocol::Ble, Role::Simulator) => return None,
            (Protocol::Mtconnect, Role::Client) => SessionSpec::MtconnectClient(Default::default()),
            (Protocol::Mtconnect, Role::Simulator) => {
                SessionSpec::MtconnectAgent(Default::default())
            }
            (Protocol::Focas, Role::Client) => SessionSpec::FocasClient(Default::default()),
            (Protocol::Focas, Role::Simulator) => SessionSpec::FocasSimulator(Default::default()),
            (Protocol::SecsGem, Role::Client) => SessionSpec::SecsGemClient(Default::default()),
            (Protocol::SecsGem, Role::Simulator) => {
                SessionSpec::SecsGemSimulator(Default::default())
            }
            (Protocol::Can, Role::Client) => SessionSpec::CanClient(Default::default()),
            (Protocol::Can, Role::Simulator) => SessionSpec::CanSimulator(Default::default()),
            (Protocol::Cfx, Role::Client) => SessionSpec::CfxClient(Default::default()),
            (Protocol::Cfx, Role::Simulator) => SessionSpec::CfxSimulator(Default::default()),
            (Protocol::Historian, Role::Client) => {
                SessionSpec::HistorianClient(Box::new(vt_protocol::HistorianSpec::demo()))
            }
            // A historian is only ever read.
            (Protocol::Historian, Role::Simulator) => return None,
        })
    }

    fn every_protocol() -> Vec<Protocol> {
        Protocol::ALL.to_vec()
    }

    /// Community keeps exactly the Modbus, MQTT, OPC UA and historian clients; every
    /// simulator and every other protocol needs Pro (the trial, the
    /// fallback, the old unlock).
    #[test]
    fn community_has_the_free_clients_and_pro_has_everything() {
        let community = Gate::new(Licence::Expired.pro_features());
        let unlocked = Gate::new(Licence::Unlocked.pro_features());
        for protocol in every_protocol() {
            for role in [Role::Client, Role::Simulator] {
                let Some(spec) = spec_for(protocol, role) else {
                    continue;
                };
                assert_eq!((spec.protocol(), spec.role()), (protocol, role));
                let free = matches!(
                    (protocol, role),
                    (
                        Protocol::Modbus | Protocol::Mqtt | Protocol::Opcua | Protocol::Historian,
                        Role::Client
                    )
                );
                assert_eq!(is_free(protocol, role), free, "{protocol:?} {role:?}");
                assert_eq!(
                    feature_of(protocol, role) == Feature::FreeClient,
                    free,
                    "{protocol:?} {role:?}"
                );
                let open = EngineCommand::Open {
                    session: SessionId(1),
                    spec,
                };
                assert_eq!(
                    community.admit(&open),
                    free,
                    "{protocol:?} {role:?} in Community"
                );
                assert_eq!(
                    community.take_refused(),
                    (!free).then_some(Upsell::Protocol(protocol, role)),
                    "{protocol:?} {role:?} didn't ask to upgrade"
                );
                assert!(
                    unlocked.admit(&open),
                    "{protocol:?} {role:?} refused when unlocked"
                );
            }
        }
    }

    /// Modbus client, S7 client and a simulator in each licence state.
    #[test]
    fn the_matrix_holds_in_the_app() {
        let cutoff = 1_800_000_000;
        for (licence, pro) in [
            (Licence::NotStarted, false),
            (Licence::Expired, false),
            (
                Licence::Trial {
                    ends: cutoff,
                    days_left: 3,
                },
                true,
            ),
            (
                Licence::Pro {
                    expires_at: None,
                    source: ProSource::Console,
                    grace: false,
                },
                true,
            ),
            (Licence::Fallback { cutoff }, true),
            (Licence::Unlocked, true),
            (Licence::Unrestricted, true),
        ] {
            assert!(
                licence.allows(feature_of(Protocol::Modbus, Role::Client)),
                "{licence:?}"
            );
            assert_eq!(
                licence.allows(feature_of(Protocol::S7, Role::Client)),
                pro,
                "{licence:?}"
            );
            assert_eq!(
                licence.allows(feature_of(Protocol::Modbus, Role::Simulator)),
                pro,
                "{licence:?}"
            );
            assert_eq!(licence.allows(Feature::DemoPlant), pro, "{licence:?}");
            // A historian opens in every state; its limits lift with Pro.
            assert!(
                licence.allows(feature_of(Protocol::Historian, Role::Client)),
                "{licence:?}"
            );
            assert_eq!(licence.allows(Feature::HistorianPro), pro, "{licence:?}");
            // Browsing the register library is free; adding from it needs an
            // active subscription or the trial (a cloud feature: not the
            // fallback licence or the old unlock).
            assert_eq!(
                licence.allows(Feature::RegisterLibrary),
                pro && !matches!(licence, Licence::Fallback { .. } | Licence::Unlocked),
                "{licence:?}"
            );
        }
    }

    /// Community's historian: three tags from the last seven days, no export; Pro has neither
    /// limit. Sessions of other protocols get no historian requests through in Community.
    #[test]
    fn community_historians_keep_to_their_limits() {
        use super::super::historian::{COMMUNITY_SPAN_MS, HistorianLimit, wall_ms};
        use vt_protocol::{HistorianReadMode, HistorianRequest, HistorianTag, HistorianType};
        let tag = |n: usize| HistorianTag {
            key: n.to_string(),
            path: format!("t{n}"),
            data_type: HistorianType::Float,
            unit: None,
            source: None,
            retired: false,
        };
        let read = |tags: usize, back_ms: i64| EngineCommand::Historian {
            session: SessionId(1),
            request: HistorianRequest::Read {
                id: 1,
                tags: (0..tags).map(tag).collect(),
                start_ms: wall_ms() - back_ms,
                end_ms: wall_ms(),
                mode: HistorianReadMode::Buckets { max: 100 },
            },
        };
        let export = EngineCommand::Historian {
            session: SessionId(1),
            request: HistorianRequest::Export {
                id: 2,
                tags: vec![tag(0)],
                start_ms: 0,
                end_ms: 1,
                mode: HistorianReadMode::Raw {
                    seed: false,
                    row_cap: None,
                },
                path: "/tmp/x.csv".into(),
                zone: None,
            },
        };
        let open = EngineCommand::Open {
            session: SessionId(1),
            spec: spec_for(Protocol::Historian, Role::Client).expect("spec"),
        };
        let community = Gate::new(Licence::Expired.pro_features());
        assert!(community.admit(&open));
        assert!(community.admit(&read(3, 3_600_000)));
        assert!(!community.admit(&read(4, 3_600_000)));
        assert_eq!(
            community.take_refused(),
            Some(Upsell::Historian(HistorianLimit::Tags))
        );
        assert!(!community.admit(&read(1, COMMUNITY_SPAN_MS + 3_600_000)));
        assert_eq!(
            community.take_refused(),
            Some(Upsell::Historian(HistorianLimit::Range))
        );
        assert!(!community.admit(&export));
        assert_eq!(
            community.take_refused(),
            Some(Upsell::Historian(HistorianLimit::Export))
        );
        // "Test connection" needs no session.
        assert!(community.admit(&EngineCommand::Historian {
            session: SessionId(9),
            request: HistorianRequest::Probe {
                spec: Box::new(vt_protocol::HistorianSpec::demo()),
            },
        }));
        let pro = Gate::new(Licence::Unlocked.pro_features());
        assert!(pro.admit(&open));
        assert!(pro.admit(&read(16, 30 * 86_400_000)));
        assert!(pro.admit(&export));
    }

    /// App Review 5.1.1(v): Pro is bought signed out without a sign-in;
    /// AI Plus, which runs on our servers for an account, still asks first.
    #[test]
    fn pro_is_bought_signed_out_and_ai_plus_asks_to_sign_in() {
        for product in vt_store::SUBSCRIPTIONS {
            assert_eq!(purchase_step(product, None), PurchaseStep::Buy(None));
        }
        for product in vt_store::AI_PLUS {
            assert_eq!(purchase_step(product, None), PurchaseStep::SignIn);
        }
        // Signed in: bound to the account with its token.
        let user = AccountState {
            email: "b@plant.example".into(),
            app_account_token: Some("0b0c3d2e-0000-4000-8000-000000000001".into()),
            ..AccountState::default()
        };
        let bound = PurchaseStep::Buy(user.app_account_token.clone());
        assert_eq!(purchase_step(PRO_YEARLY, Some(&user)), bound);
        assert_eq!(purchase_step(vt_store::AI_PLUS_YEARLY, Some(&user)), bound);
        // Signed in, `/me` not answered yet: Pro is still bought (linked
        // afterwards); AI Plus waits for the token.
        let unconfirmed = AccountState::default();
        assert_eq!(
            purchase_step(PRO_MONTHLY, Some(&unconfirmed)),
            PurchaseStep::Buy(None)
        );
        assert_eq!(
            purchase_step(vt_store::AI_PLUS_MONTHLY, Some(&unconfirmed)),
            PurchaseStep::NoToken
        );
    }

    /// A Pro subscription StoreKit verified unlocks Pro with no Voltrus
    /// account, and still does after a restart (the cache file, then
    /// StoreKit's current entitlements); a sign-out keeps it.
    /// The Keychain, in memory, for tests that save and reload the cache.
    #[derive(Default)]
    struct MemoryMarks(Cell<Option<vt_store::Marks>>);

    impl vt_store::MarkStore for MemoryMarks {
        fn read(&self) -> Option<vt_store::Marks> {
            self.0.get()
        }

        fn write(&self, marks: vt_store::Marks) -> std::io::Result<()> {
            self.0.set(Some(marks));
            Ok(())
        }
    }

    #[test]
    fn a_signed_out_store_purchase_unlocks_pro_and_survives_a_restart() {
        let now = 1_800_000_000;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("licence.json");
        let mut cache = Cache::default();
        cache.purchased(PRO_YEARLY, now, Some(now + 365 * 86_400));
        assert!(matches!(
            cache.licence(now),
            Licence::Pro {
                source: ProSource::StoreKit,
                grace: false,
                ..
            }
        ));
        // The real Keychain blocks on a headless macOS runner: keep the marks in memory.
        let marks = MemoryMarks::default();
        cache.save_with(&path, &marks).unwrap();
        let mut relaunched = Cache::load_with(&path, &marks);
        relaunched.set_account(AccountEntitlement::default());
        assert!(relaunched.licence(now + 86_400).pro_features());
        // StoreKit's answer at launch still has the subscription.
        let mut answer = Snapshot::default();
        answer.entitlements.store_pro = Some(now + 365 * 86_400);
        relaunched.update(&answer);
        assert!(relaunched.licence(now + 86_400).paid());
        assert!(relaunched.entitlements.cloud_services(now + 86_400));
    }

    #[test]
    fn restore_explains_what_it_found() {
        let pro = Licence::Pro {
            expires_at: None,
            source: ProSource::AppStore,
            grace: false,
        };
        assert_eq!(
            restore_message(pro, true, Some("b@plant.example"), None),
            (
                "Restored: Voltrus Tools Pro is active on b@plant.example.".to_owned(),
                false
            )
        );
        let (refused, failed) =
            restore_message(Licence::Expired, true, None, Some("moved".to_owned()));
        assert!(failed && refused == "moved");
        assert!(
            restore_message(Licence::Expired, false, None, None)
                .0
                .starts_with("No active subscription")
        );
    }

    /// Commands of sessions Community didn't open (Pro protocols) are
    /// refused.
    #[test]
    fn protocol_commands_are_refused_in_community() {
        let gate = Gate::new(Licence::Expired.pro_features());
        let session = SessionId(1);
        for command in [
            EngineCommand::Dnp3 {
                session,
                action: Dnp3Action::IntegrityPoll,
            },
            EngineCommand::DiscoverEnip {
                session,
                spec: EnipDiscoverSpec {
                    broadcast_port: None,
                    directed: vec!["127.0.0.1:44818".into()],
                    wait_ms: 100,
                },
            },
            EngineCommand::SerialSend {
                session,
                bytes: b"AT\r\n".to_vec(),
            },
            EngineCommand::SerialLog {
                session,
                path: Some("/tmp/log.csv".into()),
            },
            EngineCommand::ReadS7Plc { session },
            EngineCommand::Relinquish { session, point: 0 },
            EngineCommand::Nats {
                session,
                request: vt_protocol::NatsRequest::Streams,
            },
            EngineCommand::ScanBle {
                session,
                spec: vt_protocol::BleScanSpec {
                    adapter: vt_protocol::BleAdapter::Simulated,
                    duration_ms: 1000,
                },
            },
            EngineCommand::Ble {
                session,
                request: vt_protocol::BleRequest::Read { point: 0 },
            },
            EngineCommand::Opcua {
                session,
                request: vt_protocol::OpcuaRequest::Browse {
                    node_id: "Objects".into(),
                },
            },
            EngineCommand::Can {
                session,
                request: vt_protocol::CanRequest::Send {
                    id: 0x123,
                    extended: false,
                    fd: false,
                    data: vec![1, 2],
                },
            },
        ] {
            assert!(!gate.admit(&command), "{command:?} passed in Community");
            assert!(gate.take_refused().is_some());
        }
    }

    /// An OPC UA inventory export is part of the free OPC UA client: Community runs it.
    #[test]
    fn opcua_inventory_exports_are_free() {
        let export = EngineCommand::OpcuaInventory {
            session: SessionId(5),
            spec: vt_protocol::OpcuaInventorySpec {
                client: vt_protocol::OpcuaClientSpec::default(),
                root: String::new(),
                max_depth: 16,
                max_nodes: 50_000,
                path: "plant.csv".into(),
            },
        };
        let community = Gate::new(Licence::Expired.pro_features());
        assert!(community.admit(&export));
        assert_eq!(community.take_refused(), None);
    }

    /// The network scan is Pro, even for the free clients' protocols: Community gets its own
    /// upsell; Pro and the trial scan.
    #[test]
    fn the_network_scan_is_pro() {
        let scan = EngineCommand::ScanNetwork {
            session: SessionId(4),
            spec: vt_protocol::ScanSpec {
                range: "127.0.0.1".into(),
                probes: vec![vt_protocol::ScanProbe::standard(
                    vt_protocol::ScanProtocol::Modbus,
                )],
                rate_per_s: 50,
                timeout_ms: 800,
            },
        };
        let community = Gate::new(Licence::Expired.pro_features());
        assert!(!community.admit(&scan));
        assert_eq!(community.take_refused(), Some(Upsell::NetworkScan));
        assert!(!Licence::Expired.allows(Feature::NetworkScan));
        // Stopping it always passes.
        assert!(community.admit(&EngineCommand::Close {
            session: SessionId(4)
        }));
        let trial = Licence::Trial {
            ends: 0,
            days_left: 3,
        };
        assert!(Gate::new(trial.pro_features()).admit(&scan));
        assert!(trial.allows(Feature::NetworkScan));
    }

    #[test]
    fn restore_explains_ai_plus() {
        assert_eq!(ai_plus_restore_line(false, true, false), None);
        assert!(
            ai_plus_restore_line(true, false, false).is_some_and(|line| line.contains("sign in"))
        );
        assert_eq!(
            ai_plus_restore_line(true, true, true),
            Some("Restored: AI Plus is active.")
        );
        assert!(
            ai_plus_restore_line(true, true, false)
                .is_some_and(|line| line.contains("Check again"))
        );
    }

    #[test]
    fn previews_parse_and_store_builds_start_locked() {
        for name in Preview::NAMES {
            assert!(Preview::parse(name).is_some(), "{name}");
        }
        assert_eq!(Preview::parse("free"), None);
        assert!(!Licence::NotStarted.pro_features());
        assert!(Licence::NotStarted.allows(Feature::FreeClient));
    }
}
