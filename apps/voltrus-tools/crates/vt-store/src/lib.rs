//! Licensing for Voltrus Tools, without UI.
//!
//! - Source and GitHub builds (no feature): everything is unlocked, nothing is
//!   sold ([`Licence::Unrestricted`]).
//! - Sold builds (Mac App Store, `store`; direct download, `license`) have
//!   three tiers:
//!   - **Community**, always free, no sign-in, commercial use allowed: the
//!     Modbus (TCP and RTU), MQTT and OPC UA clients, and the historian
//!     within Community's limits ([`Feature::FreeClient`]).
//!   - **Pro** (and Team seats), a monthly or yearly subscription: every
//!     simulator, every other protocol, the demo plants and the Pro services.
//!     It is the Voltrus Connect entitlement of the user's Voltrus account
//!     ([`account`], `GET /api/connect/me`); the App Store build also sells
//!     it as auto-renewable subscriptions ([`PRO_MONTHLY`], [`PRO_YEARLY`])
//!     and trusts StoreKit's verified entitlement at once.
//!   - A **14-day trial** of Pro: the free "14-day Trial" in-app item in store
//!     builds (its purchase date starts it), started on this Mac in licence
//!     builds ([`Cache::start_trial`]). When it ends the app drops to
//!     Community; nothing turns read-only.
//! - After 12 paid months the account earns a permanent fallback licence:
//!   builds released on or before its cutoff ([`BUILD_TIME`]) keep every
//!   local Pro feature after the subscription lapses, offline and for good.
//!   Cloud services (sync, team sharing, AI register mapping) are never
//!   covered by the fallback or Community: they need an active subscription
//!   or Team seat ([`Entitlements::cloud_services`]).
//! - The old one-time unlock (App Store item or `VOLTRUS-TOOLS` key) is no
//!   longer sold; owned ones keep every local feature for good.
//!
//! [`Licence::evaluate`] turns the verified entitlements and the time into the
//! licence; [`Cache`] keeps the last verified entitlements on disk so the app
//! knows its licence offline and at once on launch, and keeps the latest time
//! the Mac has seen so turning the clock back never extends a trial. The
//! clock floor and the trial's start are also kept in a [`MarkStore`] (the
//! Keychain in store and licence builds), so deleting the cache file doesn't
//! reset them. [`app_store`] talks to StoreKit 2 in store builds; elsewhere it
//! sells nothing. [`pricing`] reads the plans' prices from the console for
//! the direct download.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};

#[cfg(all(feature = "store", feature = "license"))]
compile_error!(
    "the `store` (App Store) and `license` (licence key) features are different ways to sell Voltrus Tools; enable one"
);

pub mod account;
pub mod ai;
pub mod app_store;
pub mod cloud;
pub mod commissioning;
pub mod connection_vault;
#[cfg(any(test, windows))]
mod credentials;
pub mod library;
pub mod license;
pub mod local;
pub mod ping;
pub mod pricing;
pub mod remote;
#[cfg(feature = "connect")]
pub mod signed;
#[cfg(not(feature = "store"))]
pub mod update_check;

/// The free "14-day Trial" non-consumable: buying it starts the trial.
pub const TRIAL_PRODUCT: &str = "com.joyodigitama.voltrustools.trial14";
/// The one-time unlock, a non-consumable. No longer offered, honoured for
/// good.
pub const UNLOCK_PRODUCT: &str = "com.joyodigitama.voltrustools.unlock";
/// Voltrus Tools Pro, monthly: an auto-renewable subscription.
pub const PRO_MONTHLY: &str = "com.joyodigitama.voltrustools.connect.monthly";
/// Voltrus Tools Pro, yearly, in the same subscription group.
pub const PRO_YEARLY: &str = "com.joyodigitama.voltrustools.connect.yearly";
pub const SUBSCRIPTIONS: [&str; 2] = [PRO_MONTHLY, PRO_YEARLY];
/// AI Plus, monthly: the per-seat AI add-on, an auto-renewable subscription
/// in its own group ("Voltrus Tools AI Plus"), so it is held beside Pro. It
/// grants the account's `ai_plus` (the console decides), never Pro.
pub const AI_PLUS_MONTHLY: &str = "com.joyodigitama.voltrustools.aiplus.monthly";
/// AI Plus, yearly, in the AI Plus group.
pub const AI_PLUS_YEARLY: &str = "com.joyodigitama.voltrustools.aiplus.yearly";
pub const AI_PLUS: [&str; 2] = [AI_PLUS_MONTHLY, AI_PLUS_YEARLY];
pub const PRODUCTS: [&str; 6] = [
    TRIAL_PRODUCT,
    UNLOCK_PRODUCT,
    PRO_MONTHLY,
    PRO_YEARLY,
    AI_PLUS_MONTHLY,
    AI_PLUS_YEARLY,
];

pub const TRIAL_DAYS: i64 = 14;
const DAY: i64 = 86_400;
pub const TRIAL_SECONDS: i64 = TRIAL_DAYS * DAY;
/// How long Pro keeps working past its last known expiry while the server
/// (or StoreKit) can't be asked.
pub const GRACE_DAYS: i64 = 7;
pub const GRACE_SECONDS: i64 = GRACE_DAYS * DAY;

/// When this build was released (Unix seconds): `VOLTRUS_TOOLS_BUILD_TIME`
/// from the release scripts, else the git commit time (see `build.rs`).
/// `None` when neither was known: then no fallback licence applies.
pub const BUILD_TIME: Option<i64> = parse_seconds(env!("VT_BUILD_TIME"));

const fn parse_seconds(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > 12 {
        return None;
    }
    let mut value: i64 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let digit = bytes[i];
        if !digit.is_ascii_digit() {
            return None;
        }
        value = value * 10 + (digit - b'0') as i64;
        i += 1;
    }
    Some(value)
}

/// "1 Jan 2027": the UTC calendar day of `seconds` (Unix), for "Pro until".
pub fn format_date(seconds: i64) -> String {
    // Howard Hinnant's days-to-civil algorithm.
    let days = seconds.div_euclid(DAY);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let name = usize::try_from(month - 1)
        .ok()
        .and_then(|index| MONTHS.get(index))
        .copied()
        .unwrap_or("?");
    format!("{day} {name} {year}")
}

/// Unix milliseconds (the Connect API's unit) to seconds.
pub const fn ms_to_seconds(ms: i64) -> i64 {
    ms.div_euclid(1000)
}

/// Whether this binary sells the app through the App Store.
pub const fn store_build() -> bool {
    cfg!(feature = "store")
}

/// Whether this binary is the Microsoft Store's MSIX: a `license` build
/// that never checks for updates (the Store installs them).
pub const fn ms_store_build() -> bool {
    cfg!(feature = "msstore")
}

/// Whether this binary is the direct download sold by licence key.
pub const fn license_build() -> bool {
    cfg!(feature = "license")
}

/// Whether this binary has a trial and sells an unlock at all (source builds
/// don't).
pub const fn sells() -> bool {
    store_build() || license_build()
}

/// Where an active Pro subscription comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProSource {
    /// Bought in the Voltrus console (or a console licence).
    Console,
    /// An App Store subscription linked to the account.
    AppStore,
    /// A Sandbox / TestFlight App Store subscription.
    AppStoreSandbox,
    /// A seat in a team pack the team's owner bought.
    TeamSeat,
    /// StoreKit's own verified entitlement on this Mac, not yet confirmed by
    /// the account.
    StoreKit,
    #[default]
    #[serde(other)]
    Other,
}

impl ProSource {
    /// `/me`'s `entitlement.source`.
    pub fn from_api(source: &str) -> Self {
        match source {
            "console" => Self::Console,
            "app_store" => Self::AppStore,
            "app_store_sandbox" => Self::AppStoreSandbox,
            "team_seat" => Self::TeamSeat,
            _ => Self::Other,
        }
    }
}

/// An active Pro subscription as last confirmed. Times are Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pro {
    /// When the paid period ends; `None` for a licence that never expires.
    pub expires_at: Option<i64>,
    pub source: ProSource,
}

impl Pro {
    /// The one that lasts longer.
    fn later(self, other: Self) -> Self {
        match (self.expires_at, other.expires_at) {
            (None, _) => self,
            (_, None) => other,
            (Some(a), Some(b)) if b > a => other,
            _ => self,
        }
    }
}

/// What the user's Voltrus account grants, from `GET /api/connect/me`. Kept
/// with the sign-in (Keychain on macOS), not in `licence.json`, so editing
/// the cache file can't forge it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountEntitlement {
    /// `None` when the account has no active subscription.
    #[serde(default)]
    pub pro: Option<Pro>,
    /// The perpetual fallback: builds released on or before this time (Unix
    /// seconds) work for good.
    #[serde(default)]
    pub fallback_cutoff: Option<i64>,
    /// The account's Pro counts only before this time (Unix seconds): the
    /// lease of the signed copy it was loaded from. `None` for a fresh `/me`
    /// answer.
    #[serde(default)]
    pub lease_until: Option<i64>,
}

