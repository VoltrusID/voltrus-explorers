# Releases

All builds run on GitHub-hosted `macos-15` runners. No local Mac is needed.

| Workflow | Trigger | Secrets | Does |
| --- | --- | --- | --- |
| `ci.yml` | push to `main`, pull requests, manual | none | what a change touches (`scripts/ci/affected.ts`): crate tests, frontend typecheck/build/tests (Linux, the required `test`), crate tests and `cargo check` of the touched apps (macOS), the touched Windows apps' installers (Windows), Voltrus Tools (`voltrus-tools.yml`). Main, manual runs and pull requests labelled `full-ci`: everything, plus every app's unsigned universal bundle in one macOS job (`macos-bundles`). `ci-ok` sums it up |
| `release.yml` | manual only | environment `release` | Mac App Store `.pkg`, notarized Developer ID `.dmg`, iOS IPA of the apps that ship on iOS (Modbus Poll and BACnet Explorer; iPhone and iPad); optional App Store Connect upload and GitHub Release (never for Serial Monitor, BLE Inspector, CNC Explorer and SECS/GEM Explorer, see below) |

Voltrus Tools (the GPUI suite in `apps/voltrus-tools`) has its own Mac App Store path: `release.yml` with
`app=voltrus-tools`, a 14-day trial and a one-time unlock through StoreKit 2. See
[apps/voltrus-tools/docs/release.md](../apps/voltrus-tools/docs/release.md).

## Running a release

1. Bump `version` in `apps/<app>/src-tauri/tauri.conf.json` and `apps/<app>/package.json`, run
   `bun run release:prepare <app>` (turns the pending notes in `changes/` into `changes/released/<app>/<version>.md`;
   CI refuses a version bump without it), review that file, merge to `main`.
2. Run:

   ```bash
   gh workflow run release.yml -R VoltrusID/voltrus-explorers -f app=bacnet-explorer \
     -f appstore=true -f dmg=true -f ios=true -f upload=true -f github_release=true
   gh workflow run release.yml -R VoltrusID/voltrus-explorers -f app=modbus-poll \
     -f appstore=true -f dmg=true -f ios=true -f upload=true -f github_release=true
   ```

