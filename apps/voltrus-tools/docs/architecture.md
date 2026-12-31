# Architecture

The layering follows [muxy](https://github.com/muxy-app/muxy): the app only
draws and sends commands; sessions run in an engine that talks to devices
through the shared protocol crates.

```mermaid
flowchart LR
    APP["vt-app<br/>window, views"] --> UI["vt-ui<br/>design system"]
    APP --> CORE["vt-app-core<br/>workspace, forms, store"]
    APP --> ENGINE["vt-engine<br/>sessions"]
    APP --> PROTO["vt-protocol<br/>messages"]
    APP --> STORE["vt-store<br/>trial, Pro, App Store, licence key"]
    APP --> ASSIST["vt-assist<br/>documents, proposals"]
    CLI["vt-cli<br/>voltrus, MCP"] --> ENGINE
    CLI --> CORE
    CLI --> STORE
    CLI --> PROTO
    ASSIST --> CORE
    ASSIST --> PROTO
    CORE --> PROTO
    ENGINE --> PROTO
    ENGINE --> MT["../../crates/mt-*<br/>protocol crates"]
```

| Crate | Role | GPUI |
| --- | --- | --- |
| `vt-protocol` | `Command`s to the engine, `Event`s back, session specs. Plain serde data. | no |
| `vt-engine` | One tokio task per session on its own runtime thread. Polls, writes, simulates, reports. | no |
| `vt-app-core` | Saved connections, tabs, split tree, form validation, fuzzy search, atomic storage. Synced connections, the local half (`cloud.rs`): a connection as a Connect profile with its secrets stripped, and how a sync pass's answers change the workspace. Voltrus Remote (`remote.rs`): the sites joined here, which connections go through one, the join flow. The watch list (`watch.rs`): points pinned from any session by connection, name and address, saved with the workspace, and what each row saw since it was pinned (last change, last update, range, changes over time, stale since). Reports (`report.rs`): the watch list or a session capture as CSV and as one self-contained HTML page that prints to PDF. Drawing I/O lists next to a connection (`drawings.rs`, on the shared `mt-drawings` reader): a connection's tags from its session or its saved settings, drawn points added to an S7, Modbus or EtherNet/IP client ([drawings.md](drawings.md)). The one-command demo (`demo.rs`): the demo line's simulators and clients on free loopback ports, its Modbus PLC from a register page's point list (`point_list.rs`) served as `ModbusSimPoint`s, and the points it pins; "Try demo" and `voltrus demo` both build it, and a demo connection runs in every licence while it stays on loopback (`demo::on_loopback`). | no |
| `vt-ui` | Theme tokens from a colour scheme, metrics, components, text input, charts. No app state. | yes |
| `vt-store` | Community, the trial, Voltrus Tools Pro and the legacy unlock: licence state machine and feature tiers, cached entitlements, prices from the console (`pricing.rs`), Sign in with Voltrus, `/me` and the synced-connection pass (`cloud.rs`, `mt-connect-core`'s tombstone-safe reconcile, refused without cloud services), Voltrus Remote sites and their join steps (`remote.rs`, refused without cloud services), AI register mapping (`ai.rs`, the console's register-map lookup through `mt-connect-core`'s AI client, refused without cloud services) through `../../crates/mt-connect-core` (`connect` feature), StoreKit 2 through a Swift bridge (`store` feature) or a legacy licence key checked against the download worker (`license` feature). See [release.md](release.md). | no |
| `vt-assist` | The AI assistant's work without UI or network ([ai-assistant.md](ai-assistant.md)): what a dropped document is (`detect`), the offline parsers for DBC (through `mt-can`), EDS, OPC UA NodeSet, BACnet EDE, GSDML and register tables in CSV or spreadsheets (`parse`, with golden fixtures in `tests/golden`), proposals of connections, points, simulators and device summaries with a confidence and a citation each (`proposal`), the quote check that keeps a model-made item only when its quoted text is in the document (`verify`), applying a reviewed proposal through the editors' form validation (`apply`), the local history file (`history`), and the assistant's gate (`gate`): every engine command classified by an exhaustive match into what it does to the world; inside an assistant action (`AppModel::act_for_assistant`) writes and scans wait for the user's click in the confirmation sheet (`views/confirm.rs`), connections go only to saved targets, simulators only on loopback. `GatedEngine::send` runs it before the licence gate. The app's side is `model/assistant.rs` and `views/review.rs`: a file dropped anywhere on the window opens the review sheet. | no |
| `vt-app` | The binary: one `AppModel` entity, views as functions over it. | yes |
| `vt-cli` | `voltrus`, the command-line tool and local MCP server ([cli.md](cli.md)): the engine without a window, the saved workspace read only, the app's licence through `vt-store::local`. Its MCP tools are read-only and limited to saved or allowed addresses. | no |

The allowed dependencies are listed in `Cargo.toml`
(`[workspace.metadata.architecture.allowed-dependencies]`); change that table
and this page together.

## A poll, end to end

```mermaid
sequenceDiagram
    participant View as AppModel
    participant Engine as vt-engine
    participant Session as Session task
    participant Device
    View->>Engine: Open { session, spec }
    Engine->>Session: spawn
    Session-->>View: Points (schema, once)
    loop every poll interval
        Session->>Device: read blocks
        Device-->>Session: registers
        Session-->>View: Values, Traffic, Stats
    end
    View->>Engine: Write { point, value }
    Engine->>Session: control channel
    Session-->>View: Written(result)
```

- The engine owns each session in one task; the app reaches it only through
  the session's control channel, so a slow device never blocks the window.
- The app drains queued events in one batch per wake-up and redraws once.
- Values land in per-point `History` ring buffers (`vt-ui::chart`), shared
  with the charts by `Rc`: painting a frame never copies samples. Each keeps
  the longest trend window (15 min) at the session's reporting rate, between
  1 800 and 45 000 samples, and grows only as samples arrive.
- Trends request a new frame only while their session is live. gpui redraws
  a notified view and its ancestors, so the sidebar, tab strip, inspector,
  watch list and each pane are drawn by their own cached views
  (`vt-app/src/views/cached.rs`, after muxy): an animating trend redraws its
  pane and the thin window shell, while everything else replays its last frame
  until the model changes.
- Lists follow new rows only while scrolled to their end; scrolling back to
  read stays put. Each pane keeps its own scroll positions.
- The engine finishes a closing simulator before opening another on the same
  port, and a simulator takes writes from any master into its simulation and
  holds them, reporting `Locked` so the app shows the point as held.
- Each pane records its width at layout (`AppModel::pane_widths`); the
  header, points columns, trend and traffic rows adapt to it on the next
  frame, so a split pane stays readable on a small screen.

## Why the engine speaks messages

`vt-protocol` is the only contract between the window and the sessions, and
every type in it is serde data (tested to round-trip). Today the engine runs
in-process; the same messages can travel over a socket to a background
engine, as muxy's server does for terminals, so polling and simulators keep
running when the window closes and a phone can attach.

## Adding a protocol

1. Add a `SessionSpec` variant and its spec types in `vt-protocol`.
2. Add a session module in `vt-engine` that turns the protocol crate's API into
   `Points`, `Values`, `Traffic`, `Log` and `Written` events.
3. Add a form to `vt-app-core::forms` (a submodule per protocol, e.g.
   `forms/bacnet.rs`) and its editor in `vt-app` (e.g. `model/bacnet.rs` for
   the fields, `views/editor/bacnet.rs` for the sheet), and map the protocol
   to it in `EditorKind::for_protocol` (the "+" menu lists every protocol that
   has one).

Protocols whose points appear over time (MQTT topics) start with an empty
`Points` and report each new point with `PointsAdded`, which keeps the values
and histories so far; the message behind a value goes in `Payloads` (the
inspector shows it), and `Command::Publish` / `Published` carry free-form
publishes. The MQTT simulator's broker lives in the session task
(`vt-engine/src/mqtt/broker.rs`, on rumqttc's packet codec) because
`mt-mqtt`'s rumqttd-based broker cannot be stopped or rebound in-process.

The points, trend, traffic and log views work for any protocol that reports
points; protocol-specific views (an OPC UA browse tree, an MQTT topic tree)
go next to them in `vt-app/src/views`.

Work that belongs to no session is still a message: the BACnet device picker
sends `Command::DiscoverBacnet` under a fresh id from the session counter, and
the engine answers with one `EventKind::BacnetDevices` under that id, which
the app hands to the open editor instead of a session. The EtherNet/IP picker
does the same with `Command::DiscoverEnip` and `EventKind::EnipDevices`.
The network scan (`vt-app/src/model/scan.rs`, `views/scan.rs`) sends
`Command::ScanNetwork` with a range the user typed and the probes to send
(`vt-app-core::scan::probes`: each protocol's usual port, plus this app's
simulators' ports when the range holds loopback); `vt-engine/src/scan.rs`
paces the connection attempts, answers with `EventKind::Scan` progress, hits
and an end under the scan's id, and stops when the app sends `Command::Close`
under that id. Every probe only identifies: Modbus FC 43/14 (else one
holding register read), S7 COTP and the SZL module identification through
`mt-s7`, OPC UA Hello and FindServers, MQTT CONNECT/CONNACK and DISCONNECT,
EtherNet/IP ListIdentity and BACnet Who-Is through the pickers' code.
`ScanRange::parse` in `vt-protocol` refuses ranges over 1024 addresses on
both sides; a hit fills in the new-connection editor
(`vt-app-core::scan::prefill`) and never connects by itself.

Requests that belong to a running session but are no point write go through
its control channel and come back under the session: MQTT's
`Command::Publish` / `Published`, and EtherNet/IP's explicit message,
`Command::CipRequest` / `EventKind::CipReply`, which the inspector's card
(`vt-app/src/views/cip.rs`) sends and shows. The EtherNet/IP adapter
simulator is `mt-enip`'s target (`start_enip_server`) with the plant's values
moved by the session task, plus `answer_list_identity` on the same UDP port
so the picker finds it.

OPC UA keeps its requests in one `Command::Opcua { session, request }` and its
answers in one `EventKind::Opcua`: browse a level, read attributes, monitor
more variables (they join as `PointsAdded`), typed text writes (answered by
`Written`), method arguments and calls. `OpcuaRequest::Endpoints` is the
session-less one, answered under its request id like the BACnet picker. The
address-space browser is a column of the points view of OPC UA client panes
(`vt-app/src/views/opcua.rs`, state in `model/opcua.rs`); the inspector shows
the node picked in it. The plant server simulator is `mt-opcua`'s
`PlantServer`, driven by `vt-engine/src/opcua/plant.rs`; certificates live in
`<data dir>/Voltrus Tools/opcua-pki`.
Commands that belong to a protocol but to no point are messages of their own:
a DNP3 master's station commands (integrity and class polls, time sync,
counter freeze, restarts, and controls with an explicit CROB or mode) go as
`Command::Dnp3` and come back as `EventKind::Dnp3Done`; the outstation's
internal indications arrive as `EventKind::Dnp3Iin` whenever they change. A
DNP3 master names its points up front (`Points`) and adds every other point
the outstation reports with `PointsAdded`, like MQTT topics; point flags map to
`Quality` and their names go in `Payloads` for the inspector.
Work a running session does on request, with an answer that is not a value,
is one command and one event per protocol: a NATS client takes
`Command::Nats { session, request }` (publish with headers, request/reply,
list streams, open a stream, fetch from a consumer) and answers with
`EventKind::Nats` (publishes with `Published`). Each waiting request runs on
its own task beside the subscriptions; a request to a session that is not
running is answered "Not connected" at once. The app keeps the replies and
the JetStream browser per connection (`vt-app/src/model/nats.rs`) and draws
them in the inspector (`vt-app/src/views/nats.rs`). The NATS simulator runs
`mt-nats`'s embedded server in the session task (it stops and rebinds
in-process); its request service is an ordinary client of that server.

MTConnect and FANUC CNC sessions (`vt-engine/src/mtconnect`, `src/focas`) need
no message of their own: everything they report is points, `Payloads` (the
text of text events, conditions and FANUC's status words, sent only when it
changes), `Traffic`, `Stats` and `Log`, and the only request is a point write.
An MTConnect client names its points from the probe and sends `Points` again
after a re-probe (an agent restart); `UNAVAILABLE` is a good reading with no
number, so it does not count as an error to the review gate. A FANUC client
lays its points out from its first snapshot (the axes the CNC reports), and a
write to one of its macro points calls `write_macro`. Neither session records
wire frames (`focas-proto` can; CNC Explorer's Save capture uses it), so their traffic views describe each exchange. The two
simulators are `mt-mtconnect`'s `AgentSimulator` and `focas-proto`'s
`FocasSimulator`; a point write on them acts on the machine (a forced sample, a
raised condition, cycle start, emergency stop) as the app's other simulators'
writes do. FANUC is labelled Beta in the app (`vt-app/src/model/cnc.rs`)
because `focas-proto` has only been tested against its simulator.

SECS/GEM sessions (`vt-engine/src/secsgem`) are also points, `Payloads`, `Traffic`,
`Stats` and `Log` with a point write as the only request. A host (`GemHost`)
establishes communications, names the status variables and equipment constants
(S1F11, S2F29) and lays its points out from them and the types of the first
read: status variables first, read-only, then equipment constants, writable when
numeric; a write sends S2F15 with an item of the constant's own type and maps a
refused `EAC` to a message. An id the equipment answers with an empty list reads
as bad. Events and alarms arrive on `GemHost::subscribe` and are logged. Unlike
MTConnect and FANUC, `mt-secsgem` reports every message it sends and receives
(`LogEntry`, with one-line SML), so the traffic view shows the real exchange:
`vt-engine/src/secsgem/mod.rs` turns each entry into a `TrafficFrame` named by
stream and function. The simulator is `EquipmentSimulator` (a wafer processing
chamber); its points are controls (process, pause, online, remote, one per alarm),
status variables and equipment constants, and a write acts as an operator at the
tool would. SECS/GEM is labelled Beta in the app (`vt-app/src/model/cnc.rs`) because
`mt-secsgem` has only been tested against its simulator and one open-source
library, and the About sheet says it is an independent implementation of SEMI
standards, not affiliated with or certified by SEMI.

IPC-CFX sessions (`vt-engine/src/cfx`) run on `mt-cfx`, which owns everything CFX: the envelope and typed bodies
written as the official SDK writes them, the field-level validator, the per-station state and OEE
(`mt_cfx::station`), the line simulator (`mt_cfx::sim`) and the AMQP 1.0 transport on `fe2o3-amqp` (a client
and an endpoint). The client is a stream like NATS: every message, decoded and checked, goes to the app in
batches every 250 ms as `EventKind::Cfx(CfxEvent::Messages)` (the app keeps the newest 2000 per connection,
`model/cfx.rs`) and as one `TrafficFrame` each; only valid messages feed the stations. A station's first message
adds its seven points with `PointsAdded`, and a changed station sends `CfxEvent::Stations`. Requests are
`Command::Cfx { request: CfxRequest::Request }`, answered by `CfxEvent::Reply`: each runs on its own task and
connection to the endpoint, as the SDK's `ExecuteRequest` does (a receiver link from the target's handle to a
private reply address, then a sender to the handle), so a slow endpoint never holds up the stream; a valid
response feeds its station too (GetEndpointInformation fills its identity). `CfxRequest::Publish` checks an
envelope and refuses it with its errors before it is sent. The **Line** view is the protocol's Device view
(`views/cfx.rs`): the stations, the stream (newest first, all or problems only) and the picked message's
envelope, problems and JSON. The simulator is `mt-cfx`'s line served on its endpoint (`vt-engine/src/cfx/
simulator.rs`): any receiver that attaches to an address other than a handle gets every message, requests to a
handle are answered by the line; it starts when the first client receives, since CFX keeps nothing for a client
that attaches later. Its controls are writable points.

The serial port picker works the same way: it sends `Command::ListSerialPorts`
under a request id every two seconds while the editor is open (so a device
plugged in shows up), and `EventKind::SerialPorts` comes back to the editor.
Serial sessions carry raw bytes as `SerialData` chunks; the app keeps them as
ready-to-draw text and hex rows (`vt-app/src/model/terminal.rs`), and the
terminal (`vt-app/src/views/terminal.rs`) replaces the traffic view for serial
panes. Sends, macros and logging are `Command::SerialSend` and
`Command::SerialLog`; the app encodes text or hex into bytes, so the engine
writes exactly what it is given. The serial device simulator prints on a
pseudo-terminal from `mt-serial` (`pty::VirtualPort`) and links it into the
temporary folder under a stable name, which is what its monitors open. Windows
has no pseudo-terminals: there it listens on an in-app port
(`vt-engine/src/serial/in_app.rs`, named `virtual:<alias>`), which monitors in
the app open through the same `SerialMonitor` session.
CAN sessions (`vt-engine/src/can`) run on `mt-can`. A client opens an SLCAN,
gs_usb or (Linux only, behind `cfg` in `mt-can`) SocketCAN adapter, or a
virtual bus, and retries while it is missing. Its points appear over time with
`PointsAdded`: with a DBC each decoded signal is a point as its message first
arrives; without one (and for identifiers the DBC does not describe) each
identifier is a point whose value is its frame rate, the one number every
identifier has. The frame behind a point (data, identifier, DLC, period) goes
in `Payloads`, and every frame is a `TrafficFrame` (identifier, kind, DLC and
DBC message as the summary, the data bytes as the detail). Values, payloads
and traffic are batched every 200 ms. `Command::Can` sends a frame or a DBC
message from signal values and is answered by `EventKind::Can(CanEvent::Sent)`;
a point write encodes the signal into its message over the last data seen and
sends it. `CanEvent::Dbc` gives the inspector's send card the DBC's messages.
The adapter picker sends `Command::ListCanAdapters` like the serial picker and
gets `EventKind::CanAdapters` (serial ports, gs_usb devices, SocketCAN
interfaces, virtual buses in use). Virtual buses live in the engine by name
(`can::virtual_bus`), so a client and the simulator meet on one in-process
`mt_can::VirtualBus`; one simulator may claim a bus at a time. The simulator is
`mt-can`'s genset (`sim::Simulator`): its controls are writable points, its
DBC (`vt_engine::can::DEMO_DBC`) is bundled for clients, and a second node on
the bus feeds its traffic view. `nusb` (gs_usb) is vendored with a relaxed
`core-foundation` requirement to resolve beside gpui's pin
(`../../vendor/README.md`).

What a device says about itself, beyond its points, goes in the pane's
**Device** view (`PaneView::Device`, `vt-app/src/views/device.rs`). It is not
in `PaneView::ALL`: the switcher offers it, and ⌘5 opens it, only for
connections whose protocol has one (`model::s7::has_device_view`), and
`views/device.rs` hands each protocol to its own module. An S7 client's is the
PLC view (`views/s7.rs`): the session reads the CPU's identity, mode,
diagnostic buffer and blocks over its own connection after connecting and on
`Command::ReadS7Plc`, between polls, and answers with one `EventKind::S7Plc`
whose parts fail on their own (a CPU may refuse one and serve the rest).

The S7 simulator keeps `mt-s7`'s server image in step with its template
through `S7Server::apply_unless_written`, which moves the simulated tags and
returns the client writes since the last tick under one lock, so a value a
client writes is never overwritten and the point is reported `Locked`.

A BLE scan works the same way, except that it answers more than once:
`Command::ScanBle` gets an `EventKind::BleDevices` every few hundred
milliseconds with the peripherals seen so far, the last one marked `done`.
BLE sessions take `Command::Ble` (read now, write bytes, notifications on or
off, a new decoder) and describe each point's characteristic with
`EventKind::BleGatt`. The session and the scan are written against one
`Central` trait (`vt-engine/src/ble/central.rs`): `system.rs` drives this
computer's radio through `mt-ble`, `simulated.rs` plays a few peripherals
in-process. The demo and the tests use the simulated one, so they take the
session's real paths without Bluetooth hardware.

## Design system

`vt-ui::theme::Theme` derives every token (surfaces, borders, accent, status
colours, six chart series) from one Ghostty-format colour scheme, so all 492
bundled schemes work. `Voltrus` and `Voltrus Light` are the house themes.
Spacing, type and control sizes come from `theme::metrics`; views never use
raw colours or sizes.

## Synced connections and team sharing

Saved connections sync as Voltrus Connect profiles of app `voltrus-tools`
(Pro cloud services: an active subscription or Team seat, never the trial,
the fallback licence, the old unlock or Community).

- A profile's `data` is `{ v: 1, spec, secrets }`: the `SessionSpec` without
  its passwords, tokens, NKey seeds, `.creds` and private keys, and the
  names of the secret slots it uses (`vt-app-core/src/secrets.rs` lists
  every secret field). Secrets stay on each computer, in the system's vault
  (below); a connection synced to another computer asks for them once.
- `vt-store::account::Account::sync_profiles` runs `mt-connect-core`'s
  reconcile (shared with the explorer apps): only tombstones delete, a
  missing profile is never deleted, a stale edit is a `409` conflict. The
  app keeps both copies then: the server's, and its own renamed
  "<name> (this computer)".
- Passes run once `/me` answers (launch, sign-in, daily: full list), when
  cloud services come back, and two seconds after a connection is saved or
  deleted (`vt-app/src/model/cloud.rs`). Tabs, splits and the theme are per
  computer.
- Team connections (`team_id`) have their own sidebar group: read-only for
  members, editable by their creator (and the team owner). When the
  subscription lapses, sync and sharing show "Renew to use", local
  connections keep working and team connections stay as read-only local
  copies marked "not syncing" until it is renewed. Teams and invites are
  managed in the console.

## Connection secrets

The same field list (`vt-app-core/src/secrets.rs`) keeps secrets out of
`workspace.json`: `store::save_with` writes each connection's secrets to one
vault item (`vt-store/src/connection_vault.rs`: the Keychain on macOS,
Credential Manager on Windows, an owner-only `connection-secrets/` folder
elsewhere) and the file keeps only its `vault_key`. A file from an earlier
release is migrated at launch; a secret whose vault write fails stays in the
(owner-only) file and moves at a later save, and an unreadable (locked)
vault leaves its items alone and asks for the secret instead.

## Live checks for Voltrus Commissioning

A `voltrus-tools://open?…` link (`vt-app-core/src/commissioning.rs`) opens the editor filled in, or adds its point to
the connection that already reaches the device (`merge`). Once the point is read, the inspector offers its live check:

- `vt-app-core/src/live_check.rs` (pure) says what the point has to show (on and off, 0/50/100 % of the range, or the
  expected value) and takes a value once it has stayed there for 2 seconds. The rules mirror Commissioning's
  `src/shared/verify.ts`; the server decides.
- `vt-store/src/commissioning.rs` signs it with this copy's ed25519 key (kept in the system's vault), keeps it in
  `commissioning-readings.json` beside the workspace until the server has answered, and posts it. The contract is
  Commissioning's `docs/live-verify-api.md`, with its test vector in the tests. Signed readings only go to
  `app.commissioning.voltrus.id` (or this computer, for development), whatever a link says.
- `vt-app/src/model/live_check.rs` joins the two. Nothing is watched or sent before the user presses Start; the first
  start connects this copy to the user's account in the browser, where the page shows the same code as the card.

`a_real_server_verifies_the_point` runs against a local Commissioning: see its doc comment.