impl AccountEntitlement {
    /// With the fallback cutoff `kept` on this Mac from an earlier sign-in
    /// ([`account::Account::kept_fallback`]): the later of the two wins, so
    /// a session the server ended (or a sign-out) never takes the permanent
    /// fallback away.
    #[must_use]
    pub fn keep_fallback(mut self, kept: Option<i64>) -> Self {
        self.fallback_cutoff = match (self.fallback_cutoff, kept) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        self
    }
}

/// What this Mac's user owns. Times are Unix seconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entitlements {
    /// The legacy one-time unlock (App Store item or licence key).
    pub unlocked: bool,
    /// Original purchase date of the trial item: the trial's start.
    pub trial_started: Option<i64>,
    /// Store builds: the expiry of a Pro subscription StoreKit verified on
    /// this Mac, so a purchase unlocks at once even if the console is
    /// unreachable.
    #[serde(default)]
    pub store_pro: Option<i64>,
    /// From the Voltrus account; loaded from the sign-in's vault.
    #[serde(skip)]
    pub account: AccountEntitlement,
}

impl Entitlements {
    /// The longest-lasting Pro known at `now`: the account's (within its
    /// lease) or StoreKit's.
    pub fn pro_at(&self, now: i64) -> Option<Pro> {
        let leased = self.account.lease_until.is_none_or(|until| now < until);
        Self {
            account: AccountEntitlement {
                pro: self.account.pro.filter(|_| leased),
                ..self.account
            },
            ..*self
        }
        .pro()
    }

    /// Whether cloud services (profile sync, team sharing, AI register
    /// mapping) may be used at `now`: only with an active subscription or
    /// Team seat (the account's, within its lease, or StoreKit's), up to its
    /// expiry plus [`GRACE_DAYS`] while the renewal can't be confirmed.
    /// Never from the fallback licence, the legacy unlock, the trial or
    /// Community. The server checks again on every call.
    pub fn cloud_services(&self, now: i64) -> bool {
        self.pro_at(now).is_some_and(|pro| {
            pro.expires_at
                .is_none_or(|expires| now < expires.saturating_add(GRACE_SECONDS))
        })
    }

    /// The longest-lasting Pro known: the account's or StoreKit's.
    pub fn pro(&self) -> Option<Pro> {
        let store = self.store_pro.map(|expires| Pro {
            expires_at: Some(expires),
            source: ProSource::StoreKit,
        });
        match (self.account.pro, store) {
            (Some(account), Some(store)) => Some(account.later(store)),
            (account, store) => account.or(store),
        }
    }
}

/// What a part of the app needs, for [`Licence::allows`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feature {
    /// A Modbus (TCP or RTU), MQTT or OPC UA client: Community, free for
    /// everyone, commercial use included.
    FreeClient,
    /// A client of any other protocol (S7, FANUC, MTConnect, SECS/GEM, BLE,
    /// CAN, BACnet, DNP3, EtherNet/IP, serial, NATS ...).
    ProClient,
    /// Any simulator, the Modbus, MQTT and OPC UA ones included.
    Simulator,
    /// "Start demo plant" and the protocols' demos (they run simulators).
    DemoPlant,
    /// The historian beyond Community's limits: more than 3 tags on a chart, history older than
    /// 7 days, CSV export, compare with live and saved tag sets. Opening a historian is free.
    HistorianPro,
    /// The `voltrus` command-line tool and its MCP server for AI agents
    /// (`vt-cli`): a Pro feature, whatever the protocol.
    Cli,
    /// The register library: checked device maps from voltrus.id added as a
    /// connection or as points. Browsing it is free; adding from it is one
    /// of Pro's cloud features, as the pricing page sells it: an active
    /// subscription or the trial, not the fallback licence or the old
    /// unlock.
    RegisterLibrary,
    /// The network scan: Modbus, S7, OPC UA, MQTT, EtherNet/IP and BACnet
    /// found on a range of addresses. Like the BACnet and EtherNet/IP device
    /// pickers it goes beyond Community's three clients, so it is Pro (the
    /// trial, the fallback licence and the old unlock included).
    NetworkScan,
    /// Comparing a drawing's I/O list with a connection's tags or a PLC tag table (the drift
    /// view and its CSV). Opening a drawing, its point list and its CSV are free; the drift is
    /// a local Pro feature (the trial, the fallback licence and the old unlock included).
    DrawingDrift,
}

impl Feature {
    /// Whether Community (no subscription) includes it.
    pub const fn free(self) -> bool {
        matches!(self, Self::FreeClient)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Licence {
    /// A source or GitHub build: everything works, nothing is sold.
    Unrestricted,
    /// Community, and the trial hasn't been started: it can be.
    NotStarted,
    Trial {
        /// Unix seconds.
        ends: i64,
        /// Whole days left, rounded up: 14 right after starting, 1 on the
        /// last day.
        days_left: i64,
    },
    /// Community after the trial: the free clients keep working.
    Expired,
    /// The legacy one-time unlock.
    Unlocked,
    /// Voltrus Tools Pro.
    Pro {
        /// Unix seconds; `None` never expires.
        expires_at: Option<i64>,
        source: ProSource,
        /// Past `expires_at` but within [`GRACE_DAYS`]: the renewal hasn't
        /// been confirmed yet (offline).
        grace: bool,
    },
    /// No subscription, but this build is covered by the account's
    /// perpetual fallback.
    Fallback {
        /// Unix seconds: builds released up to here.
        cutoff: i64,
    },
}

impl Licence {
    /// The licence at `now` (Unix seconds, already clock-checked by
    /// [`Cache::observe`]) for this build.
    pub fn evaluate(entitlements: &Entitlements, now: i64) -> Self {
        Self::evaluate_build(entitlements, now, BUILD_TIME)
    }

    /// [`Licence::evaluate`] for a build released at `build_time`.
    ///
    /// Every local Pro feature is on with the legacy unlock, the fallback
    /// licence (when `build_time` is on or before its cutoff: a lapsed
    /// subscriber keeps this build for good), an active Pro or Team
    /// subscription (until its expiry plus [`GRACE_DAYS`]) or the trial;
    /// otherwise the app is Community. The fallback and Pro unlock the same
    /// local features, so while both hold the licence shows Pro, whose
    /// cloud services the fallback doesn't cover.
    pub fn evaluate_build(entitlements: &Entitlements, now: i64, build_time: Option<i64>) -> Self {
        if entitlements.unlocked {
            return Self::Unlocked;
        }
        if let Some(pro) = entitlements.pro_at(now) {
            match pro.expires_at {
                None => {
                    return Self::Pro {
                        expires_at: None,
                        source: pro.source,
                        grace: false,
                    };
                }
                Some(expires) if now < expires.saturating_add(GRACE_SECONDS) => {
                    return Self::Pro {
                        expires_at: Some(expires),
                        source: pro.source,
                        grace: now >= expires,
                    };
                }
                Some(_) => {}
            }
        }
        if let (Some(cutoff), Some(built)) = (entitlements.account.fallback_cutoff, build_time)
            && built <= cutoff
        {
            return Self::Fallback { cutoff };
        }
        let Some(started) = entitlements.trial_started else {
            return Self::NotStarted;
        };
        let ends = started.saturating_add(TRIAL_SECONDS);
        // A clock behind the App Store's purchase time counts as the moment
        // of purchase: never more than the full trial.
        let now = now.max(started);
        if now < ends {
            Self::Trial {
                ends,
                days_left: (ends - now + DAY - 1) / DAY,
            }
        } else {
            Self::Expired
        }
    }

    /// Whether every local Pro feature is on: all protocols, simulators and
    /// demos. Without it the app is Community.
    pub fn pro_features(self) -> bool {
        matches!(
            self,
            Self::Unrestricted
                | Self::Trial { .. }
                | Self::Unlocked
                | Self::Pro { .. }
                | Self::Fallback { .. }
        )
    }

    /// Community: only the free clients work.
    pub fn community(self) -> bool {
        matches!(self, Self::NotStarted | Self::Expired)
    }

    /// Whether `feature` may be used.
    pub fn allows(self, feature: Feature) -> bool {
        if feature == Feature::RegisterLibrary {
            return matches!(
                self,
                Self::Unrestricted | Self::Trial { .. } | Self::Pro { .. }
            );
        }
        feature.free() || self.pro_features()
    }

    /// Whether the user has paid for this copy (Pro, the fallback or the old
    /// unlock): no paywall to show.
    pub fn paid(self) -> bool {
        matches!(
            self,
            Self::Unlocked | Self::Pro { .. } | Self::Fallback { .. }
        )
    }
}

/// The last verified entitlements, saved next to the workspace (inside the
/// app's container in the sandbox).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    pub entitlements: Entitlements,
    /// The latest time this Mac has seen, from its clock or from an App Store
    /// signature (Unix seconds). Turning the clock back stops here, so it
    /// neither extends the trial nor locks anyone out.
    pub high_water: i64,
}

impl Cache {
    /// The saved cache, merged with the marks in the Keychain (store builds);
    /// a missing or unreadable file is an empty one (the next StoreKit answer
    /// fills it).
    pub fn load(path: &Path) -> Self {
        Self::load_with(path, &SystemMarks)
    }