3. In App Store Connect, pick the uploaded build for the new version, put the app's note from
   [docs/app-review/network-server-notes.md](app-review/network-server-notes.md) at the top of App Review Information ›
   Notes (Apple's automated check rejects `network.server` under 2.4.5 without it), and submit it for review.

Build numbers (`CFBundleVersion`) are the Unix time of the build, the scheme the earlier App Store builds used, so they
always increase.

## App Store apps: the direct DMG for licence-key buyers

Modbus Poll, BACnet, DNP3 and EtherNet/IP Explorer are sold on the Mac App Store and, to people who bought a licence key
(Polar or a console VLT key), as a direct DMG. Their `dl-<app>.voltrus.id/latest` sends Macs to the store listing;
`/latest?channel=direct&platform=mac-arm|mac-intel` serves the DMG (the thanks pages link that).

Every release builds both from the same version: `release.yml` with `appstore=true upload=true dmg=true`
(`github_release` stays off: the DMG takes a licence key). The DMG is built with `--features license,updater`
(`store.json` `license` section, `tauri.updater.conf.json`, unsandboxed with `entitlements.dmg.plist`), then
`scripts/publish-direct.sh <app> <version> --run <id>` puts it and its signed update package in the app's bucket, so
direct copies update themselves from the worker's feed and never from the App Store. The console row comes from the
App Store release (`console.ts publish <app> <version> --source appstore`), not from publish-direct.

The MacTools-era DMGs (Modbus Poll 1.3.4, BACnet 1.1.0, DNP3 1.2.3, EtherNet/IP 1.4.4) trusted per-app updater keys.
Only DNP3's survives (`~/.config/tauri/from-presale-backup/dnp3-explorer.key`): users of the other three download the new
DMG once by hand.

## Console: What's new

Every release is recorded in the Voltrus console (D1 `voltrus-console`, table `app_releases`), which feeds
[console.voltrus.id/app/whats-new](https://console.voltrus.id/app/whats-new) and the Licenses page download dialog.
`bun scripts/release/console.ts publish <app> <version>` writes the row from `changes/released/<app>/<version>.md`
with your own Cloudflare login; it is idempotent (a second run updates the notes and files, keeps the date) and
`--dry-run` prints the SQL instead.

| Release path | Recorded by |
| --- | --- |
| Direct download (`scripts/publish-direct.sh`) | the script, after `/latest` serves the new file |
| Voltrus PLC (`scripts/publish-plc.sh`) | the script, after the upload |
| GitHub Release (Modbus Poll Mac) | `bun scripts/release/console.ts publish <app> <version> --source github` (the job summary prints it) |
| Modbus Poll for Windows | `bun scripts/release/console.ts publish modbus-poll-windows <version>` (printed in the summary) |
| Mac App Store (BACnet, DNP3, EtherNet/IP Explorer, Modbus Poll) | `bun scripts/release/console.ts publish <app> <version> --source appstore` once Apple has released the version |

The CI secrets never include a Cloudflare token: the row is written by whoever publishes, like the download worker's
own rows.

## What the release job does

- `scripts/ci-keychain.sh` writes the App Store Connect key to `~/.appstoreconnect/private_keys/` and imports the three
  signing identities into a temporary keychain; the last step deletes both.
- `scripts/asc-profile.py` gets (or creates) the provisioning profile `voltrus-ci <type> <bundle id> <cert id>` through
  the App Store Connect API, so profiles never need downloading by hand.
- `scripts/build-macos.sh <app> appstore|dmg|unsigned` builds the universal `.app` with Tauri, then signs it:
  - `appstore`: builds with `--features store` (Pro sold through StoreKit, see below), embeds the profile, signs with
    Apple Distribution and entitlements from `src-tauri/entitlements.plist` plus the profile's application/team
    identifier, packs a `.pkg` signed with the Mac Installer identity, then validates it against App Store Connect
    (or uploads it with `upload=true`).
  - `dmg`: signs with Developer ID (hardened runtime), packs and signs the DMG, notarizes it with `notarytool`
    (API key) and staples it. Apps with a `license` feature in `src-tauri/Cargo.toml` (Serial Monitor, BLE Inspector, CNC Explorer, SECS/GEM Explorer, CAN Explorer, Logic Analyzer, EtherCAT Explorer)
    are built with `--features license` (Pro by licence key, see below); every other app's DMG has everything unlocked.
- iOS: `apps/<app>/scripts/build-ios.sh` (always `--features store`) for the selected app, with Tauri's manual signing
  (`IOS_CERTIFICATE`, `IOS_CERTIFICATE_PASSWORD`, `IOS_MOBILE_PROVISION`). The profile is made for the bundle id in the
  app's `tauri.conf.json`. CI (`ci.yml`) also runs `cargo check --target aarch64-apple-ios` for every app that ships on iOS (Modbus Poll, BACnet Explorer), in `macos-bundles` (main and `full-ci`).
- BACnet Explorer on iOS needs Apple's multicast entitlement for Who-Is scanning: see [ios-multicast.md](ios-multicast.md).
  Until it is granted the build simply leaves it out; connecting by IP address works either way.

## File access in the sandbox

The App Store builds run in the App Sandbox, where `<input type=file>` and `<a download>` blobs reach nothing. All CSV
import/export (read blocks, comm log, traffic, BACnet trend logs) goes through `@mactools/ui`'s `saveTextFile` /
`openTextFile`: a native save/open panel (`tauri-plugin-dialog`) grants access to exactly the path the user picks and
`tauri-plugin-fs` reads or writes it. Both apps therefore carry
`com.apple.security.files.user-selected.read-write` in `src-tauri/entitlements.plist`, register both plugins in their
Rust builder, and allow `dialog:allow-open|save` and `fs:allow-read|write-text-file` in `src-tauri/capabilities/`
(the fs permissions have no static scope: only dialog-picked paths are reachable). UI only reports "Saved" after the
write succeeded.

## OPC UA Explorer: sandbox notes

The OPC UA client and the built-in server keep their certificates and keys under `<app data dir>/pki/` (`client/`,
`server-<port>/`), set once at startup with `mt_opcua::pki::set_root`. In the App Store build the app data directory is
inside the container, so the folder is writable and survives restarts (the old build used the temp directory, which
the system clears). The built-in server needs `com.apple.security.network.server`; keep it and, if App Review's
scanner asks, answer with its note in [docs/app-review/network-server-notes.md](app-review/network-server-notes.md) (the server
binds a TCP listener only when the user starts server mode).

## Pro (in-app purchase and licence key)

**Serial Monitor, BLE Inspector, CNC Explorer, SECS/GEM Explorer, CAN Explorer, Logic Analyzer, EtherCAT Explorer, MQTT Explorer, NATS Explorer, OPC UA Explorer and S7 Explorer are distributed through the Voltrus console and landing page only.**
Apple rejected Serial Monitor and BLE Inspector under guideline 4.3 (Spam) and those App Store submissions were withdrawn;
CNC Explorer and SECS/GEM Explorer are sold direct from the start. They are not on GitHub Releases either:
the notarized DMG is free for anyone to download, without signing in, from `https://dl-serial-monitor.voltrus.id/latest`
`https://dl-ble-inspector.voltrus.id/latest`, `https://dl-cnc-explorer.voltrus.id/latest` and `https://dl-secsgem-explorer.voltrus.id/latest` (linked from voltrus.id and console.voltrus.id), and Pro is a licence
key sold through Polar in the console (one-time, USD 4.99 each for Serial Monitor and BLE Inspector, USD 39.99 each for CNC Explorer and SECS/GEM Explorer, one Mac; Pro features as in the README; CNC Explorer's Polar product is `6f42df6e-6dd2-46f1-af23-72d2e074534c`, keys `VOLTRUS-CNC-...`; SECS/GEM Explorer's is `a7bfae63-8d11-4e19-bae7-f7b1b41cade4`, keys `VOLTRUS-SECS-...`). The `store.json` files
keep the App Store product ids below, unused; do not dispatch `appstore=true` for any of them, and do not publish their
DMGs on GitHub (`release.yml` refuses `github_release=true` for them).

Release one of them:

1. Bump the version as above and merge to `main`.
2. Build the notarized DMG (built with `--features license`; `github_release` must stay off):

   ```bash
   gh workflow run release.yml -R VoltrusID/voltrus-explorers --ref main -f app=serial-monitor \
     -f appstore=false -f dmg=true -f ios=false -f upload=false -f github_release=false
   ```

3. Publish it to the app's download worker, locally with your own Cloudflare login (`npx wrangler login`) and `gh`:

   ```bash
   scripts/publish-direct.sh serial-monitor 1.6.0 --run <workflow run id>     # or a local path to the .dmg
   scripts/publish-direct.sh ble-inspector 1.3.0 --run <workflow run id>
   scripts/publish-direct.sh cnc-explorer 1.0.0 --run <workflow run id>
   scripts/publish-direct.sh secsgem-explorer 1.0.0 --run <workflow run id>   # refuses until DB_ID is set, see below
   ```

   The script downloads the run artifact, checks the notarization (on macOS), uploads the DMG to the R2 bucket
   (`serial-monitor-releases`, `ble-inspector-releases`, `cnc-explorer-releases`, `secsgem-explorer-releases`) and writes the `releases` and `release_files`
   (`darwin-aarch64`, `darwin-x86_64`) rows to D1 (`serial-monitor-releases-db`, `ble-inspector-releases-db`, `cnc-explorer-releases-db`, `secsgem-explorer-releases-db`), then
   checks that `/latest` redirects to the new file. Beside each download it uploads its SHA-256 as `<file name>.sha256`
   (`/releases/<file name>.sha256`). `--dry-run` prints what it would do. The run id is in the
   workflow summary and the run's URL.

### Pro by licence key (`license` feature)

- `crates/mt-store` with `--features license` (exclusive with `store` and `keys`): Pro is a licence key activated against the
  app's download worker, the same `POST /license/activate` and `/license/validate` service the older MacTools builds
  used (`license` section of `src-tauri/store.json`: `server`, `buy_url`, `price`). Keys are Polar licence keys or
  console `VLT-XXXXX-XXXXX-XXXXX` licences (app slugs `serial-terminal`, `ble-inspector`, `mactools`; CNC Explorer uses Polar keys `VOLTRUS-CNC-...`; SECS/GEM Explorer will use Polar keys of its own product; CAN Explorer uses `VOLTRUS-CAN-...`; Logic Analyzer uses `VOLTRUS-LOGIC-...`; EtherCAT Explorer uses `VOLTRUS-ETHERCAT-...`).
- The key, its activation id and a per-device id are kept in the macOS Keychain (the app's own generic-password items,
  sandbox-safe); other platforms use files under the app data directory. The key is validated once per launch.
  An unreachable server, a 5xx or an unreadable answer keeps Pro (a paying user is never locked out offline); only
  an explicit `{"valid": false}` removes the key and locks Pro.
- Frontend: the same key flow as the Windows build (`keys`, see Windows below). `store_status` reports `activation: true`,
  `buy_url`, `price` and `reason: "key"` once unlocked, but `store: false`: a DMG is not an App Store build, so the virtual
  port and the GitHub source link stay. `store_activate(key, relocate?)` and `store_deactivate()` return the new
  status. `ProProvider` (`packages/mt-ui/src/pro.tsx`) shows Buy Pro (opens the console checkout in the browser through
  `connect_open_url`, which both apps provide in `system.rs`), a licence-key field with Activate, and Remove key in
  `ProAboutRow`. A refused second device (`code: "seat_limit"`) shows the server's text, which offers "Move licence
  here" (`POST /license/move`).
- Remove key only forgets the key on the device: the download workers have no deactivate endpoint, so the activation
  seat stays used on the server side until the licence is moved or released in the console.
- `store`, `keys` and `license` are mutually exclusive features of `mt-store` (compile error otherwise).
- Tests: `cargo test -p mt-store --features license` (mock licence server: valid, invalid, network failure keeps Pro).
- Console rule (voltrus-console `docs/licence-keys.md`): never detach a Polar licence-key benefit from a product that
  has buyers; retire a product by archiving it.

### S7 Explorer on the Mac App Store again (new record, 2026-12)

S7 Explorer is the one test of an Explorer back on the Mac App Store, under a new record: **Voltrus S7 Explorer**,
bundle id `id.voltrus.s7-explorer` (SKU `voltrus-s7-explorer`), Pro = non-consumable `id.voltrus.s7explorer.pro`
(USD 29.99). The removed record's bundle id, SKU and IAP can never be used again. The App Store build takes its
identifier from `src-tauri/tauri.appstore.conf.json` (build-macos.sh `appstore` and release.yml's profile step read
it); the direct DMG keeps `com.joyodigitama.s7-explorer`, its licence key and dl-s7-explorer. Release both with
`release.yml app=s7-explorer appstore=true upload=true dmg=true`, then `scripts/publish-direct.sh s7-explorer <v>
--run <id>`. No other Explorer goes back to the App Store until S7 passes review.

### MQTT, NATS, OPC UA and S7 Explorer: direct download, Pro by licence key

Apple rejected MQTT Explorer, NATS Explorer, OPC UA Explorer and S7 Explorer (Mac, and iOS for the last two) under
guidelines 4.3 (Spam) and 4.2.6 in October 2026. Their App Store Connect records were removed on 2026-11-05, together with
Serial Monitor, BLE Inspector and CNC Explorer, so the bundle ids can never be used for an App Store app again. Never
dispatch `appstore=true`, `ios=true` or `upload=true` for them.

They are released like the four apps above: `release.yml` with `dmg=true` builds them with `--features license`, and
`scripts/publish-direct.sh <app> <version> --run <id>` publishes the DMG to `dl-<app>.voltrus.id` (R2 `<app>-releases`,
D1 `<app>-releases-db`). Pro is a USD 29.99 one-time licence sold through the console. Their Polar products are the
old MacTools ones (`ce586f76-...` MQTT, `b5bea778-...` NATS, `857662be-...` OPC UA, `2d0fb063-...` S7). OPC UA's carries
a licence-key benefit, so its buyers keep their Polar keys; MQTT, NATS and S7 buyers get console `VLT-` licences. The
console entrypoints are `MqttExplorerLicence`, `NatsExplorerLicence`, `OpcuaExplorerLicence` and `S7ExplorerLicence`.

The App Store products below stay unused for these eight apps.

| App | Product id (non-consumable) | Price |
| --- | --- | --- |
| BACnet Explorer | `com.joyodigitama.bacnetexplorer.pro` | USD 19.99 (recommended; set when `free_since` is set, previous buyers are grandfathered) |
| EtherNet/IP Explorer | `com.joyodigitama.enipexplorer.pro` | USD 14.99 |
| Modbus Poll | `com.joyodigitama.modbuspoll.pro` | USD 14.99 (recommended; set when `free_since` is set; one purchase covers macOS and iOS) |
| NATS Explorer | `com.joyodigitama.natsexplorer.pro` | removed with the app on 2026-11-05 (was USD 9.99) |
| DNP3 Explorer | `com.joyodigitama.dnp3explorer.pro` | USD 19.99 (the app is still paid at 1.2.x; `free_since` is `1.3.0`) |
| BLE Inspector | `com.joyodigitama.bleinspector.pro` | removed with the app on 2026-11-05 (was USD 4.99) |
| S7 Explorer | `com.joyodigitama.s7explorer.pro` | removed with the app on 2026-11-05 (was USD 19.99); the new App Store record uses `id.voltrus.s7explorer.pro`, USD 29.99 |
| Serial Monitor | `com.joyodigitama.serialmonitor.pro` | removed with the app on 2026-11-05 (was USD 4.99) |
| MQTT Explorer | `com.joyodigitama.mqttexplorer.pro` | removed with the app on 2026-11-05 (was USD 4.99) |
| OPC UA Explorer | `com.joyodigitama.opcuaexplorer.pro` | removed with the app on 2026-11-05 (was USD 9.99) |
| CNC Explorer | `com.joyodigitama.cncexplorer.pro` | unused: sold direct by licence key, USD 39.99 (`free_since` is `1.0.0`, ignored by the direct build) |
| SECS/GEM Explorer | `com.joyodigitama.secsgemexplorer.pro` | unused: sold direct by licence key, USD 39.99 (`free_since` is `1.0.0`, ignored by the direct build; macOS only, Beta) |
| CAN Explorer | `com.joyodigitama.canexplorer.pro` | unused: sold direct by licence key, USD 39.99 (`free_since` is `1.0.0`, ignored by the direct build; macOS only) |
| Voltrus Logic Analyzer | `com.joyodigitama.logicanalyzer.pro` | unused: sold direct by licence key, USD 39.99 (`free_since` is `1.0.0`, ignored by the direct build; no App Store build planned) |
| MC & FINS Explorer | `com.joyodigitama.mcfinsexplorer.pro` | unused: sold direct by licence key, USD 29.99 (`free_since` is `1.0.0`, ignored by the direct build; no App Store build planned) |
| EtherCAT Explorer | `com.joyodigitama.ethercatexplorer.pro` | unused: sold direct by licence key, USD 39.99 (`free_since` is `1.0.0`, ignored by the direct build; no App Store build possible) |

SECS/GEM Explorer's download worker (`secsgem-explorer-updates`, R2 `secsgem-explorer-releases`, D1
`secsgem-explorer-releases-db` `2e0b346e-3f23-4be2-a766-376da02407cc`) lives in the MacTools repo next to the other three.
The bundle is named
`SECS-GEM Explorer.app` (a `/` cannot be part of a file name); the window title and the app's texts say SECS/GEM Explorer.

CAN Explorer's download worker (`can-explorer-updates`, R2 `can-explorer-releases`, D1 `can-explorer-releases-db`
`10bb22f1-210e-4d20-b0ae-557ccb980cdc`) lives in the MacTools repo next to the others. Its Polar product is
`5c939561-9bf7-49f2-80f7-b99a82e212ca` (licence-key benefit `VOLTRUS-CAN`, `c6fb8a43-eb56-4164-b2e0-3663889cc129`, one
activation); the console licence entrypoint is `CanExplorerLicence` (voltrus-console migration `0066_can_explorer.sql`).
Up to 1.1.x the DMG was sandboxed and needed `com.apple.security.device.serial` (SLCAN adapters) and `com.apple.security.device.usb`
(gs_usb adapters). From 1.2.0 the DMG updates itself and is signed with `src-tauri/entitlements.dmg.plist`, without the App
Sandbox (a sandboxed app cannot replace its own bundle); its release also publishes a signed update package. See
[updates.md](updates.md).

