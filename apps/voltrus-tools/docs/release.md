# Releasing Voltrus Tools

Voltrus Tools ships in four flavours from the same source:

| Build | How | Licence |
| --- | --- | --- |
| Source, CI (`voltrus-tools.yml`), GitHub | `cargo build -p vt-app` | everything unlocked, nothing sold ([`Licence::Unrestricted`](../crates/vt-store/src/lib.rs)) |
| Mac App Store | `cargo build -p vt-app --features store` ([`scripts/build-mas.sh`](../scripts/build-mas.sh)) | free download: [Community](#tiers) for good, a 14-day Pro trial, [Voltrus Tools Pro](#voltrus-tools-pro) as an auto-renewable subscription (old one-time unlocks are still honoured) |
| Direct download (Mac DMG, Windows installer and zip, Linux AppImage) | `cargo build -p vt-app --features license` ([`scripts/build-dmg.sh`](../scripts/build-dmg.sh), [`build-windows.ps1`](../scripts/build-windows.ps1), [`build-appimage.sh`](../scripts/build-appimage.sh)) | free download: Community for good, a 14-day Pro trial, Voltrus Tools Pro from the Voltrus account; old licence keys keep working; see [Direct download](#direct-download-licence-key) |
| Microsoft Store (MSIX bundle, x64 + ARM64) | `cargo build -p vt-app --features msstore` ([`scripts/build-msix-store.ps1`](../scripts/build-msix-store.ps1), release workflow input `msstore`) | the direct download's licence, without the update check (the Store installs updates); Pro is sold through the Voltrus account as on the direct download (Store policy 10.8.1 and 10.8.6 allow a third-party checkout for non-game PC apps). See [`packaging/windows/README.md`](../packaging/windows/README.md) |

`store` and `license` are exclusive: enabling both is a compile error. App Review rejected the App Store build under
guideline 4.3, so the direct download is the one on sale; the App Store sections below stay for the record and for a
later resubmission.

The individual explorer apps stay on sale beside it; their pipeline is [`docs/release.md`](../../../docs/release.md).

## Tiers

Decided by the owner on 2026-12-04; replaces "read-only after the trial".

| Tier | Who | What works |
| --- | --- | --- |
| **Community** | everyone, always free, no sign-in, commercial use allowed | Modbus client (TCP and RTU), MQTT client, OPC UA client, and the historian within its limits (3 tags on a chart, the last 7 days, no CSV export, compare with live or saved tag sets). Clients only |
| **Trial** | 14 days, once per Mac (store: the free "14-day Trial" item) | everything Pro has locally |
| **Pro / Team** | monthly or yearly subscription, or a Team seat | every simulator (Modbus, MQTT and OPC UA ones included), every other protocol (S7, FANUC, MTConnect, SECS/GEM, BLE, CAN, BACnet, DNP3, EtherNet/IP, serial, NATS), the historian without its limits (`Feature::HistorianPro`), "Start demo plant" and the protocols' demos, and the cloud services |
| **Fallback licence** | a lapsed subscriber after 12 paid months | every local Pro feature of builds released on or before `fallback.cutoff`, offline, for good |

- When the trial (or Pro) ends the app drops to Community: Pro sessions stop, the free clients keep running, and the
  Pro sheet shows the trial-ended screen ("Still free: Modbus, MQTT, OPC UA clients, historian viewer. …", one line, ellipsised if the window is narrow).
- **Order** (`Licence::evaluate_build`, `vt_store::Feature`): the fallback licence (or the old unlock), an active
  Pro/Team subscription (signed entitlement within its 45-day lease, or StoreKit's) or the trial turn every local Pro
  feature on; otherwise Community. The fallback and Pro unlock the same local features; while both hold, the licence
  shows Pro.
- **Cloud services** (sync, team sharing, AI register mapping; 1.1.1/1.1.2) are never covered by the fallback licence,
  the old unlock, the trial or Community: `Entitlements::cloud_services(now)` is true only with an active subscription
  or Team seat (up to its expiry plus the 7-day offline grace). The console checks again on every call.
- **Locked, not hidden.** Pro protocols stay in the sidebar, the New menu, the command palette and the welcome screen
  with a small "Pro" badge (`views::licence::pro_badge`); "Start demo plant" has one too. Opening one in Community
  shows a short upsell instead of the tool (a sheet for new connections and demos, the pane itself for saved ones):
  the price, "Start free trial" (before the trial) or "Upgrade", and "See plans" (`https://voltrus.id/pricing/`; store
  builds open the in-app Pro sheet instead, App Review 3.1.1).
- **The gate** ([`model/licence.rs`](../crates/vt-app/src/model/licence.rs), `Gate`): in Community only opening a
  free client passes, and every later command of a session opened that way; stopping, `Shutdown`, and the editors'
  local lookups (serial ports, CAN adapters, an OPC UA server's endpoints) always pass. Sessions of free clients opened
  during the trial keep running after it.

## Prices

Never built into the app.

- **Mac App Store:** StoreKit's `Product.displayPrice` of `com.joyodigitama.voltrustools.connect.monthly` and `.yearly`
  (subscription group 22661323), in the App Store's local currency.
- **Direct download:** `GET https://console.voltrus.id/api/public/products` (public, read-only;
  [`vt-store/src/pricing.rs`](../crates/vt-store/src/pricing.rs)) at launch: `voltrusConnectMonthly`,
  `voltrusConnectYearly` and the `voltrusConnectTeam…` product (a seat pack, or a per-seat price with `minSeats`; the
  per-seat one wins when both are listed), each with `price` (USD), `idrPrice` and `recurring`. Shown as "<USD>/month · Rp
  <IDR>" with the console's numbers. The last good answer is cached as `pricing.json` beside `licence.json`; offline
  with no cache the plans show without a number and a "See plans" link. A price change in the console (the rupiah
  rise) shows with no app update.
- **Previews/screenshots:** `--licence-preview` reads the console's answer from the file in `VOLTRUS_TOOLS_PRICES`;
  `scripts/screenshots-macos.sh` fetches it first.

## Voltrus Tools Pro

Voltrus Tools Pro is a subscription (monthly or yearly, and Team seats in the console). Pro *is* the Voltrus Connect entitlement of the user's Voltrus account, renamed: one subscription
unlocks Voltrus Tools and the Connect services (profile sync, teams, the AI assistant, Remote). The server is the
Voltrus console; its contract is `voltrus-console/docs/connect-api.md` (§1 sign-in, §2 `/me`, §5 App Store).

- **Sign in with Voltrus.** OAuth code + PKCE, client `voltrus-tools`, redirect `voltrus-voltrus-tools://connect`
  in the direct download (Mac, Windows, Linux) and source builds, `voltrus-tools-mas://connect` in the Mac App Store
  build (`vt_store::account::REDIRECT_URI`; the console allows both for the client). The scheme is registered in
  [`packaging/Info.plist`](../packaging/Info.plist) as the browser fallback; `build-mas.sh` replaces it with
  `voltrus-tools-mas` in the store bundle, which does not claim `voltrus-voltrus-tools`. With both copies on one Mac
  and one scheme, macOS handed the redirect to whichever copy it liked, and the copy that had started the sign-in sat
  on "Signing in…" (found 2026-12-20). `voltrus-tools:` (Voltrus Commissioning's links, which carry everything they
  need) stays on both. In the store build the Explorers' `voltrus-voltrus-tools://open` links reach only a direct
  download; the store copy also reads `voltrus-tools-mas://open`. On macOS the console's
  page opens in `ASWebAuthenticationSession`, elsewhere in the browser and the redirect comes back as a deep link.
  The client is [`mt-connect-core`](../../../crates/mt-connect-core) (shared with the explorer apps' `mt-connect`);
  [`vt-store/src/account.rs`](../crates/vt-store/src/account.rs) wraps it. Tokens and the last `/me` answer live in
  the Keychain (service `com.joyodigitama.voltrus-tools.connect`) on macOS, in `account/` beside `licence.json`
  elsewhere, behind mt-connect-core's `Vault` trait.
- **Entitlement.** `GET /api/connect/me` at launch and every 24 h while running: `entitlement.active` and
  `expires_at` (ms). Offline, Pro lasts until the saved `expires_at` plus 7 days of grace; the cache's clock floor
  (`high_water`) applies, so turning the clock back never extends it. Only a definitive answer removes Pro (`/me`
  answering, or the server ending the session); an unreachable server, a 5xx or garbage keeps it. The account's
  entitlement is kept with the sign-in, not in the editable `licence.json`.
- **Perpetual fallback** (JetBrains style). `/me` carries `"fallback": { "cutoff": <ms> | null }` (a missing field
  is `null`). After 12 paid months the account may use every build released on or before `cutoff` for good. The
  build's release time is compiled in (`vt_store::BUILD_TIME`): `VOLTRUS_TOOLS_BUILD_TIME` (Unix seconds), which
  `build-dmg.sh` and `build-mas.sh` set to the time of the build, else the git commit time. Release builds must be
  built by those scripts, or with the variable set.
- **The fallback offline.** The cutoff comes only from `/me`'s `signed_entitlement` (Ed25519, `signed.rs`), saved with
  the sign-in (Keychain on macOS). The token's 45-day lease (`until`) limits the account's *Pro*, never the fallback:
  a lapsed subscriber who never goes online again keeps the fallback for good. The last signed token that carried a
  cutoff is also kept as its own vault item (`fallback`), which outlives the session: a sign-out, or the console
  refusing a refresh token after a long time offline, doesn't take the fallback away. A fresh `/me` for the same user
  without a cutoff (a refund) drops it; another account's answer leaves it. Tests:
  `a_lapsed_subscriber_offline_for_a_year_keeps_the_fallback` (lib.rs),
  `the_fallback_outlives_a_session_the_server_ended` and `a_kept_fallback_follows_its_own_account_only` (account.rs).
- **Order.** See [Tiers](#tiers). The old unlock (App Store `com.joyodigitama.voltrustools.unlock`, Polar
  `VOLTRUS-TOOLS` keys) keeps every local feature of this version for good, like a fallback; it includes no cloud
  services.
- **App Store build.** Auto-renewable subscriptions `com.joyodigitama.voltrustools.connect.monthly` and `.yearly` in
  one subscription group. Pro needs no Voltrus account (App Review 5.1.1(v), since 1.6.1): signed out, it is bought
  without an `appAccountToken`; signed in, the purchase carries `/me.app_account_token` as `appAccountToken`.
  StoreKit's own verified entitlement unlocks at once (`Entitlements::store_pro`, kept in `licence.json` and replaced by
  StoreKit's current entitlements at every launch), with or without an account and even with the console unreachable.
  Signed in, each subscription's signed transaction is posted to `POST /api/connect/app-store/transactions` after a
  purchase, a StoreKit update, at launch and right after a sign-in, so Pro bought signed out is linked to the account
  by its original transaction when the user signs in later. Both copies on one Mac share the Keychain items: when a
  copy that is signed out becomes the active window and the Keychain now holds a session (the other copy signed
  in), it takes the account, and the store copy asks StoreKit and posts its subscriptions at once instead of at the
  next launch (`Account::adopt_shared_sign_in`). Refused or failed link posts are logged with the HTTP status and
  the console's error code (never the transaction), and so is a sign-in that finds no subscription to link. AI Plus is account-based (it runs on Voltrus servers for
  the account), so buying it still signs in first, and the AI Plus sheet says why. The unlock item is no longer
  offered but still honoured.
  Known gap (accepted by the owner, 2026-12-18): the permanent fallback licence after 12 paid months comes from the
  account, so a buyer who subscribes signed out and never signs in does not get it. Signing in at any time (or
  Restore Purchases while signed in) links the subscription and its paid months. The app copy makes no fallback
  promise to signed-out buyers.
- **Restore Purchases**, signed in: `AppStore.sync()`, then each current subscription's signed transaction (it names
  the original transaction) is posted for the signed-in account, then `/me` is asked, and the sheet says what came of
  it ("Restored: Voltrus Tools Pro is active on b@…"). Per connect-api §5 the console re-attaches a subscription
  bought under another Voltrus account to the poster (no flag needed; the previous account loses Pro); a second move
  within 24 hours is `409 moved_recently`, which the sheet explains. Not signed in, Restore only takes StoreKit's
  answer.
- **Direct download.** The Pro sheet shows the plans with the console's prices ([Prices](#prices)), "Sign in" and
  "Subscribe", which opens `pro.subscribe_url` (`https://voltrus.id/pricing/`); "Check again" asks `/me` after paying.
  "Enter licence key" opens the legacy key field.
- **Previews.** `voltrus-tools --licence-preview pro|fallback` shows the Pro sheet of a subscriber and of a lapsed
  subscriber with a fallback.

## Licensing

The sections below describe the trial and the legacy unlock; Community and Pro sit on top of them as described above.

### Products

| Product id | Type | Price | App Store name |
| --- | --- | --- | --- |
| `com.joyodigitama.voltrustools.trial14` | non-consumable | USD 0 | 14-day Trial |
| `com.joyodigitama.voltrustools.unlock` | non-consumable | (removed from sale) | Voltrus Tools (no longer offered, still honoured) |
| `com.joyodigitama.voltrustools.connect.monthly` | auto-renewable subscription, group 22661323 | set in App Store Connect | Voltrus Tools Pro, monthly |
| `com.joyodigitama.voltrustools.connect.yearly` | auto-renewable subscription, group 22661323 | set in App Store Connect | Voltrus Tools Pro, yearly |

The trial follows App Review guideline
[3.1.1](https://developer.apple.com/app-store/review/guidelines/#in-app-purchase) to the letter:

> Non-subscription apps may offer a free time-based trial period before presenting a full unlock option by setting up a
> Non-Consumable IAP item at Price Tier 0 that follows the naming convention: "XX-day Trial." Prior to the start of the
> trial, your app must clearly identify its duration, the content or services that will no longer be accessible when the
> trial ends, and any downstream charges the user would need to pay for full functionality.

So the trial starts when the user buys the free "14-day Trial" item, and its start is that item's
`originalPurchaseDate` (the first purchase on the Apple Account; a restore or re-download keeps it). The download date
(`AppTransaction.originalPurchaseDate`) is not used: the guideline has the user start the trial after the app has
shown its terms, which a download can't do. The Pro sheet shown before the trial states the 14 days, that the app
returns to Community afterwards (the Modbus, MQTT and OPC UA clients and the historian viewer keep working; simulators,
the other protocols and the demos stop), and Pro's prices from the App Store.

### States

| State | When | The app |
| --- | --- | --- |
| Not started | no trial item, no subscription | Community; Pro protocols, simulators and demos show the upsell with "Start free trial"; bottom of the sidebar: "Community · Try Pro free" |
| Trial | trial item bought less than 14 days ago | everything works; bottom of the sidebar: "Trial · N days left" (rounded up, amber from 3) |
| Expired | 14 × 24 h after the trial's start | Community: the free clients work; Pro sessions stop at the moment it expires and the trial-ended screen opens; Pro features show the upsell with "Upgrade"; bottom of the sidebar: "Community · Upgrade" |
| Pro / Fallback | subscription, Team seat, or a fallback covering this build | everything (cloud services with an active subscription only) |
| Unlocked | old unlock bought | every local feature, for good |

The logic is pure Rust in [`vt-store`](../crates/vt-store/src/lib.rs) (`Licence::evaluate`, `Cache`) with unit tests for
day rounding, the expiry boundary, clock rollback, restore, refunds and Apple Account switches.

- **The gate.** The model talks to the engine only through `GatedEngine`
  ([`model/licence.rs`](../crates/vt-app/src/model/licence.rs)); see [Tiers](#tiers) for what passes in Community.
  `connect`, every demo, new-connection editors and the Pro protocols' own actions (BACnet and EtherNet/IP discovery,
  S7 reads, NATS requests, BLE scans, …) check first, so nothing is half started. Tests:
  `community_runs_the_free_clients_and_their_commands`, `community_refuses_pro_protocols_and_asks_to_upgrade`,
  `free_sessions_opened_during_the_trial_keep_running_after_it`, `protocol_commands_are_refused_in_community` and
  `community_has_the_free_clients_and_pro_has_everything`, which opens a session of every `Protocol::ALL` entry as
  client and simulator (its `spec_for` match has no wildcard, so a new protocol doesn't compile until it is covered);
  the matrix per state is `each_state_unlocks_what_it_should` (vt-store) and `the_matrix_holds_in_the_app`. The
  `licence-gate` screenshot shows the trial ending under the demo plant. When a Pro protocol lands, start its demo with
  `if !self.pro_allows(Upsell::Demo, cx) { return …; }` and its own actions with `licence_allows` like the others.
- **Verified, cached, offline.** StoreKit 2 checks each transaction's App Store signature on the device; only verified,
  unrevoked transactions count. The last answer is saved as `licence.json` beside `workspace.json` (inside the
  container), so a buyer is unlocked at launch, offline included. When StoreKit can't answer, the cache stays.
- **Clock.** The cache keeps the latest time the Mac has seen (its clock, and the App Store's signature times). Turning
  the clock back stops at that time: it neither extends the trial nor locks anyone out. A clock behind the purchase
  counts as the moment of purchase (never more than 14 days). That time and the trial's earliest start are also kept
  in the Keychain (`SystemMarks`), and the later time and earlier start win, so deleting `licence.json` and turning
  the clock back doesn't reset the trial either.
- **An edited cache.** A trial start StoreKit doesn't confirm only ever means the trial was used, never a running
  trial: at launch a cached start is never later than the latest time seen, and when StoreKit answers without the
  trial item, the cached start is moved at least 14 days back. Tests:
  `a_trial_storekit_does_not_confirm_does_not_run` and
  `deleting_the_cache_and_turning_the_clock_back_does_not_extend_the_trial`.
- **Restore** (unlock sheet and About) runs `AppStore.sync()` and takes the answer. A refund removes the unlock at the
  next StoreKit answer. A trial started on this Mac stays used, even under another Apple Account.
- **Updates.** `Transaction.updates` (Ask to Buy approvals, purchases on another Mac, refunds) refresh the licence; the
  trial is re-checked every minute.

### StoreKit bridge

GPUI isn't Tauri, so `mt-store`'s Tauri plugin doesn't fit. [`swift/StoreKitBridge.swift`](../crates/vt-store/swift/StoreKitBridge.swift)
wraps StoreKit 2 in five C functions (snapshot, purchase, restore, listen, free) that answer JSON. With the `store`
feature, [`vt-store/build.rs`](../crates/vt-store/build.rs) compiles it with `swiftc` into a static library per target
architecture and links it against the Swift runtime in macOS (deployment target 13.0, set for every build in
[`.cargo/config.toml`](../.cargo/config.toml): below 12.0 the Swift concurrency runtime would be linked by `@rpath`
and the app wouldn't launch). Without the feature nothing
Swift is built and every store call fails. Calls block, so the app makes them on their own thread.

### Screens

- Pro sheet: opens from the bottom of the sidebar, the menu (Voltrus Tools › Unlock Voltrus Tools…), "Upgrade", or when the trial
  ends. Enter runs the main button (start trial before the trial, subscribe after), Esc closes. It compares Community
  and Pro, lists the plans with their prices and says how they work: monthly or yearly, the 14-day trial, Community
  after it, the permanent fallback licence once 12 months are paid.
- Upsell sheet: in front of a Pro protocol, simulator or demo in Community: what it is, the price, "Start free trial"
  or "Upgrade", "See plans".
- About sheet (Voltrus Tools › About Voltrus Tools): version, flavour, licence state, Restore purchases, the GPL notice
  and where the third-party licences are. Store builds show no link to the GitHub builds (guideline 3.1.1: no other
  way to buy or get the unlock); source builds do.
- Source builds preview every state without buying anything: `voltrus-tools --licence-preview
  not-started|trial|expired|upsell|unlocked|gate|pro|fallback` (`expired` is the Community trial-ended screen,
  `upsell` the upsell in front of an S7 client). Sold builds ignore the flag. CI captures each as
  `licence-<state>.png` in the `voltrus-tools-screenshots` artifact.

## Sandbox

[`packaging/entitlements.mas.plist`](../packaging/entitlements.mas.plist), plus the application and team identifiers
from the provisioning profile:

| Entitlement | Why |
| --- | --- |
| `app-sandbox` | required on the Mac App Store |
| `network.client` | every client: Modbus TCP, MQTT, BACnet/IP, OPC UA, S7, EtherNet/IP, DNP3, NATS, MTConnect (HTTP), FANUC FOCAS/Ethernet, SECS/GEM (HSMS) |
| `network.server` | the simulators: Modbus slave, MQTT broker, BACnet device, OPC UA server, DNP3 outstation, MTConnect agent (and its SHDR adapter), FANUC CNC, SECS/GEM equipment (HSMS); listeners open only when the user starts one. BACnet and EtherNet/IP discovery also receive broadcasts |
| `files.user-selected.read-write` | importing and exporting through open/save panels (e.g. OPC UA user certificates, serial logs, CAN DBC files, read into the connection when chosen) |
| `device.serial` | Modbus RTU, the serial terminal and SLCAN CAN adapters |
| `device.usb` | gs_usb (candleLight) CAN adapters, which the app drives over USB itself (`nusb`, IOKit) with no driver |
| `device.bluetooth` | the BLE inspector; `NSBluetoothAlwaysUsageDescription` is set by `build-mas.sh` |

App Review's automated scan flagged `network.server` on 1.0.0 as "no matching functionality". Keep the explanation of
the simulators' listeners (which demo, which port) at the top of the App Review Information notes: the text is in
[docs/app-review/network-server-notes.md](../../../docs/app-review/network-server-notes.md#voltrus-tools).

App Review also rejects private API symbols found in the binary. gpui's `CGSSetWindowBackgroundBlurRadius` (macOS < 12 blur)
is removed in the pinned fork commit; check a new gpui pin with
`llvm-nm -u "Voltrus Tools.app/Contents/MacOS/voltrus-tools" | grep -E '_CGS|_SLS'` (expect no output).

`NSLocalNetworkUsageDescription` is in [`packaging/Info.plist`](../packaging/Info.plist). The protocol agents' reports
for this release: OPC UA keeps its PKI under the data folder and needs nothing more; the serial simulator's pty and its
symlink live in the container's temporary folder. The CAN simulator's virtual bus lives in the app's process, so it opens
no port and no file.

The App Store bundle has no `voltrus` command-line tool and no Install Command-Line Tool… item (`build-mas.sh`
bundles without it): a sandboxed app can't put a tool on `PATH`, and a tool inside the bundle would run sandboxed in
its own container, away from the app's workspace. App Store customers download `voltrus` with the direct download;
it counts Pro from their Voltrus account sign-in (a StoreKit-only subscription isn't visible to it) and reads the
direct download's workspace, not the container's.

Storage stays inside the container: `vt_app_core::store::default_path()` comes from `$HOME`, which the sandbox points
at `~/Library/Containers/com.joyodigitama.voltrus-tools/Data`, and everything the app keeps (workspace, licence
cache, certificates) goes beside it. Temporary files use `std::env::temp_dir()` (the container's `TMPDIR`).

## Building and uploading

**Universal** (arm64 + x86_64), like every Mac App Store build in this repository: macOS 13, the minimum, still runs
on Intel Macs, and the App Store serves one binary to both. CI's plain build stays arm64 because it only feeds
screenshots.

```bash
scripts/build-mas.sh bundle dist-store                         # cargo build --features store for both targets, lipo, bundle
MAS_PROFILE=… scripts/build-mas.sh package "dist-store/Voltrus Tools.app" dist-store [--upload]
```

`bundle` sets the bundle id `com.joyodigitama.voltrus-tools` (source builds keep `id.voltrus.tools`), the build number
(Unix time) and the Bluetooth usage string. `package` embeds the profile, signs with Apple Distribution and the sandbox
entitlements (hardened runtime, timestamp), packs `VoltrusTools-<version>.pkg` with the Mac Installer identity and
validates it with App Store Connect, or uploads it with `--upload`. No notarization: the App Store re-signs.

### Release

1. Bump `version` in `apps/voltrus-tools/Cargo.toml` (`[workspace.package]`) to the App Store version (1.0.0 for the
   first release; App Store Connect has version 1.0.0 waiting) and merge to `main`.
2. Run from `main` (the `release` environment holds the signing secrets and deploys from `main` only):

   ```bash
   gh workflow run release.yml -R VoltrusID/voltrus-explorers --ref main \
     -f app=voltrus-tools -f appstore=true -f dmg=false -f upload=true
   ```

   The `voltrus-tools` job builds the bundle, fetches or creates the `voltrus-ci MAC_APP_STORE` profile through
   `scripts/asc-profile.py` and packages and uploads the `.pkg`.
3. In App Store Connect, answer export compliance for the build, select it on the version, add both in-app purchases
   to the version, and submit them together (Apple requires a first non-consumable to ship with an app version).

To upload from a branch, which the `release` environment refuses: download the `voltrus-tools-mas-unsigned` artifact
of a `voltrus-tools.yml` run, then on a Mac with both identities and the API key:

```bash
python3 scripts/asc-profile.py MAC_APP_STORE com.joyodigitama.voltrus-tools <Apple Distribution serial> mas.provisionprofile
MAS_PROFILE=mas.provisionprofile ASC_KEY_ID=… ASC_ISSUER_ID=… \
  apps/voltrus-tools/scripts/build-mas.sh package "Voltrus Tools.app" out --upload
```

Test purchases in TestFlight builds use the sandbox, so nothing is charged.

## App Store Connect

| Object | Id |
| --- | --- |
| App "Voltrus Tools" (macOS, SKU `voltrus-tools`) | `6827042077` |
| Bundle id `com.joyodigitama.voltrus-tools` | `R2K54Y3BL6` |
| Version 1.0.0 (Prepare for Submission) | `2d83afe3-a5db-4217-ac85-7d485056752e` |
| IAP Unlock (removed from sale, still honoured) | `6827042132` |
| Subscription group "Voltrus Tools Pro" (monthly, yearly) | `22661323` |
| IAP 14-day Trial, USD 0.00, all territories | `6827042266` |

- Price: free. Category: Developer Tools, secondary Utilities, like BACnet Explorer and EtherNet/IP Explorer. The
  people who buy it commission and debug PLCs, meters and controllers, the same audience as the explorer apps, and the
  App Store lists protocol analysers there.
- Age rating 4+. App Privacy (from 1.1.2, the anonymous daily usage ping, `vt-store/src/ping.rs`): data collected
  are **Device ID** (the random install id) and **Product Interaction** (app opened that day, with version, system,
  build and plan), both used for **Analytics** only, **not linked** to the user's identity and **not used for
  tracking**. No crash reporting; StoreKit is Apple's. Users turn the ping off in Settings ▸ Privacy ("Send
  anonymous daily usage ping") or with the first-launch notice's "Turn off" (1.4.9: shown once per install, and no
  ping is sent before it). The ping sends `build=app-store`; the notice needs no label change. Synced connections (Pro) are stored for the signed-in account and are its content, not analytics; they hold
  no passwords.
- Listing (en-US). Nothing may promise more than Community gives free: the Modbus, MQTT and OPC UA clients and a
  historian viewer (3 tags, the last 7 days; no CSV export, compare or tag sets) are free; simulators, the other
  protocols, the demos and the rest of the historian are Pro.
  - Subtitle: "Modbus, MQTT, OPC UA & BACnet" (30).
  - Promotional text (170 max): "Free Modbus, MQTT and OPC UA clients and a historian viewer. Pro adds simulators,
    S7, BACnet, DNP3, EtherNet/IP, CAN, BLE, MTConnect, FANUC, SECS/GEM. 14-day free trial." (169)
  - Keywords (100 max): `plc,scada,s7,dnp3,ethernetip,sparkplug,nats,serial,rs485,ble,simulator,canbus,automation,industrial`
    (99; unchanged, they name protocols, not prices).
  - Description:

    > Voltrus Tools talks to the devices on your plant floor from one Mac app: poll them, watch live points and
    > trends, read the raw traffic and log it.
    >
    > FREE (COMMUNITY): Modbus TCP and RTU, MQTT and OPC UA clients, with live points, trends, traffic and logs, and
    > a historian viewer for Ignition and TimescaleDB history (3 tags at a time, the last 7 days). No account and no
    > time limit, commercial use included.
    >
    > VOLTRUS TOOLS PRO adds a simulator for every protocol (Modbus slave, MQTT broker with Sparkplug B, OPC UA server,
    > BACnet device, DNP3 outstation, S7 PLC, EtherNet/IP adapter, MTConnect agent, FANUC CNC, SECS/GEM equipment, CAN
    > bus, serial device), the clients for Siemens S7, BACnet/IP, DNP3, EtherNet/IP, NATS, serial, CAN, BLE,
    > MTConnect, FANUC FOCAS and SECS/GEM, one-click demo plants, and the full historian (16 tags, any range, CSV
    > export, compare with a live point, saved tag sets). Cloud services (profile sync, team sharing, AI register
    > mapping) come to Pro as they ship.
    >
    > Try every Pro tool free for 14 days; when the trial ends the app stays on Community. Pro is a monthly or yearly
    > auto-renewable subscription. After 12 paid months, the version you have stays yours as a permanent fallback
    > licence, also if you stop paying (cloud services need an active subscription).
    >
    > Privacy: no tracking. Once a day the app sends an anonymous usage ping (version, system, plan and a random
    > install id); the app tells you on first launch, and you can turn it off there or in Settings. Signing in with a Voltrus account is needed only to subscribe and
    > to sync connections; passwords never leave your Mac.

    Re-read it against the protocols that ship before submitting. Marketing, support and privacy URLs:
    `https://voltrus.id/voltrus-tools/`, `…/support`, `…/privacy`.
  - App Review notes (top of App Review Information): "Community (free): the Modbus, MQTT and OPC UA clients and the
    historian viewer (3 tags, the last 7 days; try 'Demo historian' on the welcome screen) work without an account. To test Pro, click 'Community · Try Pro free' at the bottom of the sidebar and choose 'Start free trial'
    (the free '14-day Trial' in-app purchase); every simulator and protocol unlocks, including 'Start demo plant' on
    the welcome screen, which starts a Modbus simulator on 127.0.0.1:5020 and a client polling it (this is why the app
    has the network.server entitlement). Subscribing needs a Voltrus account (Sign in with Voltrus, created on the
    sign-in page); demo account: <fill in>. Restore Purchases is on the Pro sheet and the About sheet."

### Before the first submission

1. Publish `https://voltrus.id/voltrus-tools/`, `/support` and `/privacy` (404 on 2026-10-26).
2. Review screenshots for the in-app purchases (the Pro sheet, `licence-not-started.png`, and the trial-ended screen,
   `licence-expired.png`, at 1280×800 or larger) and the app screenshots (1280×800, 1440×900, 2560×1600 or 2880×1800).
3. App Review information: untick "Sign-in required" (Community and the trial need none), add contact details and a
   demo Voltrus account for the subscription purchase, paste the notes above.
4. Content Rights declaration; publish the App Privacy answer.

## Direct download (licence key)

A notarized Developer ID DMG, `Voltrus-Tools-<version>-universal.dmg`, served from
`https://dl-voltrus-tools.voltrus.id/latest` (the worker serves only files matching `/voltrus[ _.-]*tools/i`). It is
the same app as the store build with the `license` feature instead of `store`: no StoreKit, no sandbox.

### States

The same states, the same gate and the same screens as the [store build](#states); only where the trial, Pro and the
prices come from differs.

| State | When | Comes from |
| --- | --- | --- |
| Not started | no trial start known on this Mac, no key | Community; the Pro sheet offers "Start free trial", "Subscribe" and the key field |
| Trial | started less than 14 days ago | "Start free trial" in the Pro sheet or an upsell |
| Expired | 14 × 24 h after the start | Community, exactly like the store build |
| Unlocked | an old licence key is activated on this Mac | the key field's Activate |

- **The trial without StoreKit.** Starting it writes its start (`Cache::start_trial`) to `licence.json` and to the
  Keychain marks (`SystemMarks`, item `com.joyodigitama.voltrus-tools.licence` / `marks`, now kept in `license`
  builds too). The earlier start and the later clock floor win, so deleting `licence.json`, rewriting it or turning
  the clock back neither restarts nor extends the trial; asking for a new trial keeps the first start. Tests in
  [`vt-store`](../crates/vt-store/src/lib.rs): `a_trial_started_on_this_mac_runs_fourteen_days_then_drops_to_community`,
  `starting_the_trial_again_never_restarts_it`, `the_keychain_marks_outlive_a_deleted_cache_without_storekit`,
  `a_clock_turned_back_before_starting_counts_from_the_latest_time_seen`.
- **The unlock is the key in the Keychain**, not the cache file: at launch a saved key unlocks at once (offline
  included), then it is validated once in the background.
- **Pro sheet**: "Enter licence key" opens a "Licence key" field with Activate (Enter in the field activates; Enter on
  the sheet activates a typed key, otherwise starts the trial or opens the pricing page), and, when the server answers
  `code: "seat_limit"`, "Move licence here" (asks once more, then calls `/license/move`). Keys are no longer sold.
  Once unlocked, the unlock sheet and About show "Remove key" (asks once more), which releases this Mac's seat and
  forgets the key; the app goes back to the trial state it had (expired, as a rule). No "Restore purchases".
- **About** says "direct download" and, unlike the store build, links to the source on GitHub.

### Licence server protocol

[`vt-store/src/license.rs`](../crates/vt-store/src/license.rs) mirrors `mt-store`'s `license` feature (the
explorer apps' licence-key DMGs), field for field:

```text
POST {server}/license/activate   { key, device_id, app_version, platform } -> { valid, activation_id?, error? }
POST {server}/license/validate   { key, activation_id, device_id, app_version, platform } -> { valid, error? }
POST {server}/license/move       { key, device_id, app_version, platform } -> { valid, activation_id?, error?, code? }
POST {server}/license/deactivate { key, activation_id, device_id }       -> { ok }
```

`platform` is `macos-aarch64` or `macos-x86_64`. As in `mt-store`, the bodies carry no app name: the worker serves
one app, so `dl-voltrus-tools` is the app. The rules:

- Validated once per launch, in the background. Only an explicit `{"valid": false}` removes the key (with a toast);
  an unreachable server, a 5xx or an answer that isn't the worker's JSON keeps the unlock, so offline buyers are
  never locked out.
- Activation needs an `activation_id` in a valid answer; without one nothing is saved. Polar's raw error JSON is
  shown by its `detail`; an unknown key reads "That licence key was not recognised."; the `seat_limit` text is shown
  whole and offers "Move licence here".
- Remove calls `/license/deactivate` best effort: the key is forgotten even offline.
- The key and its activation id (item `licence`) and a per-device id made once (item `device-id`, kept when the key
  is removed so the Mac doesn't take a new seat) are generic passwords of service `com.joyodigitama.voltrus-tools`
  in the login Keychain; on other systems (tests) they are files in `licence-key/` beside `licence.json`.

Tests run the real reqwest path against a mock HTTP server: valid, refused, unknown key, seat limit then move,
remove (online and offline), unreachable server, 5xx and garbage answers keep the unlock, explicit invalid removes
it, once per launch, and the blocking `Keys` front the app calls from its background thread.

### Configuration

[`vt-store/store.json`](../crates/vt-store/store.json), the `license` section of the explorer apps' `store.json`,
compiled into the app:

```json
{
  "license": { "server": "https://dl-voltrus-tools.voltrus.id" },
  "pro": { "api_base": "https://console.voltrus.id", "subscribe_url": "https://voltrus.id/pricing/" }
}
```

No prices: they come from the console ([Prices](#prices)).

The old Polar product is `6d83af93-bc3a-41dc-af90-51a907270790` (licence-key benefit `VOLTRUS-TOOLS`
`4f7e744a-77ed-47c2-babc-31b5dde7379b`, one activation, movable); the console's `VoltrusToolsLicence` accepts only that
benefit and `VLT-` licences of the `voltrus-tools` app.

### Sandbox and signing

No App Sandbox: hardened runtime with [`packaging/entitlements.dmg.plist`](../packaging/entitlements.dmg.plist),
which is empty. Network, serial, USB (gs_usb CAN adapters) and Bluetooth need no entitlement outside the sandbox; macOS asks the user through
`NSLocalNetworkUsageDescription` and `NSBluetoothAlwaysUsageDescription`, both in
[`packaging/Info.plist`](../packaging/Info.plist) (`build-dmg.sh` checks them). The bundle id is the store's,
`com.joyodigitama.voltrus-tools`. Data lives in the real home folder (`vt_app_core::store::default_path()` from
`$HOME`), not in a container, so a Mac that ran the store build keeps two separate workspaces.

```bash
scripts/build-dmg.sh bundle dist-dmg                                        # cargo build --features license for both targets, lipo, bundle
ASC_KEY_ID=… ASC_ISSUER_ID=… ASC_KEY_PATH=… \
  scripts/build-dmg.sh package "dist-dmg/Voltrus Tools.app" dist-dmg --notarize   # Developer ID, DMG, notarize, staple
```

The bundle carries the `voltrus` command-line tool as `Contents/MacOS/voltrus` (crate `vt-cli`, built with the same
`license` feature; [cli.md](cli.md)); **Voltrus Tools ▸ Install Command-Line Tool…** links it into `/usr/local/bin`
with an administrator's approval. `package` signs it first (hardened runtime, timestamp, identifier
`com.joyodigitama.voltrus-tools.cli`): notarization wants every executable signed, and signing the app doesn't sign
it. Reading the app's Keychain items (the sign-in, saved connection passwords) from `voltrus` makes macOS ask once.

`package` signs the app (Developer ID Application, hardened runtime, timestamp), packs it with an Applications link
into `Voltrus-Tools-<version>-universal.dmg`, signs the DMG, submits it to `notarytool` with the App Store Connect
API key, staples it and checks it with `spctl`.

### Release

1. Bump `version` in `apps/voltrus-tools/Cargo.toml` (`[workspace.package]`) and merge to `main`.
2. Build, sign, notarize and upload the DMG as a run artifact, with the Windows and Linux downloads beside it:

   ```bash
   gh workflow run release.yml -R VoltrusID/voltrus-explorers --ref main \
     -f app=voltrus-tools -f appstore=false -f dmg=true -f windows=true -f linux=true
   ```

   `windows`: `scripts/build-windows.ps1` builds `Voltrus-Tools-<version>-windows-<x64|arm64>-setup.exe` (NSIS,
   `packaging/windows/installer.nsi`: per user, Start menu, the two link schemes, an uninstaller) and
   `-portable.zip` with the `license` feature, unsigned (SmartScreen warns once); `scripts/smoke-windows.ps1` installs
   each on a Windows runner of its architecture, checks `--version`, the registry, a link reaching the running
   instance, Try demo (`--demo try-demo`, and `voltrus demo` headless: 9 of 9 points good), then uninstalls.
   `linux`: `scripts/build-appimage.sh` builds `Voltrus-Tools-<version>-linux-x86_64.AppImage` on ubuntu-22.04
   (linuxdeploy), and `scripts/smoke-linux.sh` starts it under Xvfb with Mesa's software Vulkan (first screen,
   desktop entry, Try demo, `voltrus demo`). Screenshots are in the `*-smoke-*` artifacts.

   (`appstore` defaults to true; leave it on to build the store `.pkg` in the same run.) The `voltrus-tools` job
   bundles before any secret is on the runner, then imports the `DEVELOPER_ID_*` identity with
   `scripts/ci-keychain.sh` and runs `build-dmg.sh package --notarize`. `github_release=true` is refused: the DMG is
   sold, not put on GitHub. The run summary prints the publish command.
3. Publish it to the download worker, locally with your Cloudflare login:

   ```bash
   scripts/publish-direct.sh voltrus-tools <version> --run <run id>
   # or, from downloaded and unzipped artifacts (gh run download can drop the connection on big files):
   scripts/publish-direct.sh voltrus-tools <version> <folder>
   ```

   The Windows and Linux files in the run (or folder) are uploaded beside the DMG and served at
   `/latest?platform=windows`, `windows-portable`, `windows-arm64`, `windows-arm64-portable` and `linux`.

   That script's `voltrus-tools` entry and the `dl-voltrus-tools` worker (bucket, `/latest`, the `/license/*`
   routes against the Polar product) are set up separately, outside this app.

   It also writes the version's "notify only" update rows (`darwin-aarch64-update`, `darwin-x86_64-update`: the DMG,
   no signature; `windows-x86_64-update`, `windows-aarch64-update`, `linux-x86_64-update`: the installer and the
   AppImage). Copies from 1.4.5 on (`license` builds on a Mac, `vt-store` `update_check`) ask
   `dl-voltrus-tools.voltrus.id/update/darwin/<arch>/<their version>` at most once a day; the worker (`notifyOnly`)
   answers with the newer version and `/latest`, and the app shows a banner with "What's new" (this version's
   `changes/released/voltrus-tools/<version>.md` on GitHub) and "Download" (`/latest` in the browser). Nothing is
   installed. A DMG published without those rows announces nothing; to add them for a version already published:

   ```bash
   scripts/publish-direct.sh voltrus-tools <version> --feed-only
   ```

   Windows and Linux copies from 1.4.7 on ask `/update/windows/<x86_64|aarch64>/…` and `/update/linux/x86_64/…` the
   same way; their "Download" opens `/latest?platform=windows` (`windows-arm64`, `linux`). The Mac App Store build has
   no check (`#[cfg(not(feature = "store"))]`).

   On Linux the AppImage writes `~/.local/share/applications/id.voltrus.tools.desktop` at launch (its path, the
   `voltrus-voltrus-tools:` and `voltrus-tools:` schemes, `xdg-mime default`) so the browser's sign-in redirect
   reaches it; a second launch hands its link to the running one over `$XDG_RUNTIME_DIR/id.voltrus.tools.sock`. On
   Windows the installer registers the schemes; a portable copy registers them for itself when sign-in starts. Linux
   keeps the trial's marks in `licence.json` only (no Keychain or Credential Manager).

## Microsoft Store (Windows)

CI's `windows` job builds the MSIX (`scripts/build-msix.ps1`, artifact
`voltrus-tools-msix`): unsigned for Partner Center, plus a test-signed copy
for sideloading. The Partner Center identity values, the submission dry run
and the deep link registration of the unpackaged exe are in
[`packaging/windows/README.md`](../packaging/windows/README.md). The package carries `voltrus.exe` (`-Cli`) with an
app execution alias, so `voltrus` runs from any terminal once it is installed; CI checks the alias. The unpackaged
build ships `voltrus.exe` next to `voltrus-tools.exe` (add the folder to `PATH`). More in
[`packaging/windows/README.md`](../packaging/windows/README.md).