    /// The saved cache, merged with `marks`: the later clock floor and the
    /// earlier trial start win.
    ///
    /// A trial start StoreKit hasn't confirmed yet is never later than the
    /// latest time already seen, so a start forged into the future can't
    /// open a trial before StoreKit answers.
    pub fn load_with(path: &Path, marks: &impl MarkStore) -> Self {
        let mut cache: Self = fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if let Some(kept) = marks.read() {
            cache.merge(kept);
        }
        cache.entitlements.trial_started = cache
            .entitlements
            .trial_started
            .map(|started| started.min(cache.high_water));
        cache
    }

    /// Atomic: write a sibling, then rename. The marks go to the Keychain
    /// (store builds) too.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        self.save_with(path, &SystemMarks)
    }

    /// Like [`Cache::save`], keeping the marks in `marks`.
    pub fn save_with(&self, path: &Path, marks: &impl MarkStore) -> io::Result<()> {
        let mut kept = self.marks();
        if let Some(earlier) = marks.read() {
            kept.merge(earlier);
        }
        let marked = marks.write(kept);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let staging = path.with_extension("json.saving");
        let mut file = fs::File::create(&staging)?;
        file.write_all(&serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        file.sync_all()?;
        fs::rename(&staging, path)?;
        marked
    }

    /// What must outlive the cache file.
    pub fn marks(&self) -> Marks {
        Marks {
            high_water: self.high_water,
            trial_started: self.entitlements.trial_started,
        }
    }

    fn merge(&mut self, kept: Marks) {
        let mut marks = self.marks();
        marks.merge(kept);
        self.high_water = marks.high_water;
        self.entitlements.trial_started = marks.trial_started;
    }

    /// Record the clock's `now` and return the time to judge the licence by:
    /// never earlier than any time seen before.
    pub fn observe(&mut self, now: i64) -> i64 {
        self.high_water = self.high_water.max(now);
        self.high_water
    }

    /// The licence at the clock's `now`.
    pub fn licence(&mut self, now: i64) -> Licence {
        let now = self.observe(now);
        Licence::evaluate(&self.entitlements, now)
    }

    /// Take a fresh, verified StoreKit answer.
    ///
    /// The unlock follows StoreKit exactly (a refund locks again). A trial,
    /// once started on this Mac, stays started from its earliest known date:
    /// signing in with another Apple ID doesn't start it over. A start StoreKit
    /// doesn't confirm only ever means the trial was used, never a running
    /// one: the cache file can be edited.
    pub fn update(&mut self, fresh: &Snapshot) {
        if let Some(signed) = fresh.signed {
            self.observe(signed);
        }
        let trial_started = match (
            self.entitlements.trial_started,
            fresh.entitlements.trial_started,
        ) {
            (Some(cached), Some(fresh)) => Some(cached.min(fresh)),
            (None, fresh) => fresh,
            (Some(cached), None) => Some(cached.min(self.high_water.saturating_sub(TRIAL_SECONDS))),
        };
        self.entitlements = Entitlements {
            unlocked: fresh.entitlements.unlocked,
            trial_started,
            // StoreKit answers subscriptions from its on-device cache too, so
            // its answer is definitive: an expired or refunded one is gone.
            store_pro: fresh.entitlements.store_pro,
            account: self.entitlements.account,
        };
    }

    /// Take the Voltrus account's entitlement: a fresh `/me` answer, or the
    /// one saved with the sign-in at launch. Signing out passes the default.
    pub fn set_account(&mut self, account: AccountEntitlement) {
        self.entitlements.account = account;
    }

    /// Start the trial now, in builds without StoreKit (licence keys): the
    /// user asked for it. A trial already started on this Mac (in the cache
    /// or the Keychain marks) keeps its start, so asking again never
    /// restarts it. Returns whether this call started it.
    pub fn start_trial(&mut self, now: i64) -> bool {
        let now = self.observe(now);
        if self.entitlements.trial_started.is_some() {
            return false;
        }
        self.entitlements.trial_started = Some(now);
        true
    }

    /// A purchase StoreKit just verified. `expires` is a subscription's end.
    /// AI Plus changes nothing here: it isn't Pro, and the account says
    /// whether AI is on.
    pub fn purchased(&mut self, product: &str, original: i64, expires: Option<i64>) {
        if AI_PLUS.contains(&product) {
            return;
        }
        if SUBSCRIPTIONS.contains(&product) {
            if let Some(expires) = expires {
                self.entitlements.store_pro = Some(
                    self.entitlements
                        .store_pro
                        .map_or(expires, |known| known.max(expires)),
                );
            }
        } else if product == UNLOCK_PRODUCT {
            self.entitlements.unlocked = true;
        } else if product == TRIAL_PRODUCT {
            self.entitlements.trial_started = Some(
                self.entitlements
                    .trial_started
                    .map_or(original, |started| started.min(original)),
            );
        }
    }
}

/// What must outlive the cache file: deleting it and turning the clock back
/// must not reset the trial.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marks {
    /// The latest time this Mac has seen (Unix seconds).
    pub high_water: i64,
    /// The earliest trial start known on this Mac: the trial was used.
    pub trial_started: Option<i64>,
}

impl Marks {
    /// Keep the later clock floor and the earlier trial start.
    pub fn merge(&mut self, other: Self) {
        self.high_water = self.high_water.max(other.high_water);
        self.trial_started = match (self.trial_started, other.trial_started) {
            (Some(mine), Some(theirs)) => Some(mine.min(theirs)),
            (mine, theirs) => mine.or(theirs),
        };
    }
}

/// A second home for the [`Marks`], apart from the cache file.
pub trait MarkStore {
    /// The kept marks; `None` when there are none or they can't be read.
    fn read(&self) -> Option<Marks>;
    fn write(&self, marks: Marks) -> io::Result<()>;
}

/// The Keychain in store and licence builds for macOS, Windows Credential
/// Manager in licence builds for Windows; elsewhere nothing is sold, so
/// nothing is kept.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemMarks;

#[cfg(all(feature = "license", windows))]
fn windows_marks() -> credentials::CredentialStore<credentials::WindowsCredentials> {
    credentials::CredentialStore::new(credentials::MARKS_SERVICE, credentials::WindowsCredentials)
}

impl MarkStore for SystemMarks {
    fn read(&self) -> Option<Marks> {
        #[cfg(all(any(feature = "store", feature = "license"), target_os = "macos"))]
        {
            keychain::read()
        }
        #[cfg(all(feature = "license", windows))]
        {
            windows_marks().read()
        }
        #[cfg(not(any(
            all(any(feature = "store", feature = "license"), target_os = "macos"),
            all(feature = "license", windows)
        )))]
        {
            None
        }
    }

    fn write(&self, marks: Marks) -> io::Result<()> {
        #[cfg(all(any(feature = "store", feature = "license"), target_os = "macos"))]
        {
            keychain::write(marks)
        }
        #[cfg(all(feature = "license", windows))]
        {
            windows_marks().write(marks)
        }
        #[cfg(not(any(
            all(any(feature = "store", feature = "license"), target_os = "macos"),
            all(feature = "license", windows)
        )))]
        {
            let _ = marks;
            Ok(())
        }
    }
}

/// One generic-password item in the app's own Keychain (sandbox-safe: no
/// access group needed), holding the marks as JSON.
#[cfg(all(any(feature = "store", feature = "license"), target_os = "macos"))]
mod keychain {
    use std::io;

    use security_framework::passwords::{get_generic_password, set_generic_password};

    use crate::Marks;

    const SERVICE: &str = "com.joyodigitama.voltrus-tools.licence";
    const ACCOUNT: &str = "marks";

    pub fn read() -> Option<Marks> {
        get_generic_password(SERVICE, ACCOUNT)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    }

    pub fn write(marks: Marks) -> io::Result<()> {
        let bytes = serde_json::to_vec(&marks).map_err(io::Error::other)?;
        set_generic_password(SERVICE, ACCOUNT, &bytes).map_err(io::Error::other)
    }
}

/// Pro's prices, formatted for display, never built into the app: StoreKit's
/// `displayPrice` in the App Store's local currency in store builds, the
/// console's `GET /api/public/products` ([`pricing`]) in licence builds.
/// `None` while unknown (offline with nothing cached): the plan is then shown
/// without a number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prices {
    /// The free trial item ("Free"), store builds.
    pub trial: Option<String>,
    /// Pro, monthly: StoreKit's display price (shown per month) or the
    /// console's, per month and in rupiah too.
    pub monthly: Option<String>,
    pub yearly: Option<String>,
    /// Team seats, licence builds only (bought in the console).
    pub team: Option<String>,
    /// AI Plus, monthly and yearly: StoreKit's display price, store builds
    /// only (the direct download buys it in the console).
    pub ai_plus_monthly: Option<String>,
    pub ai_plus_yearly: Option<String>,
}