Voltrus Logic Analyzer's download worker (`logic-analyzer-updates`, R2 `logic-analyzer-releases`, D1
`logic-analyzer-releases-db` `1afeb2c1-525b-4834-b3f1-0bc441182717`) lives in the MacTools repo next to the others. Its
Polar product is `3233bac5-95dd-4f7d-9186-06d45c6bfa2a` (licence-key benefit `VOLTRUS-LOGIC`,
`e034fc3b-6df2-4320-bb14-c196e29873ce`, one activation); the console licence entrypoint is `LogicAnalyzerLicence`
(voltrus-console migration `0067_logic_analyzer.sql`). 1.0.0 was published on 2026-11-11 (Release run 42939557815,
DMG sha256 `720e45e6…62f041`) and the console product was switched on the same day. The DMG needs `com.apple.security.device.usb` (FX2 boards). It is a direct download only (no App Store build)
and bundles the GPL-2.0+ fx2lafw firmware; the matching source must stay downloadable at
`https://dl-logic-analyzer.voltrus.id/releases/source/sigrok-firmware-fx2lafw-0.1.7.tar.gz` for three years after the
last DMG that bundles it (`apps/logic-analyzer/FIRMWARE.md`); the R2 lock rule `gpl-source-keep` retains
`source/` indefinitely.

