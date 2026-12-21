# "Only in Voltrus Tools" in the Explorers

Each single-protocol Explorer shows what Voltrus Tools, the all-protocol app, adds for that protocol, and can hand
the current connection over to it. Tools is free to download (Community), so trying it costs the user nothing, and
the Explorer keeps working exactly as before.

Code: `packages/mt-ui/src/toolsCatalog.ts` (copy, rules, link format; tested in `src/__tests__/toolsCatalog.test.ts`),
`packages/mt-ui/src/ToolsUpsell.tsx` (components), `crates/mt-store/src/tools.rs` (build channel, opening the link,
macOS Help menu item), `apps/voltrus-tools/crates/vt-app-core/src/handoff.rs` and `vt-app/src/model/handoff.rs`
(Tools reading the link).

## Principles

1. Helpful, never naggy: no popup on launch, no countdown, nothing locked or slowed down.
2. Three surfaces, the same in every app:
   - **Entry**: "Only in Voltrus Tools" at the right end of the status bar, as a button in the About window (the only
     entry on phone layouts), and in the Help menu on macOS. It opens a panel with 3 to 5 capabilities for this
     protocol, each with a small schematic drawing.
   - **Contextual hint**: one tip per app, shown after a successful connect (Logic Analyzer: after a capture decoded
     as Modbus RTU or CAN), at the edge where the single-protocol app stops.
   - **Handoff**: "Open in Voltrus Tools" carries the current connection's address into Tools.
3. Dismissible: each hint's ✕ hides it for good; "Don't show Voltrus Tools tips in this app" in the panel hides all
   of them. Stored in the webview's localStorage (`mt-tools-upsell`), so it survives restarts and updates.
4. App Store builds follow the App Store Review Guidelines (below).
5. Copy is plain and accurate: every capability was checked against `apps/voltrus-tools` and its release notes.
   Merged-but-unreleased work is badged **Next release**; planned work is badged **Coming**.

## What is really Tools-only

Checked 2026-12-06 against Tools 1.1.4 and `main`:

| Capability | State | Notes |
|---|---|---|
| Every protocol in one window, tabs and split panes | shipped | 14 protocols. No MELSEC MC, FINS, EtherCAT or logic capture. |
| Historian reading + live compare | shipped (1.1.4) | Ignition SQL historian, TimescaleDB/PostgreSQL; Community: 3 tags, 7 days. |
| Sync and team sharing | shipped (1.1.2) | Pro; sharing needs a Team. Modbus Poll and BACnet Explorer already sync their own connections, so they get "one synced list for every protocol" instead. |
| Modbus RTU slave on a real serial port, CAN genset on a real adapter | merged (#100), **next release** | |
| CLI and MCP server | **coming** | Not in Tools yet. |
| Live loop checks into Voltrus Commissioning | **coming** | |
| AI register mapping | shipped (1.1.3), not used | Modbus only, and Modbus Poll and BACnet Explorer already have an AI assistant that finds register maps; not a Tools-only claim for any Explorer. |
| Simulator for the other side | not used | Every Explorer already has its own (slave, broker, outstation, adapter, server, virtual bus). The panels say "client and simulator side by side" only through the split-pane capability, never "simulators only in Tools". |

## Per-app capabilities

| App | Capabilities (order shown) | Hint | Handoff |
|---|---|---|---|
| Modbus Poll | device and the system it feeds · RTU slave on a real port (next) · historian · one synced list · Commissioning (coming) | "Does this device feed MQTT, OPC UA or BACnet? …" | `modbus-tcp` host, port, unit; or `modbus-rtu` port, baud, parity, stop, unit (not the in-app virtual port) |
| BACnet Explorer | BACnet next to Modbus meters · every protocol · historian · one synced list · Commissioning (coming) | "Modbus meters or an MQTT gateway on this site too? …" | `bacnet` host, port, device instance |
| MQTT Explorer | device behind the topic · every protocol · historian · sync · CLI/MCP (coming) | "Values coming from a Modbus or OPC UA device? …" | `mqtt` host, port, TLS, first subscription (never user name or password) |
| S7 Explorer | historian · CPU and the systems around it · every protocol · sync · Commissioning (coming) | "Want this CPU's history beside its live tags? …" | `s7` host, port, rack, slot |
| OPC UA Explorer | historian · every protocol · sync · Commissioning (coming) · CLI/MCP (coming) | "Comparing these values with what the historian stored? …" | `opcua` endpoint URL (security and user stay behind) |
| DNP3 Explorer | historian · every protocol · sync · Commissioning (coming) | "Comparing this outstation with the historian? …" | `dnp3` host, port, master and outstation addresses |
| EtherNet/IP Explorer | Logix tags and the other side · historian · sync · Commissioning (coming) | "Do these tags feed Modbus, OPC UA or MQTT too? …" | `enip` host, port, route path |
| Serial Monitor | Modbus RTU decoded · RTU slave on a real port (next) · every protocol · sync | "Is this a Modbus RTU line? …" | panel: `serial` port, baud, parity, stop; hint: the same line as `modbus-rtu` |
| NATS Explorer | NATS next to MQTT and devices · every protocol · sync · CLI/MCP (coming) | "Data reaching NATS from MQTT or Modbus devices? …" | `nats` host, port, TLS, first subject |
| BLE Inspector | every protocol · sync · CLI/MCP (coming) | "This sensor next to a PLC or a broker? …" | none (BLE ids are per computer): opens Tools |
| CAN Explorer | genset on a real bus (next) · bus and its gateway · sync · CLI/MCP (coming) | "A gateway forwards this bus to Modbus or MQTT? …" | `can` bit rate (standard rates only; the adapter is picked in Tools); none for the virtual bus |
| CNC Explorer | every protocol · sync · CLI/MCP (coming) | "PLCs and brokers on the shop floor too? …" | `mtconnect` agent URL or `focas` host, port |
| SECS/GEM Explorer | every protocol · sync · CLI/MCP (coming) | "Equipment next to PLCs or an MQTT broker? …" | `secsgem` host, port, device id (active sessions only) |
| MC & FINS Explorer | every protocol · historian · sync; footer says Tools does not speak MC/FINS yet | "Modbus, S7 or EtherNet/IP devices on this line as well? …" | none: opens Tools |
| EtherCAT Explorer | every protocol · sync · CLI/MCP (coming); footer says Tools does not speak EtherCAT | "The machine also talks Modbus, OPC UA or EtherNet/IP? …" | none: opens Tools |
| Logic Analyzer | talk to the device you decoded · RTU slave (next) · CAN genset (next) | "Decoded Modbus RTU or CAN? …" | none: opens Tools |

The exact copy lives in `toolsCatalog.ts` (`EXPLORERS`); change it there.

## The handoff link

```text
voltrus-voltrus-tools://open?v=1&from=modbus-poll&kind=modbus-tcp&name=Boiler&host=10.0.0.5&port=502&unit=3
```

- Built by `handoffLink()` in mt-ui, which only copies the fields Tools reads for the kind. Passwords, tokens, keys
  and user names are never put in a link, and Tools ignores them if someone does.
- Opened by mt-store `tools_open`, which only accepts `voltrus-voltrus-tools://open…` links (no spaces, at most 2 KB),
  on macOS falls back to `voltrus-tools-mas://open…` (below), and says what happened: macOS `open` fails exactly when
  no app handles the scheme → `missing`; Linux `xdg-open` failing → `missing`; Windows and a successful `xdg-open` cannot tell → `unknown`. The panel then offers the
  download ("Voltrus Tools is not installed on this computer." / "If Voltrus Tools did not open, it is not installed
  yet.").
- Tools (`vt_app_core::handoff::parse`) validates every field (host characters, port ranges, S7 rack/slot, DNP3
  addresses, MQTT/NATS filter syntax, CAN bit rates, `opc.tcp://` and `http(s)://` URLs, names cleaned and cut to 64
  characters), builds the client spec from its defaults, adds the connection and opens it **without connecting**.
  A connection with the same settings already in the sidebar is opened instead of added twice. Errors show as a
  toast. A link without `kind` just brings Tools forward ("Opened from EtherCAT Explorer.").
- Tools already registered the `voltrus-voltrus-tools` scheme for the sign-in redirect (macOS Info.plist, the
  Windows MSIX manifest and registry key) and already forwarded deep links to the running instance on Windows; the
  only change there is routing `open` links to the new handler, in every build (the sign-in queue only runs in sold
  builds).
- Since the release after 2026-12-20 the Mac App Store build of Tools registers `voltrus-tools-mas` instead of
  `voltrus-voltrus-tools` (its own sign-in redirect, so a direct download on the same Mac can't take it). It reads
  `voltrus-tools-mas://open?…` handoffs too. On macOS `tools_open` therefore tries `voltrus-voltrus-tools://open…`
  first (every direct download, and App Store builds up to 1.6.1) and, when no app handles it, the same link on
  `voltrus-tools-mas://` (mt-store `candidates`/`open_first`, unit-tested with a fake opener); only when neither
  opens does it report `missing`. With both copies on one Mac the direct download keeps winning, as before. Windows
  and Linux open the one `voltrus-voltrus-tools://` link as before.
- The build-neutral `voltrus-tools://open…` is not used for Explorer handoffs: every shipped Tools routes `open` on
  that scheme to the Commissioning reader, which refuses a link without `project`/`point` after `open` has already
  succeeded, so there is nothing to fall back from.
- Not offered on iOS (`tools_info.handoff` is false): Tools is a desktop app.

## App Store builds

The `store` feature (Mac App Store and iOS builds) makes `tools_info.channel` `app_store`. Without the backend
(an app that did not register the command, a browser preview) the frontend assumes `app_store`, the strictest case.

Rules in App Store builds, and why:

- **No link out of the App Store, no price, no plan name, no "buy", "subscribe", "trial" or checkout.** Guideline
  3.1.1 forbids buttons, external links or other calls to action that direct customers to purchasing mechanisms
  other than in-app purchase, and 3.1.3 lets only specific app types ("reader" apps, the External Purchase entitlement
  in some storefronts) link out. Voltrus Tools Pro also unlocks the Explorers, so a voltrus.id page that sells it
  would be a way to buy this app's Pro outside the App Store. The same reasoning already keeps the GitHub link out of
  Modbus Poll's App Store About window.
- **What stays:** a description of what Voltrus Tools does (another app, free to download), "View in the Mac App
  Store" (`macappstore://apps.apple.com/app/id6827042077`, the Tools listing; on iOS the `https://apps.apple.com`
  form), and "Open in Voltrus Tools" (a deep link to an app the user may already have, not a purchase). Linking to
  another app's App Store page is the normal cross-promotion Apple allows; the panel never names Tools' IAP.
- **Badges:** "Next release" and "Coming" are allowed (they describe the other app's roadmap, not a purchase); plan
  badges (Pro, Team) are hidden.
- **Footer:** "Voltrus Tools is a separate app, free to download from the Mac App Store. This app keeps working as it
  does today."

The test `App Store builds show no plans, prices or purchase words` checks the footer for every app on macOS and
iOS, and that no capability or hint copy names a price, a purchase or voltrus.id. Reviewers may still read any
cross-promotion strictly; if one objects, set the App Store copy to the description only (drop "View in the Mac App
Store") rather than arguing.

## Microsoft Store builds

The `msstore` feature (Modbus Poll's MSIX, "Voltrus Modbus Poll") makes `tools_info.channel` `ms_store`. The app is
paid upfront in the Store with Pro always on, so, as in App Store builds, the panel shows **no plan badges, prices
or purchase words**; the footer reads "Voltrus Tools is a separate app, free to download." The download link goes to
the voltrus.id Tools page with the usual UTM tags (Store policy 10.8 lets non-game PC apps link to other software).
The test `Microsoft Store builds show no plans, prices or purchase words` checks the footer for every app.

## Direct-download and source builds

- "Voltrus Tools on voltrus.id" and the not-installed fallback open
  `https://voltrus.id/voltrus-tools/?utm_source=<app>&utm_medium=in-app&utm_campaign=tools-upsell&utm_content=<surface>`,
  `<surface>` being `panel`, `hint` or `handoff-missing`.
- The footer names the plans honestly: "Voltrus Tools is a free download. Community includes the Modbus, MQTT and
  OPC UA clients and a historian viewer; the other protocols, simulators and sync are in Pro, with a 14-day trial."
- Plan badges show on shipped capabilities only.

## Telemetry

None added. The usage ping (`docs/usage-ping.md`) counts free-limit hits by name, not events, and folding panel opens
into it would mix them into the limit counts the console reports. Clicks to voltrus.id from direct builds are
attributed by the UTM tags above (RevKlik). Counting panel opens and handoffs would need a separate counter in the
ping and in the dl workers; not done.

## Adding an app or a capability

- New Explorer: add it to `ExplorerApp` and `EXPLORERS`, add `explorer_name` in Tools' `model/handoff.rs`, register
  `mt_store::tools_info, mt_store::tools_open`, put `<ToolsButton>` in the status bar and the About window and one
  `<ToolsHint>` after connect.
- New kind of handoff: add it to `ToolsHandoff`/`FIELDS` in mt-ui and to `spec_for` in Tools, with tests on both
  sides.
- A capability ships: change its `status` to `available` and give it a `plan` if it is in Pro.