/// One StoreKit answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub entitlements: Entitlements,
    pub prices: Prices,
    /// The newest App Store signature time among the entitlements.
    pub signed: Option<i64>,
    /// The signed transactions (JWS) of the Pro and AI Plus subscriptions,
    /// to link to the Voltrus account (`POST
    /// /api/connect/app-store/transactions`).
    pub transactions: Vec<String>,
    /// The expiry of an AI Plus subscription StoreKit verified on this Mac.
    /// The account's `ai_plus` (from the console, once linked) is what
    /// unlocks AI; this only says a subscription was found.
    pub ai_plus: Option<i64>,
}

#[derive(Deserialize)]
struct BridgeSnapshot {
    #[serde(default)]
    entitlements: Vec<BridgeEntitlement>,
    #[serde(default)]
    prices: std::collections::HashMap<String, String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct BridgeEntitlement {
    product: String,
    original: i64,
    signed: i64,
    /// A subscription's expiry.
    #[serde(default)]
    expires: Option<i64>,
    /// `VerificationResult.jwsRepresentation`.
    #[serde(default)]
    jws: Option<String>,
}

impl Snapshot {
    /// Parse the bridge's answer (`vt_sk_snapshot` / `vt_sk_restore`).
    pub fn from_bridge(json: &str) -> Result<Self, StoreError> {
        let answer: BridgeSnapshot = serde_json::from_str(json)
            .map_err(|error| StoreError::Failed(format!("unreadable App Store answer: {error}")))?;
        match answer.error.as_deref() {
            Some("cancelled") => return Err(StoreError::Cancelled),
            Some(message) => return Err(StoreError::Failed(message.to_owned())),
            None => {}
        }
        let mut snapshot = Self {
            prices: Prices {
                trial: answer.prices.get(TRIAL_PRODUCT).cloned(),
                monthly: answer.prices.get(PRO_MONTHLY).cloned(),
                yearly: answer.prices.get(PRO_YEARLY).cloned(),
                team: None,
                ai_plus_monthly: answer.prices.get(AI_PLUS_MONTHLY).cloned(),
                ai_plus_yearly: answer.prices.get(AI_PLUS_YEARLY).cloned(),
            },
            ..Self::default()
        };
        for owned in answer.entitlements {
            if SUBSCRIPTIONS.contains(&owned.product.as_str()) {
                let Some(expires) = owned.expires else {
                    continue;
                };
                snapshot.entitlements.store_pro = Some(
                    snapshot
                        .entitlements
                        .store_pro
                        .map_or(expires, |known| known.max(expires)),
                );
                if let Some(jws) = owned.jws {
                    snapshot.transactions.push(jws);
                }
            } else if AI_PLUS.contains(&owned.product.as_str()) {
                let Some(expires) = owned.expires else {
                    continue;
                };
                snapshot.ai_plus =
                    Some(snapshot.ai_plus.map_or(expires, |known| known.max(expires)));
                if let Some(jws) = owned.jws {
                    snapshot.transactions.push(jws);
                }
            } else if owned.product == UNLOCK_PRODUCT {
                snapshot.entitlements.unlocked = true;
            } else if owned.product == TRIAL_PRODUCT {
                snapshot.entitlements.trial_started = Some(
                    snapshot
                        .entitlements
                        .trial_started
                        .map_or(owned.original, |started| started.min(owned.original)),
                );
            } else {
                continue;
            }
            snapshot.signed = Some(
                snapshot
                    .signed
                    .map_or(owned.signed, |s| s.max(owned.signed)),
            );
        }
        Ok(snapshot)
    }
}

/// How a purchase ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Verified; `original` is the item's first purchase date (Unix seconds).
    Purchased {
        original: i64,
        /// A subscription's expiry.
        expires: Option<i64>,
        /// The signed transaction, to link to the Voltrus account.
        jws: Option<String>,
    },
    /// Waiting for approval (Ask to Buy); it arrives later as an update.
    Pending,
    Cancelled,
}

#[derive(Deserialize)]
struct BridgePurchase {
    result: String,
    original: Option<i64>,
    #[serde(default)]
    expires: Option<i64>,
    #[serde(default)]
    jws: Option<String>,
    message: Option<String>,
}

impl Outcome {
    /// Parse the bridge's answer to `vt_sk_purchase`.
    pub fn from_bridge(json: &str) -> Result<Self, StoreError> {
        let answer: BridgePurchase = serde_json::from_str(json)
            .map_err(|error| StoreError::Failed(format!("unreadable App Store answer: {error}")))?;
        match (answer.result.as_str(), answer.original) {
            ("purchased", Some(original)) => Ok(Self::Purchased {
                original,
                expires: answer.expires,
                jws: answer.jws,
            }),
            ("pending", _) => Ok(Self::Pending),
            ("cancelled", _) => Ok(Self::Cancelled),
            _ => Err(StoreError::Failed(answer.message.unwrap_or_else(|| {
                "The App Store didn't complete the purchase.".to_owned()
            }))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The user dismissed the App Store's sign-in or confirmation.
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Cancelled."),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StoreError {}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_790_000_000;

    fn trial(started: i64) -> Entitlements {
        Entitlements {
            trial_started: Some(started),
            ..Entitlements::default()
        }
    }

    /// The Keychain, in memory.
    #[derive(Default)]
    struct MemoryMarks(std::cell::Cell<Option<Marks>>);

    impl MarkStore for MemoryMarks {
        fn read(&self) -> Option<Marks> {
            self.0.get()
        }

        fn write(&self, marks: Marks) -> io::Result<()> {
            self.0.set(Some(marks));
            Ok(())
        }
    }

    #[test]
    fn nothing_bought_is_not_started() {
        assert_eq!(
            Licence::evaluate(&Entitlements::default(), T0),
            Licence::NotStarted
        );
        assert!(!Licence::NotStarted.pro_features());
    }

    #[test]
    fn a_fresh_trial_has_fourteen_days() {
        let licence = Licence::evaluate(&trial(T0), T0);
        assert_eq!(
            licence,
            Licence::Trial {
                ends: T0 + TRIAL_SECONDS,
                days_left: 14
            }
        );
        assert!(licence.pro_features());
    }

    #[test]
    fn days_left_round_up_until_the_last_second() {
        let days = |elapsed: i64| match Licence::evaluate(&trial(T0), T0 + elapsed) {
            Licence::Trial { days_left, .. } => Some(days_left),
            _ => None,
        };
        assert_eq!(days(1), Some(14));
        assert_eq!(days(DAY), Some(13));
        assert_eq!(days(DAY + 1), Some(13));
        assert_eq!(days(13 * DAY), Some(1));
        assert_eq!(days(TRIAL_SECONDS - 1), Some(1));
    }

    #[test]
    fn the_trial_expires_exactly_at_fourteen_days() {
        assert!(Licence::evaluate(&trial(T0), T0 + TRIAL_SECONDS - 1).pro_features());
        assert_eq!(
            Licence::evaluate(&trial(T0), T0 + TRIAL_SECONDS),
            Licence::Expired
        );
        assert!(!Licence::Expired.pro_features());
        assert_eq!(
            Licence::evaluate(&trial(T0), T0 + 400 * DAY),
            Licence::Expired
        );
    }

    #[test]
    fn the_unlock_wins_over_any_trial() {
        let bought = Entitlements {
            unlocked: true,
            trial_started: Some(T0 - 100 * DAY),
            ..Entitlements::default()
        };
        assert_eq!(Licence::evaluate(&bought, T0), Licence::Unlocked);
        assert!(Licence::Unlocked.pro_features());
        assert!(Licence::Unrestricted.pro_features());
    }

    #[test]
    fn a_clock_behind_the_purchase_never_gives_more_than_fourteen_days() {
        let licence = Licence::evaluate(&trial(T0), T0 - 3 * DAY);
        assert_eq!(
            licence,
            Licence::Trial {
                ends: T0 + TRIAL_SECONDS,
                days_left: 14
            }
        );
    }

    #[test]
    fn turning_the_clock_back_does_not_extend_the_trial() {
        let mut cache = Cache {
            entitlements: trial(T0),
            high_water: 0,
        };
        assert_eq!(
            cache.licence(T0 + 10 * DAY),
            Licence::Trial {
                ends: T0 + TRIAL_SECONDS,
                days_left: 4
            }
        );
        // Back to the day of purchase: still 4 days left, not 14.
        assert_eq!(
            cache.licence(T0 + DAY),
            Licence::Trial {
                ends: T0 + TRIAL_SECONDS,
                days_left: 4
            }
        );
        assert_eq!(cache.licence(T0 + 15 * DAY), Licence::Expired);
        // And once expired, going back a week doesn't reopen it.
        assert_eq!(cache.licence(T0 + 8 * DAY), Licence::Expired);
    }

    #[test]
    fn a_clock_turned_back_never_locks_out_a_buyer() {
        let mut cache = Cache {
            entitlements: Entitlements {
                unlocked: true,
                ..Entitlements::default()
            },
            high_water: T0 + 900 * DAY,
        };
        assert_eq!(cache.licence(T0), Licence::Unlocked);
    }

    #[test]
    fn an_app_store_signature_moves_the_clock_floor() {
        let mut cache = Cache::default();
        cache.update(&Snapshot {
            entitlements: trial(T0),
            prices: Prices::default(),
            signed: Some(T0 + 20 * DAY),
            transactions: Vec::new(),
            ai_plus: None,
        });
        // The local clock says day 2, the App Store signed on day 20.
        assert_eq!(cache.licence(T0 + 2 * DAY), Licence::Expired);
    }

    #[test]
    fn restore_brings_back_the_unlock_and_keeps_the_trial_start() {
        let mut cache = Cache {
            entitlements: trial(T0),
            high_water: T0,
        };
        assert_eq!(cache.licence(T0 + 30 * DAY), Licence::Expired);
        let restored = Snapshot::from_bridge(&format!(
            r#"{{"entitlements":[
                {{"product":"{UNLOCK_PRODUCT}","original":{},"signed":{}}},
                {{"product":"{TRIAL_PRODUCT}","original":{T0},"signed":{}}}
            ],"prices":{{}}}}"#,
            T0 + 20 * DAY,
            T0 + 30 * DAY,
            T0 + 30 * DAY
        ))
        .unwrap();
        cache.update(&restored);
        assert_eq!(cache.licence(T0 + 30 * DAY), Licence::Unlocked);
        assert_eq!(cache.entitlements.trial_started, Some(T0));
    }