MC & FINS Explorer's download worker (`mc-fins-explorer-updates`, R2 `mc-fins-explorer-releases`, D1
`mc-fins-explorer-releases-db` `78d2979a-425d-4b0d-818d-85dabf506f69`) lives in the MacTools repo next to the others. Its
Polar product is `14f440e3-f56c-4a6e-bccf-bb8567b92ab3` (USD 29.99, licence-key benefit `VOLTRUS-MCFINS`,
`7957abe0-374a-4580-bd9f-9ce482c3c156`, one activation); the console licence entrypoint is `McFinsExplorerLicence`
(voltrus-console migration `0070_mc_fins_explorer.sql`). The bundle is `MC-FINS Explorer.app` (no `&` in file names or
R2 keys; the window title says MC & FINS Explorer). The DMG needs no device entitlements (network client and server
only: the simulator listens on TCP/UDP 5000 and 9600).

EtherCAT Explorer's download worker (`ethercat-explorer-updates`, R2 `ethercat-explorer-releases`, D1
`ethercat-explorer-releases-db` `6ca6c99d-b55c-4cf7-9173-ee66a7dfbe86`) lives in the MacTools repo next to the others. Its
Polar product is `0e3a1912-178a-42ac-9d1c-23af2b1f0c22` (licence-key benefit `VOLTRUS-ETHERCAT`,
`59cb2ac1-903d-4ecf-9fa5-c4f313fa38d0`, one activation); the console licence entrypoint is `EthercatExplorerLicence`
(voltrus-console migration `0069_ethercat_explorer.sql`). The DMG has no App Sandbox (no `com.apple.security.app-sandbox`
in `entitlements.plist`, on purpose): the app opens `/dev/bpf*` for raw Ethernet, which a sandboxed app cannot, so there is no App Store build.

