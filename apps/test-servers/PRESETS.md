# Plan: "Try the live demo" connection presets

Status: plan only, nothing shipped. App releases are on hold, so this goes into the next normal
release of each app. Endpoints and maps are in README.md and on https://voltrus.id/test-servers/.

## What a user should see

A first-run or empty-state button, "Try the live demo", plus the same item in the
connection dialog or command palette. It opens a working connection to the public test server with
named points, without typing anything. The value has to move within a second, so the first
impression is "it works".

## Voltrus Tools (vt-app, GPUI)

1. `vt-engine/src/templates.rs`: add `demo_endpoints()` that returns three ready specs, all built
   from one table so the map has a single source:
   - `ModbusMasterSpec` for `demo-modbus.voltrus.id:502`, unit 1, one holding block 0–93 as
     float32 ABCD named from the plant tag list, plus 100–104 (status) and 1000–1009 (sandbox,
     writable). Generate the tag table from `apps/test-servers/src/plant.rs` (a small `build.rs`
     or `include!` of a shared `tags.rs`), so the app and the server cannot drift.
   - OPC UA client spec for `opc.tcp://demo-opcua.voltrus.id:4840`, anonymous, SecurityPolicy
     None, with a watch list of `nsu=urn:voltrus:demo;s=WTP.*` for the six headline tags and an
     event subscription on the Server object.
   - MQTT client spec for `demo-mqtt.voltrus.id:1883` (desktop), subscribed to `voltrus/demo/#`.
2. `vt-app`: a "Try the live demo" palette command (`model/palette.rs` Command enum) and an
   empty-state button in the connections sidebar. Both add the three connections, marked
   "Don't sync" so they don't fill the user's synced workspace.
3. `vt-app/src/demo.rs` (the screenshot `--demo` hooks): add a `live-demo` scenario for store
   screenshots.
4. Tests: a ui_tests case that runs the command and checks that three connections appear. CI
   must not depend on the public host, so the live connect check stays out of CI. Add a manual
   smoke step to the release checklist.

## Single-protocol Explorers (Tauri + TypeScript)

- Modbus Poll (`apps/modbus-poll`): a built-in preset "Voltrus live demo (water plant)" in
  `src/presets.ts`, next to the generated register library ones. Selecting it fills
  host/port/unit and the read blocks with names and units. Keep it out of
  `presets.generated.json`: the register library is synced from the landing site, and a
  library entry would make a new register page (SEO freeze).
- OPC-UA Explorer (`apps/opcua-explorer`): a "Connect to the Voltrus test server" link in the
  connect form. It fills the endpoint URL and anonymous/None, browses to `WTP`, and subscribes to
  the Server object's events.
- MQTT Explorer (`apps/mqtt-explorer`): a saved session "Voltrus test broker" in `sessions.ts`
  (`demo-mqtt.voltrus.id:1883`, subscription `voltrus/demo/#`, publish template
  `sandbox/<random>/hello`). The browser/WebSocket variant uses
  `wss://demo-mqtt-ws.voltrus.id/mqtt`.

## S7 and EtherNet/IP (added with test-servers 0.2.0)

- S7 Explorer (`apps/s7-explorer`) and Voltrus Tools' S7 client: a preset "Voltrus live demo
  (packaging line)" for `demo-s7.voltrus.id:102`, rack 0 slot 1, with the DB1/DB2/DB20/DB100 tags
  from README.md named and typed.
- Voltrus Tools' EtherNet/IP client (and any Explorer that speaks CIP): a preset for
  `demo-enip.voltrus.id:44818` that lists the `Capper_*` tags (or just browses them: tag listing
  works).
- Both are read-only: the presets should not offer a write action against them.

## DNP3, IEC 104, MTConnect and Sparkplug B (added with test-servers 0.4.0)

- DNP3 Explorer and Tools' DNP3 client: a preset "Voltrus live demo (substation)" for
  `demo-dnp3.voltrus.id:20000`, master 1, outstation 10, with the BI/AI/counter names from
  README.md and an integrity poll plus a class 1-3 scan every few seconds. Controls only against
  the sandbox outputs (BO 0-7, AO 0-1).
- IEC 104 Explorer and Tools' IEC 104 client: `demo-iec104.voltrus.id:2404`, CA 1, GI on connect,
  IOA names from README.md; the command panel pre-filled with the sandbox breaker (C_DC 5901,
  select before execute) and set point (C_SE_NC 6901).
- CNC Explorer and Tools' MTConnect client: agent URL `http://demo-mtconnect.voltrus.id:5050`,
  device `VMC`, streaming `/sample?interval=1000`.
- Tools' Sparkplug view (MQTT Explorer too): `demo-mqtt.voltrus.id:1883`, subscription
  `spBv1.0/VoltrusDemo/#`, with a "Request rebirth" action (NCMD) and DCMD writes to `Sandbox` only.

## HART-IP, IEC 61850, OPC UA A&C and history (added with test-servers 0.5.0)

- Tools' HART-IP client (when there is one): `demo-hart.voltrus.id:5094` TCP, poll addresses 0-4,
  the device tags from README.md, commands 3 and 9 on a timer.
- Any IEC 61850 client in the Explorers: `demo-iec61850.voltrus.id:10102` (not 102), browse
  `VoltrusSS01`, enable `MEAS/LLN0.RP.urcbMeas01` with GI; the control panel pre-filled with
  `CTRL/CSWI99.Pos` (SBO enhanced). Plant breakers have no control action.
- OPC-UA Explorer: an "Alarms" view preset subscribing to the Server object with the
  AlarmConditionType fields (Acknowledge on the DemoCycle alarm works every 4 minutes) and a
  history preset for `WTP.clearwell_level` over the last hour.

## Guard rails

- Every preset names the host in the UI ("public test server, shared with everyone"), so nobody
  mistakes it for their own plant.
- Presets never send credentials other than the published demo user.
- If the host is down, show "The public test server isn't answering" with a link to
  voltrus.id/test-servers/ rather than a raw socket error.
- No telemetry is added for it. The existing usage ping already counts app opens.

## Order

1. Tools (one release covers Modbus, OPC UA and MQTT on Mac, Windows and Linux).
2. Modbus Poll (largest audience on the register pages).
3. OPC-UA Explorer, then MQTT Explorer.