    #[test]
    fn a_refund_locks_again() {
        let mut cache = Cache {
            entitlements: Entitlements {
                unlocked: true,
                trial_started: Some(T0),
                ..Entitlements::default()
            },
            high_water: T0,
        };
        let refunded = Snapshot::from_bridge(&format!(
            r#"{{"entitlements":[{{"product":"{TRIAL_PRODUCT}","original":{T0},"signed":{T0}}}]}}"#
        ))
        .unwrap();
        cache.update(&refunded);
        assert_eq!(cache.licence(T0 + 30 * DAY), Licence::Expired);
    }

    #[test]
    fn another_apple_id_does_not_restart_a_trial_on_this_mac() {
        let mut cache = Cache {
            entitlements: trial(T0),
            high_water: T0,
        };
        // Signed in with an Apple ID that never started the trial: the start
        // stays known, and as StoreKit doesn't confirm it, the trial is used.
        cache.update(&Snapshot::default());
        assert!(cache.entitlements.trial_started.is_some());
        assert_eq!(cache.licence(T0), Licence::Expired);
        // ... and starting it again there counts from the first start.
        cache.purchased(TRIAL_PRODUCT, T0 + 20 * DAY, None);
        assert_eq!(cache.licence(T0 + 20 * DAY), Licence::Expired);
    }

    #[test]
    fn a_trial_storekit_does_not_confirm_does_not_run() {
        // licence.json edited to start the trial in 2100.
        let forged = Cache {
            entitlements: trial(4_102_444_800),
            high_water: 0,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("licence.json");
        fs::write(&path, serde_json::to_vec(&forged).unwrap()).unwrap();
        // Before StoreKit answers, a start in the future is clamped to the
        // latest time seen.
        let mut cache = Cache::load_with(&path, &MemoryMarks::default());
        assert_eq!(cache.licence(T0), Licence::Expired);
        // A plausible forged start, then StoreKit answers with no trial.
        let mut cache = Cache {
            entitlements: trial(4_102_444_800),
            high_water: T0,
        };
        cache.update(&Snapshot::default());
        assert_eq!(cache.licence(T0), Licence::Expired);
        let mut cache = Cache {
            entitlements: trial(T0),
            high_water: T0,
        };
        cache.update(&Snapshot::default());
        assert_eq!(cache.licence(T0 + DAY), Licence::Expired);
    }

    #[test]
    fn deleting_the_cache_and_turning_the_clock_back_does_not_extend_the_trial() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("licence.json");
        let keychain = MemoryMarks::default();
        let mut cache = Cache {
            entitlements: trial(T0),
            high_water: 0,
        };
        let four_days_left = Licence::Trial {
            ends: T0 + TRIAL_SECONDS,
            days_left: 4,
        };
        assert_eq!(cache.licence(T0 + 10 * DAY), four_days_left);
        cache.save_with(&path, &keychain).unwrap();

        fs::remove_file(&path).unwrap();
        let mut reloaded = Cache::load_with(&path, &keychain);
        assert_eq!(reloaded.licence(T0 + DAY), four_days_left);
        // StoreKit's cached transaction, signed long ago, confirms the start.
        reloaded.update(&Snapshot {
            entitlements: trial(T0),
            prices: Prices::default(),
            signed: Some(T0),
            transactions: Vec::new(),
            ai_plus: None,
        });
        assert_eq!(reloaded.licence(T0 + DAY), four_days_left);

        // Nor does a rewritten file move the start or the clock floor.
        let rewritten = Cache {
            entitlements: trial(T0 + 30 * DAY),
            high_water: T0 + 30 * DAY,
        };
        fs::write(&path, serde_json::to_vec(&rewritten).unwrap()).unwrap();
        let mut reloaded = Cache::load_with(&path, &keychain);
        assert_eq!(reloaded.entitlements.trial_started, Some(T0));
        assert_eq!(reloaded.licence(T0 + DAY), Licence::Expired);
    }

    #[test]
    fn purchases_update_the_cache() {
        let mut cache = Cache::default();
        cache.purchased(TRIAL_PRODUCT, T0, None);
        assert!(cache.licence(T0).pro_features());
        cache.purchased(UNLOCK_PRODUCT, T0 + DAY, None);
        assert_eq!(cache.licence(T0 + 99 * DAY), Licence::Unlocked);
        // Unknown products change nothing.
        let before = cache;
        cache.purchased("com.example.other", T0, None);
        assert_eq!(cache, before);
    }