- Only App Store builds (`--features store`) and the licence-key DMGs (`--features license`) lock Pro features; source,
  CI builds and the DMGs of the other apps have everything unlocked.
  The logic is `crates/mt-store` (Rust) and `packages/mt-ui/src/pro.tsx` (`ProProvider`, `requirePro`).
- Each app's `src-tauri/store.json` holds the product id and the free cut-over. While `free_since` is `null` the app is
  still paid, so every store install counts as Pro and the store builds behave exactly as before.
- Both products are `READY_TO_SUBMIT` (localization, price, all territories and a review screenshot of the Pro dialog
  are set). Submit each together with the app version that turns the app free: while the app is still paid, every
  store install is Pro, so a reviewer could not see or test the purchase.
- App Review: store builds contain no license keys, no outside payment and no link to the direct-download builds (the About
  window shows the GitHub source link only outside App Store builds). Keep it that way, and keep the App Store support/marketing
  pages free of other ways to buy the same features.

For BACnet Explorer `free_since.ios_build` stays `null` for now: the iOS app has never been paid, and `null` means "every
store install is Pro". Set it together with `macos_version` when the Mac app goes free, using the Unix time of the first
iOS build that should be free (see below).

### Switching an app to free

Do it with a new app version, never by changing the price alone (receipts carry the version first downloaded):

1. In `store.json` set `free_since.macos_version` to the new version (e.g. `"1.4.0"`). For Modbus Poll also set
   `free_since.ios_build` to the current Unix time (`date +%s`): iOS receipts carry the build number, our build
   numbers are Unix times, so every earlier (paid) build is below it and every later build above it.
2. Release that version (`upload=true`) with the Pro product attached, submit for review.
3. When it is approved, set the app price to Free in App Store Connect and release the version at the same time.

Anyone whose original download is older than `free_since` keeps Pro without paying again ("grandfathered", read from
the App Store receipt on the device); everyone else gets the free tier plus the Pro purchase.

## Windows (Modbus Poll)

Modbus Poll's Windows build is its own product with its own version. It is sold direct (below) and, from the
Microsoft Store edition on, also in the Store (see "Microsoft Store (Modbus Poll)").

- `ci.yml` runs the crate and frontend tests on `windows-latest` (`test-windows`), builds the installer and portable zip
  for x64 and ARM64 (`windows`, ARM64 is cross-compiled on the x64 runner) and installs, starts and uninstalls them on a
  real Windows x64 and Windows ARM64 runner (`windows-smoke`, `scripts/smoke-windows.ps1`).
- Release: `gh workflow run release.yml --ref main -R VoltrusID/voltrus-explorers -f app=modbus-poll -f appstore=false -f dmg=false -f windows=true -f github_release=true`.
  It builds with `scripts/build-windows.ps1`, smoke-tests, then publishes GitHub Release `modbus-poll-windows-v<version>`
  with `Modbus-Poll-<version>-windows-{x64,arm64}-{setup.exe,portable.zip}` and `SHA256SUMS.txt`. The Windows build has its own
  version: `version` in `apps/modbus-poll/src-tauri/tauri.windows.conf.json` overrides `tauri.conf.json` (which the Mac and iOS builds read) for
  Windows only, and `build-windows.ps1` and the release job read it from there. Bump it for a Windows release; the Mac version
  is untouched.