    #[test]
    fn the_cache_survives_a_restart_and_tolerates_a_bad_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("licence.json");
        let keychain = MemoryMarks::default();
        assert_eq!(Cache::load_with(&path, &keychain), Cache::default());
        let cache = Cache {
            entitlements: trial(T0),
            high_water: T0 + DAY,
        };
        cache.save_with(&path, &keychain).unwrap();
        assert_eq!(Cache::load_with(&path, &MemoryMarks::default()), cache);
        assert_eq!(keychain.read(), Some(cache.marks()));
        fs::write(&path, "{ not json").unwrap();
        assert_eq!(
            Cache::load_with(&path, &MemoryMarks::default()),
            Cache::default()
        );
        // The Keychain still knows the trial was used.
        assert_eq!(Cache::load_with(&path, &keychain), cache);
    }

    // ── Licence-key builds: the trial without StoreKit ──────────────────

    #[test]
    fn a_trial_started_on_this_mac_runs_fourteen_days_then_drops_to_community() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("licence.json");
        let keychain = MemoryMarks::default();
        let mut cache = Cache::load_with(&path, &keychain);
        assert_eq!(cache.licence(T0), Licence::NotStarted);

        assert!(cache.start_trial(T0));
        cache.save_with(&path, &keychain).unwrap();
        assert_eq!(
            cache.licence(T0),
            Licence::Trial {
                ends: T0 + TRIAL_SECONDS,
                days_left: 14
            }
        );

        // Relaunched on day 13: the start comes back from the file.
        let mut cache = Cache::load_with(&path, &keychain);
        assert_eq!(
            cache.licence(T0 + 13 * DAY),
            Licence::Trial {
                ends: T0 + TRIAL_SECONDS,
                days_left: 1
            }
        );
        assert_eq!(cache.licence(T0 + TRIAL_SECONDS), Licence::Expired);
        assert!(!cache.licence(T0 + TRIAL_SECONDS).pro_features());
    }

    #[test]
    fn starting_the_trial_again_never_restarts_it() {
        let mut cache = Cache::default();
        assert!(cache.start_trial(T0));
        assert!(!cache.start_trial(T0 + 20 * DAY));
        assert_eq!(cache.entitlements.trial_started, Some(T0));
        assert_eq!(cache.licence(T0 + 20 * DAY), Licence::Expired);
    }

    #[test]
    fn the_keychain_marks_outlive_a_deleted_cache_without_storekit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("licence.json");
        let keychain = MemoryMarks::default();
        let mut cache = Cache::default();
        cache.start_trial(T0);
        assert!(cache.licence(T0 + 15 * DAY) == Licence::Expired);
        cache.save_with(&path, &keychain).unwrap();

        // Delete licence.json, turn the clock back to before the trial, and
        // ask for a new one: the Keychain still has the start and the floor.
        fs::remove_file(&path).unwrap();
        let mut reloaded = Cache::load_with(&path, &keychain);
        assert_eq!(reloaded.entitlements.trial_started, Some(T0));
        assert!(!reloaded.start_trial(T0 - DAY));
        assert_eq!(reloaded.licence(T0 - DAY), Licence::Expired);

        // A file rewritten with a later start loses to the Keychain's.
        let rewritten = Cache {
            entitlements: trial(T0 + 15 * DAY),
            high_water: T0 + 15 * DAY,
        };
        fs::write(&path, serde_json::to_vec(&rewritten).unwrap()).unwrap();
        assert_eq!(
            Cache::load_with(&path, &keychain).licence(T0 + 15 * DAY),
            Licence::Expired
        );
    }

    #[test]
    fn a_clock_turned_back_before_starting_counts_from_the_latest_time_seen() {
        let mut cache = Cache {
            entitlements: Entitlements::default(),
            high_water: T0 + 5 * DAY,
        };
        // The clock says T0, but the Mac has already seen day 5: the trial
        // starts there and ends 14 days later, not 5 days early or late.
        cache.start_trial(T0);
        assert_eq!(cache.entitlements.trial_started, Some(T0 + 5 * DAY));
        assert_eq!(
            cache.licence(T0),
            Licence::Trial {
                ends: T0 + 5 * DAY + TRIAL_SECONDS,
                days_left: 14
            }
        );
    }

    #[test]
    fn a_licence_key_unlocks_and_removing_it_returns_to_the_trial_state() {
        let mut cache = Cache::default();
        cache.start_trial(T0);
        cache.entitlements.unlocked = true;
        assert_eq!(cache.licence(T0 + 30 * DAY), Licence::Unlocked);
        cache.entitlements.unlocked = false;
        assert_eq!(cache.licence(T0 + 30 * DAY), Licence::Expired);
        // Without a trial, a removed key leaves it not started.
        let mut fresh = Cache {
            entitlements: Entitlements {
                unlocked: true,
                ..Entitlements::default()
            },
            high_water: T0,
        };
        assert_eq!(fresh.licence(T0), Licence::Unlocked);
        fresh.entitlements.unlocked = false;
        assert_eq!(fresh.licence(T0), Licence::NotStarted);
    }

    // ── Voltrus Tools Pro ───────────────────────────────────────────────

    /// A build released at T0.
    const BUILT: Option<i64> = Some(T0);

    fn pro(expires_at: Option<i64>) -> Entitlements {
        Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at,
                    source: ProSource::Console,
                }),
                fallback_cutoff: None,
                lease_until: None,
            },
            ..Entitlements::default()
        }
    }

    fn fallback(cutoff: i64) -> Entitlements {
        Entitlements {
            account: AccountEntitlement {
                pro: None,
                fallback_cutoff: Some(cutoff),
                lease_until: None,
            },
            ..Entitlements::default()
        }
    }

    #[test]
    fn an_active_subscription_is_pro() {
        let licence = Licence::evaluate_build(&pro(Some(T0 + 30 * DAY)), T0, BUILT);
        assert_eq!(
            licence,
            Licence::Pro {
                expires_at: Some(T0 + 30 * DAY),
                source: ProSource::Console,
                grace: false
            }
        );
        assert!(licence.pro_features() && licence.paid());
        // A console licence that never expires.
        assert!(matches!(
            Licence::evaluate_build(&pro(None), T0 + 9000 * DAY, BUILT),
            Licence::Pro {
                expires_at: None,
                grace: false,
                ..
            }
        ));
    }

    #[test]
    fn an_expired_subscription_runs_seven_days_of_grace_then_stops() {
        let ends = T0 + 30 * DAY;
        let within = Licence::evaluate_build(&pro(Some(ends)), ends + 6 * DAY, BUILT);
        assert_eq!(
            within,
            Licence::Pro {
                expires_at: Some(ends),
                source: ProSource::Console,
                grace: true
            }
        );
        assert!(within.pro_features());
        assert!(
            Licence::evaluate_build(&pro(Some(ends)), ends + GRACE_SECONDS - 1, BUILT)
                .pro_features()
        );
        // After the grace, without a trial: the trial was never started.
        assert_eq!(
            Licence::evaluate_build(&pro(Some(ends)), ends + GRACE_SECONDS, BUILT),
            Licence::NotStarted
        );
        // With a trial used long ago: read-only.
        let mut lapsed = pro(Some(ends));
        lapsed.trial_started = Some(T0 - 100 * DAY);
        assert_eq!(
            Licence::evaluate_build(&lapsed, ends + 8 * DAY, BUILT),
            Licence::Expired
        );
    }

    #[test]
    fn turning_the_clock_back_never_extends_pro() {
        let ends = T0 + 30 * DAY;
        let mut cache = Cache {
            entitlements: pro(Some(ends)),
            high_water: 0,
        };
        assert!(cache.licence(ends + 10 * DAY) == Licence::NotStarted);
        // Back to before the expiry: the Mac has already seen day 40.
        assert_eq!(cache.licence(ends - 5 * DAY), Licence::NotStarted);
        assert_eq!(cache.licence(T0), Licence::NotStarted);
    }

    #[test]
    fn the_fallback_covers_builds_released_up_to_its_cutoff() {
        let cutoff = T0 + 365 * DAY;
        // Released before the cutoff: works, for good.
        let licence = Licence::evaluate_build(&fallback(cutoff), T0 + 4000 * DAY, Some(T0));
        assert_eq!(licence, Licence::Fallback { cutoff });
        assert!(licence.pro_features() && licence.paid());
        // Released exactly at the cutoff: covered.
        assert_eq!(
            Licence::evaluate_build(&fallback(cutoff), T0 + 4000 * DAY, Some(cutoff)),
            Licence::Fallback { cutoff }
        );
        // Released after it: not covered, back to the trial state.
        assert_eq!(
            Licence::evaluate_build(&fallback(cutoff), T0 + 4000 * DAY, Some(cutoff + 1)),
            Licence::NotStarted
        );
        // An unknown build time never matches.
        assert_eq!(
            Licence::evaluate_build(&fallback(cutoff), T0, None),
            Licence::NotStarted
        );
        // An active subscription wins over the fallback.
        let mut both = pro(Some(T0 + 30 * DAY));
        both.account.fallback_cutoff = Some(cutoff);
        assert!(matches!(
            Licence::evaluate_build(&both, T0, Some(T0)),
            Licence::Pro { .. }
        ));
        // Once it lapses, the fallback takes over.
        assert_eq!(
            Licence::evaluate_build(&both, T0 + 60 * DAY, Some(T0)),
            Licence::Fallback { cutoff }
        );
    }

    #[test]
    fn the_legacy_unlock_wins_over_pro_and_the_fallback() {
        let mut all = pro(Some(T0 + 30 * DAY));
        all.account.fallback_cutoff = Some(T0 + DAY);
        all.unlocked = true;
        assert_eq!(Licence::evaluate_build(&all, T0, BUILT), Licence::Unlocked);
        assert_eq!(
            Licence::evaluate_build(&all, T0 + 999 * DAY, Some(T0 + 900 * DAY)),
            Licence::Unlocked
        );
    }

    #[test]
    fn storekit_and_the_account_take_the_longer_subscription() {
        let mut both = pro(Some(T0 + 30 * DAY));
        both.store_pro = Some(T0 + 60 * DAY);
        assert_eq!(
            both.pro(),
            Some(Pro {
                expires_at: Some(T0 + 60 * DAY),
                source: ProSource::StoreKit
            })
        );
        both.store_pro = Some(T0 + DAY);
        assert_eq!(both.pro().unwrap().source, ProSource::Console);
        // Only StoreKit knows yet (the console is unreachable after a purchase).
        let store_only = Entitlements {
            store_pro: Some(T0 + 30 * DAY),
            ..Entitlements::default()
        };
        assert!(matches!(
            Licence::evaluate_build(&store_only, T0, BUILT),
            Licence::Pro {
                source: ProSource::StoreKit,
                ..
            }
        ));
    }

    #[test]
    fn a_subscription_purchase_unlocks_at_once_and_storekit_can_take_it_away() {
        let mut cache = Cache::default();
        cache.start_trial(T0);
        cache.purchased(PRO_MONTHLY, T0 + 20 * DAY, Some(T0 + 50 * DAY));
        assert!(matches!(
            cache.licence(T0 + 20 * DAY),
            Licence::Pro { grace: false, .. }
        ));
        // A purchase without an expiry is ignored for subscriptions.
        let before = cache;
        cache.purchased(PRO_YEARLY, T0, None);
        assert_eq!(cache, before);
        // StoreKit's next answer has no subscription (refund): gone.
        cache.update(&Snapshot {
            entitlements: trial(T0),
            ..Snapshot::default()
        });
        assert_eq!(cache.licence(T0 + 21 * DAY), Licence::Expired);
    }

    #[test]
    fn the_account_is_not_kept_in_the_cache_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("licence.json");
        let keychain = MemoryMarks::default();
        let mut cache = Cache::default();
        cache.set_account(AccountEntitlement {
            pro: Some(Pro {
                expires_at: None,
                source: ProSource::Console,
            }),
            fallback_cutoff: Some(T0),
            lease_until: None,
        });
        cache.save_with(&path, &keychain).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("fallback_cutoff"), "{text}");
        // So a cache file edited to claim Pro is ignored.
        let forged = r#"{"entitlements":{"unlocked":false,"trial_started":null,
            "account":{"pro":{"expires_at":null,"source":"console"}}},"high_water":0}"#;
        fs::write(&path, forged).unwrap();
        let loaded = Cache::load_with(&path, &keychain);
        assert_eq!(loaded.entitlements.account, AccountEntitlement::default());
        // Older cache files (no store_pro) still load.
        fs::write(
            &path,
            format!(
                r#"{{"entitlements":{{"unlocked":true,"trial_started":{T0}}},"high_water":{T0}}}"#
            ),
        )
        .unwrap();
        assert!(Cache::load_with(&path, &keychain).entitlements.unlocked);
    }

    #[test]
    fn subscriptions_in_the_bridge_answer_parse() {
        let snapshot = Snapshot::from_bridge(&format!(
            r#"{{"entitlements":[
                {{"product":"{PRO_YEARLY}","original":{T0},"signed":{},"expires":{},"jws":"eyJ.a.b"}},
                {{"product":"{PRO_MONTHLY}","original":{T0},"signed":{T0},"expires":{},"jws":"eyJ.c.d"}},
                {{"product":"{PRO_MONTHLY}","original":{T0},"signed":{T0}}}
              ],
              "prices":{{"{PRO_MONTHLY}":"$14.99","{PRO_YEARLY}":"$119.99"}}}}"#,
            T0 + 3,
            T0 + 365 * DAY,
            T0 + 30 * DAY
        ))
        .unwrap();
        assert_eq!(snapshot.entitlements.store_pro, Some(T0 + 365 * DAY));
        assert_eq!(snapshot.transactions, vec!["eyJ.a.b", "eyJ.c.d"]);
        assert_eq!(snapshot.signed, Some(T0 + 3));
        // StoreKit's own display prices, whatever App Store Connect says.
        assert_eq!(snapshot.prices.monthly.as_deref(), Some("$14.99"));
        assert_eq!(snapshot.prices.yearly.as_deref(), Some("$119.99"));
        assert_eq!(
            Outcome::from_bridge(r#"{"result":"purchased","original":5,"expires":9,"jws":"j"}"#),
            Ok(Outcome::Purchased {
                original: 5,
                expires: Some(9),
                jws: Some("j".into())
            })
        );
    }

    #[test]
    fn ai_plus_in_the_bridge_answer_is_linked_but_never_pro() {
        let snapshot = Snapshot::from_bridge(&format!(
            r#"{{"entitlements":[
                {{"product":"{AI_PLUS_YEARLY}","original":{T0},"signed":{T0},"expires":{},"jws":"eyJ.ai.y"}},
                {{"product":"{AI_PLUS_MONTHLY}","original":{T0},"signed":{T0},"expires":{},"jws":"eyJ.ai.m"}}
              ],
              "prices":{{"{AI_PLUS_MONTHLY}":"$9.99","{AI_PLUS_YEARLY}":"$99.99","{PRO_YEARLY}":"$99.99"}}}}"#,
            T0 + 365 * DAY,
            T0 + 30 * DAY
        ))
        .unwrap();
        assert_eq!(snapshot.entitlements.store_pro, None);
        assert_eq!(snapshot.ai_plus, Some(T0 + 365 * DAY));
        assert_eq!(snapshot.transactions, vec!["eyJ.ai.y", "eyJ.ai.m"]);
        assert_eq!(snapshot.prices.ai_plus_monthly.as_deref(), Some("$9.99"));
        assert_eq!(snapshot.prices.ai_plus_yearly.as_deref(), Some("$99.99"));
        let mut cache = Cache::default();
        cache.update(&snapshot);
        cache.purchased(AI_PLUS_MONTHLY, T0, Some(T0 + 30 * DAY));
        assert_eq!(cache.entitlements.store_pro, None);
        assert_eq!(cache.licence(T0), Licence::NotStarted);
    }

    #[test]
    fn api_times_and_sources_convert() {
        assert_eq!(ms_to_seconds(1_798_761_600_999), 1_798_761_600);
        assert_eq!(ProSource::from_api("team_seat"), ProSource::TeamSeat);
        assert_eq!(
            ProSource::from_api("app_store_sandbox"),
            ProSource::AppStoreSandbox
        );
        assert_eq!(ProSource::from_api("something new"), ProSource::Other);
        assert_eq!(parse_seconds("1767225600"), Some(1_767_225_600));
        assert_eq!(format_date(0), "1 Jan 1970");
        assert_eq!(format_date(1_798_761_600), "1 Jan 2027");
        assert_eq!(format_date(1_709_164_800), "29 Feb 2024");
        assert_eq!(format_date(1_798_761_599), "31 Dec 2026");
        assert_eq!(parse_seconds(""), None);
        assert_eq!(parse_seconds("12a"), None);
        // Known in a git checkout or a release build; never nonsense.
        if let Some(built) = BUILD_TIME {
            assert!(built > 1_700_000_000, "{built}");
        }
    }

    #[test]
    fn the_flavour_is_known_at_compile_time() {
        assert_eq!(sells(), store_build() || license_build());
        assert!(!(store_build() && license_build()));
        assert!(!ms_store_build() || license_build());
        #[cfg(not(feature = "store"))]
        assert_eq!(
            update_check::available(),
            license_build() && !ms_store_build()
        );
    }

    #[test]
    fn bridge_answers_parse() {
        let snapshot = Snapshot::from_bridge(&format!(
            r#"{{"entitlements":[{{"product":"{TRIAL_PRODUCT}","original":{T0},"signed":{}}},
                {{"product":"com.example.other","original":1,"signed":{}}}],
              "prices":{{"{PRO_MONTHLY}":"€13,99","{TRIAL_PRODUCT}":"Free"}}}}"#,
            T0 + 5,
            T0 + 99
        ))
        .unwrap();
        assert_eq!(snapshot.entitlements, trial(T0));
        assert_eq!(snapshot.signed, Some(T0 + 5));
        assert_eq!(snapshot.prices.monthly.as_deref(), Some("€13,99"));
        assert_eq!(snapshot.prices.trial.as_deref(), Some("Free"));
        assert_eq!(
            Snapshot::from_bridge(r#"{"error":"cancelled"}"#),
            Err(StoreError::Cancelled)
        );
        assert_eq!(
            Snapshot::from_bridge(r#"{"error":"offline"}"#),
            Err(StoreError::Failed("offline".into()))
        );

        assert_eq!(
            Outcome::from_bridge(r#"{"result":"purchased","original":5}"#),
            Ok(Outcome::Purchased {
                original: 5,
                expires: None,
                jws: None
            })
        );
        assert_eq!(
            Outcome::from_bridge(r#"{"result":"pending"}"#),
            Ok(Outcome::Pending)
        );
        assert_eq!(
            Outcome::from_bridge(r#"{"result":"cancelled"}"#),
            Ok(Outcome::Cancelled)
        );
        assert_eq!(
            Outcome::from_bridge(r#"{"result":"error","message":"no"}"#),
            Err(StoreError::Failed("no".into()))
        );
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    #[test]
    fn the_account_pro_stops_at_its_lease_but_store_pro_does_not() {
        let now = 1_800_000_000;
        let mut e = Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(now + 300 * DAY),
                    source: ProSource::Console,
                }),
                fallback_cutoff: None,
                lease_until: Some(now + DAY),
            },
            ..Default::default()
        };
        assert!(matches!(
            Licence::evaluate_build(&e, now, None),
            Licence::Pro { .. }
        ));
        assert!(!matches!(
            Licence::evaluate_build(&e, now + 2 * DAY, None),
            Licence::Pro { .. }
        ));
        e.store_pro = Some(now + 30 * DAY);
        assert!(matches!(
            Licence::evaluate_build(&e, now + 2 * DAY, None),
            Licence::Pro {
                source: ProSource::StoreKit,
                ..
            }
        ));
        // A fresh /me answer has no lease.
        e.store_pro = None;
        e.account.lease_until = None;
        assert!(matches!(
            Licence::evaluate_build(&e, now + 2 * DAY, None),
            Licence::Pro { .. }
        ));
    }
}

/// Community, the trial, Pro and the fallback against each kind of feature.
#[cfg(test)]
mod tier_tests {
    use super::*;

    #[test]
    fn the_drawing_drift_is_a_local_pro_feature() {
        assert!(!Licence::NotStarted.allows(Feature::DrawingDrift));
        assert!(!Licence::Expired.allows(Feature::DrawingDrift));
        assert!(Licence::Fallback { cutoff: 0 }.allows(Feature::DrawingDrift));
        assert!(Licence::Unlocked.allows(Feature::DrawingDrift));
        assert!(
            Licence::Trial {
                ends: 1,
                days_left: 1
            }
            .allows(Feature::DrawingDrift)
        );
    }

    const T0: i64 = 1_790_000_000;
    /// This build was released at T0.
    const BUILT: Option<i64> = Some(T0);

    /// The features of the matrix, named as the app maps them: a Modbus
    /// client, an S7 client, any simulator and the demo plant.
    const MODBUS_CLIENT: Feature = Feature::FreeClient;
    const S7_CLIENT: Feature = Feature::ProClient;
    const SIMULATOR: Feature = Feature::Simulator;
    const DEMO: Feature = Feature::DemoPlant;

    fn account(pro: Option<Option<i64>>, fallback: Option<i64>) -> Entitlements {
        Entitlements {
            trial_started: Some(T0 - 400 * DAY),
            account: AccountEntitlement {
                pro: pro.map(|expires_at| Pro {
                    expires_at,
                    source: ProSource::Console,
                }),
                fallback_cutoff: fallback,
                lease_until: None,
            },
            ..Entitlements::default()
        }
    }

    /// (state, entitlements, Modbus client, S7 client, simulator, demo, cloud)
    fn matrix() -> Vec<(&'static str, Entitlements, [bool; 5])> {
        vec![
            (
                "community, trial never started",
                Entitlements::default(),
                [true, false, false, false, false],
            ),
            (
                "community after the trial",
                Entitlements {
                    trial_started: Some(T0 - 20 * DAY),
                    ..Entitlements::default()
                },
                [true, false, false, false, false],
            ),
            (
                "trial",
                Entitlements {
                    trial_started: Some(T0 - 2 * DAY),
                    ..Entitlements::default()
                },
                [true, true, true, true, false],
            ),
            (
                "pro",
                account(Some(Some(T0 + 30 * DAY)), None),
                [true, true, true, true, true],
            ),
            (
                "team seat, no expiry",
                Entitlements {
                    account: AccountEntitlement {
                        pro: Some(Pro {
                            expires_at: None,
                            source: ProSource::TeamSeat,
                        }),
                        ..AccountEntitlement::default()
                    },
                    ..Entitlements::default()
                },
                [true, true, true, true, true],
            ),
            (
                "lapsed with a fallback covering this build",
                account(None, Some(T0 + DAY)),
                [true, true, true, true, false],
            ),
            (
                "lapsed with a fallback older than this build",
                account(None, Some(T0 - DAY)),
                [true, false, false, false, false],
            ),
            (
                "lapsed without a fallback",
                account(Some(Some(T0 - 30 * DAY)), None),
                [true, false, false, false, false],
            ),
            (
                "legacy one-time unlock",
                Entitlements {
                    unlocked: true,
                    ..Entitlements::default()
                },
                [true, true, true, true, false],
            ),
        ]
    }

    #[test]
    fn each_state_unlocks_what_it_should() {
        for (state, entitlements, [modbus, s7, simulator, demo, cloud]) in matrix() {
            let licence = Licence::evaluate_build(&entitlements, T0, BUILT);
            assert_eq!(
                licence.allows(MODBUS_CLIENT),
                modbus,
                "{state}: Modbus client"
            );
            assert_eq!(licence.allows(S7_CLIENT), s7, "{state}: S7 client");
            assert_eq!(licence.allows(SIMULATOR), simulator, "{state}: simulator");
            assert_eq!(licence.allows(DEMO), demo, "{state}: demo plant");
            assert_eq!(licence.community(), !s7, "{state}: community");
            assert_eq!(entitlements.cloud_services(T0), cloud, "{state}: cloud");
        }
    }

    #[test]
    fn the_trial_ends_in_community_not_read_only() {
        let ended = Licence::evaluate_build(
            &Entitlements {
                trial_started: Some(T0 - TRIAL_SECONDS),
                ..Entitlements::default()
            },
            T0,
            BUILT,
        );
        assert_eq!(ended, Licence::Expired);
        assert!(ended.community() && ended.allows(Feature::FreeClient));
        assert!(!ended.allows(Feature::Simulator));
    }

    #[test]
    fn source_builds_allow_everything_but_have_no_cloud_services() {
        for feature in [MODBUS_CLIENT, S7_CLIENT, SIMULATOR, DEMO] {
            assert!(Licence::Unrestricted.allows(feature));
        }
        assert!(!Entitlements::default().cloud_services(T0));
    }

    #[test]
    fn cloud_services_follow_the_subscription_not_the_fallback() {
        // Active, with a fallback too: Pro, cloud on.
        let both = account(Some(Some(T0 + 30 * DAY)), Some(T0 + DAY));
        assert!(matches!(
            Licence::evaluate_build(&both, T0, BUILT),
            Licence::Pro { .. }
        ));
        assert!(both.cloud_services(T0));
        // Lapsed past the grace: the fallback keeps the tools, not the cloud.
        let later = T0 + 30 * DAY + GRACE_SECONDS;
        assert_eq!(
            Licence::evaluate_build(&both, later, BUILT),
            Licence::Fallback { cutoff: T0 + DAY }
        );
        assert!(!both.cloud_services(later));
        // Within the grace both still hold.
        assert!(both.cloud_services(later - 1));
        // StoreKit's verified subscription counts.
        let store = Entitlements {
            store_pro: Some(T0 + DAY),
            ..Entitlements::default()
        };
        assert!(store.cloud_services(T0));
        // An account Pro past its signed lease doesn't.
        let mut leased = account(Some(Some(T0 + 300 * DAY)), None);
        leased.account.lease_until = Some(T0 - 1);
        assert!(!leased.cloud_services(T0));
    }

    /// Item C: the fallback is stored with the signed `/me` and honoured with
    /// no network ever again. The 45-day lease ends the account's Pro, never
    /// the fallback.
    #[test]
    fn a_lapsed_subscriber_offline_for_a_year_keeps_the_fallback() {
        let expires = T0 + 30 * DAY;
        let cutoff = T0 + 10 * DAY;
        // As loaded from the saved, signed `/me` of the last online launch.
        let saved = Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(expires),
                    source: ProSource::Console,
                }),
                fallback_cutoff: Some(cutoff),
                lease_until: Some(T0 + 45 * DAY),
            },
            ..Entitlements::default()
        };
        let a_year_on = expires + 365 * DAY;
        let mut cache = Cache {
            entitlements: saved,
            high_water: T0,
        };
        // Released before the cutoff (this build): every local feature.
        let licence = Licence::evaluate_build(&cache.entitlements, a_year_on, Some(cutoff));
        assert_eq!(licence, Licence::Fallback { cutoff });
        assert!(licence.allows(Feature::Simulator) && licence.allows(Feature::ProClient));
        assert!(!cache.entitlements.cloud_services(a_year_on));
        // The register library is a cloud feature: the fallback doesn't keep it.
        assert!(!licence.allows(Feature::RegisterLibrary));
        // A build released after the cutoff: Community.
        let newer = Licence::evaluate_build(&cache.entitlements, a_year_on, Some(cutoff + 1));
        assert!(newer.community());
        assert!(newer.allows(Feature::FreeClient) && !newer.allows(Feature::Simulator));
        // Ten years on, still the same.
        assert_eq!(
            Licence::evaluate_build(&cache.entitlements, a_year_on + 3650 * DAY, Some(T0)),
            Licence::Fallback { cutoff }
        );
        // The clock floor doesn't change it either.
        cache.observe(a_year_on + 99 * DAY);
        assert_eq!(
            Licence::evaluate_build(&cache.entitlements, cache.high_water, Some(T0)),
            Licence::Fallback { cutoff }
        );
    }

    #[test]
    fn a_kept_fallback_survives_the_account_going_away() {
        let gone = AccountEntitlement::default().keep_fallback(Some(T0));
        assert_eq!(gone.fallback_cutoff, Some(T0));
        let later = AccountEntitlement {
            fallback_cutoff: Some(T0 + DAY),
            ..AccountEntitlement::default()
        };
        assert_eq!(
            later.keep_fallback(Some(T0)).fallback_cutoff,
            Some(T0 + DAY)
        );
        assert_eq!(later.keep_fallback(None).fallback_cutoff, Some(T0 + DAY));
    }
}

/// The Mac App Store build has no update check: the App Store updates the app, and App Review
/// guideline 2.4.5 forbids pointing to downloads elsewhere. `update_check` is not compiled with
/// `store`, so everything in vt-app that uses it (the model's `update`, the banner, the Settings
/// row, the launch check) must carry the same `cfg` or the App Store build would not compile.
#[cfg(all(test, feature = "store"))]
mod store_build_tests {
    #[test]
    fn the_app_store_build_compiles_no_update_check() {
        let lib = include_str!("lib.rs");
        assert!(lib.contains("#[cfg(not(feature = \"store\"))]\npub mod update_check;"));
        assert!(
            !lib.contains("\npub mod update_check;\n#[cfg"),
            "the declaration keeps its gate"
        );
    }
}