- **Signing** is wired but off: see [Windows code signing](#windows-code-signing). Until it is on, SmartScreen shows
  "Windows protected your PC" and the release notes and the portable README explain "More info, Run anyway" (both
  switch to "code-signed" text by themselves once signing is on; the landing page has to be edited by hand).
- **Pro by licence key** (`keys` Cargo feature, `crates/mt-store/src/key.rs`, `apps/modbus-poll/src-tauri/keys.json`).
  The free tier is the same as the Mac free tier (the limits live in `apps/modbus-poll/src/limits.ts`). A key is the
  console licence `VLT-XXXXX-XXXXX-XXXXX` issued by the console product "Modbus Poll for Windows Pro" (app slug
  `modbus-poll-windows`, USD 14.99, Polar product `33cc2e8b-ba2c-4393-866f-2199b28226b1`), or a Mac direct-sale key
  (`VOLTRUS-MODBUS-<uuid>` from Polar, or a `VLT-` licence of the Mac app); Mac App Store purchases have no key and are not covered.
  Entering it in the app calls `POST https://dl-modbus-poll.voltrus.id/license/activate` with `app: "modbus-poll-windows"`; the
  worker forwards to the console licence service (`voltrus-console/src/lib/modbus-licence.ts`) and the app stores
  `license.json` (key, activation id, hash of the Windows `MachineGuid`) in its data directory. A licence is one device
  across Mac and Windows: a second device is refused (`code: "seat_limit"`) and the app offers "Move licence here"
  (`POST /license/move`), which releases the other device after the user confirms; the console Licenses page has
  "Deactivate old device". At the first `store_status` of a launch the app asks `/license/validate`; a definitive "no" (moved,
  refunded, expired) deletes `license.json` and Pro locks, any other answer (offline, server error) changes nothing. So
  a released PC loses Pro at its next online launch, and a PC that stays offline keeps Pro. A copied `license.json` does
  nothing on another PC. The source is open, so this is an honest licence check, not copy protection.
- Store builds (`--features store`) never contain the keys code, the keys config or the buy link.
- `Modbus Poll.exe --smoke [file]` runs a headless self-test (TCP master and slave on loopback, serial listing);
  `--smoke-license [file]` asks the live licence server about a made-up key. Both exit 0 on success.
- Not done on Windows: a signing certificate (see below), auto-update (the updater needs a signing key and a feed), the virtual RTU port (a pty,
  macOS only) and keeping a Connect sign-in across restarts (tokens live in memory outside macOS and iOS).

## Microsoft Store (Modbus Poll)

"Voltrus Modbus Poll" in the Microsoft Store is **paid upfront** (the US$19.99 tier, as on the Mac App Store) with
every Pro feature on. The listing, pricing and the owner's submission steps are in the Voltrus workspace's
`exports/windows-push-2026-12/ms-store-modbus-poll.md`.

- `msstore` Cargo feature (`crates/mt-store` `msstore`): `store_status` is always Pro (`reason: paid`), no licence
  key, no checkout link, no price, no updater (the Store updates the package). The usage ping adds `build=ms-store`;
  "Only in Voltrus Tools" shows no plans or prices (`ms_store` channel). It excludes `store`, `keys` and `license`.
- Build: `gh workflow run release.yml --ref main -R VoltrusID/voltrus-explorers -f app=modbus-poll -f appstore=false -f dmg=false -f msstore=true`.
  `scripts/build-msix-modbus-poll.ps1 -TestSign` builds x64 and ARM64 exes, renders the logos from
  `src-tauri/icons/icon-1024.png`, fills `apps/modbus-poll/packaging/windows/AppxManifest.xml` and bundles both into
  `Modbus-Poll-<windows version>.msixbundle` (unsigned; the Store signs it). Artifacts:
  `modbus-poll-msstore-<run>` (the bundle to upload, both `.msix`, `store/StoreLogo-300x300.png`),
  `modbus-poll-msstore-sideload-<run>` (test-signed bundle + `.cer`) and `modbus-poll-msstore-screenshots-<run>`.
- Identity: repository variables `MSIX_IDENTITY_NAME_MODBUS_POLL` (per app) and `MSIX_PUBLISHER`,
  `MSIX_PUBLISHER_DISPLAY_NAME` (shared with Voltrus Tools), from Partner Center → the app → Product identity. Unset,
  the bundle uses stand-ins: it sideloads but Partner Center refuses it.
- Smoke (`scripts/smoke-msix-modbus-poll.ps1`, x64 and ARM64 runners): installs the test-signed bundle, runs
  `modbus-poll --smoke` through the package's app execution alias, starts the app from its Start menu entry, waits
  for WebView2, uninstalls. On x64 it also starts `modbus-poll --demo <polling|trend|traffic|slave>` (a simulated
  PM5560 meter on 127.0.0.1:1502, the master polling it, `apps/modbus-poll/src/demo.ts`) and captures each window
  at 1440 × 900 for the Store listing. `--demo` works only in builds that sell nothing in the app (Microsoft Store
  and source builds).
- MinVersion is Windows 10 2004 (10.0.19041): an MSIX can't install WebView2, which ships with Windows 11 and every
  supported Windows 10.

## Windows (the licence-key explorer apps)

An app has a Windows build when it has `apps/<app>/src-tauri/tauri.windows.conf.json` (the NSIS settings; list it in
`WINDOWS_APPS` in `scripts/ci/affected.ts` too, a test checks they agree). Today: MQTT Explorer, OPC UA Explorer, S7 Explorer, Serial Monitor, CAN Explorer (SLCAN, gs_usb over WinUSB, PEAK PCAN (beta: not yet tested on a real adapter) through the PCANBasic.dll of PEAK's driver, loaded at runtime and never shipped: PEAK's EULA only allows passing it on free of charge, and Pro is paid). These are sold direct
like their Mac DMG, with the **same licence**: the build uses the `license` feature (`crates/mt-store/src/license.rs`, the
`license` section of `store.json`), so a key bought in the console unlocks Pro on the Mac and on Windows, one device at a
time ("Move licence here"). On Windows the key and the device id are files under `%APPDATA%\<identifier>\licence\`
instead of the Keychain. No separate Windows product or price.

- `ci.yml` builds and smoke-tests the installer and portable zip of every touched Windows app (x64 and ARM64, matrix
  `app` x `arch`), with `scripts/build-windows.ps1 -App <app>` and `scripts/smoke-windows.ps1 -App <app> -LicenseServer`.
- Each app answers `--smoke [file]` (its own loopback self-test, `mt_store::smoke`) and `--smoke-license [file]` (a
  made-up key against `dl-<app>.voltrus.id`, which must refuse it).
- Release with the DMG, so the version has Mac and Windows files and one console entry:
  `gh workflow run release.yml --ref main -R VoltrusID/voltrus-explorers -f app=<app> -f appstore=false -f dmg=true -f windows=true`,
  then `scripts/publish-direct.sh <app> <version> --run <id>`, which uploads the DMG and
  `<Product>-<version>-windows-{x64,arm64}-{setup.exe,portable.zip}` and serves them at
  `dl-<app>.voltrus.id/latest?platform=windows|windows-portable|windows-arm64|windows-arm64-portable`.
- Signed like Modbus Poll once signing is on (see [Windows code signing](#windows-code-signing)); no auto-update on Windows.

## Windows code signing

`scripts/sign-windows.ps1` signs every Windows download: the Tauri apps (`scripts/build-windows.ps1 -App <app>`: Modbus Poll, MQTT Explorer, …) through Tauri's `bundle.windows.signCommand` (the
app exe, the NSIS uninstaller and the installer; `-TauriConfig` writes the `--config` overlay), Voltrus Tools from
`apps/voltrus-tools/scripts/build-windows.ps1` (`voltrus-tools.exe`, `voltrus.exe`, the uninstaller via NSIS
`!uninstfinalize`, the installer). The portable zips hold the same signed exes. ARM64 files are signed on the x64 runner.
New Windows build scripts call it the same way: `pwsh scripts/sign-windows.ps1 <files>` (a no-op with a notice when
signing is off), or `-TauriConfig <file>` and pass `--config <file>` to `tauri build` when the file exists.

The switch is the repository variable `WINDOWS_SIGN_PROVIDER` (Settings -> Secrets and variables -> Actions ->
Variables). Unset: nothing is signed, builds carry on with a notice. Set: the Windows build jobs of `release.yml` run in
the `release` environment and a signing failure fails the build.

| `WINDOWS_SIGN_PROVIDER` | Needs |
| --- | --- |
| `azure` (Microsoft Artifact Signing) | variables `AZURE_ARTIFACT_SIGNING_ENDPOINT` (the account's region endpoint, e.g. `https://eus.codesigning.azure.net`), `AZURE_ARTIFACT_SIGNING_ACCOUNT`, `AZURE_ARTIFACT_SIGNING_PROFILE`; `release` secrets `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID` of an app registration with a federated credential for `repo:VoltrusID/voltrus-explorers:environment:release` and the "Artifact Signing Certificate Profile Signer" role on the certificate profile (`azure/login` over OIDC, no client secret) |
| `certstore` (a CA's cloud HSM, e.g. Certum SimplySign) | variable `WINDOWS_SIGN_CERT_SHA1` (thumbprint), optional `WINDOWS_SIGN_TIMESTAMP_URL` (default `http://time.certum.pl`); a step before the build that logs the runner in to the vendor's signing client so the certificate is in `Cert:\CurrentUser\My`. That login step is added when the vendor is chosen |

Microsoft Artifact Signing Public Trust is only open to organizations in the US, Canada, the EU, the UK, Australia, New
Zealand, Japan, South Korea, Singapore, Switzerland, Norway and Israel (2026-12), not Indonesia.

## Secrets (environment `release`)

Set with `gh secret set NAME --env release -R VoltrusID/voltrus-explorers`. The local copies live in
`~/.config/voltrus-explorers/` (`<name>.p12` + `<name>.p12.pass`); never commit them.

| Secret | Source |
| --- | --- |
| `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_BASE64` | App Store Connect API key (App Manager role), base64 of the `.p8` |
| `APPLE_DIST_P12_BASE64`, `APPLE_DIST_P12_PASSWORD` | Apple Distribution identity (also signs iOS); `apple-distribution.p12` |
| `MAC_INSTALLER_P12_BASE64`, `MAC_INSTALLER_P12_PASSWORD` | Mac Installer Distribution identity, created through the API on 2026-10-21 (expires 2027-10-21); `mac-installer.p12` |
| `DEVELOPER_ID_P12_BASE64`, `DEVELOPER_ID_P12_PASSWORD` | Developer ID Application (G2, expires 2031-09-17); `developer-id.p12` |

The `.p12` files are exported with `openssl pkcs12 -export -legacy`: `security import` on macOS rejects the
OpenSSL 3 default encryption.

## Environment protection

The `release` environment allows deployments from `main` only. When the repository is public, also add yourself as a
required reviewer (Settings -> Environments -> release), so every release waits for your approval:

```bash
gh api -X PUT repos/VoltrusID/voltrus-explorers/environments/release --input - <<'EOF'
{"reviewers":[{"type":"User","id":<your user id>}],"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}
EOF
```
