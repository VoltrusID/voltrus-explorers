# IEC 104 Explorer (IEC 60870-5-104) and the `mt-iec104` crate

Status: draft spec, 2026-12-07. Nothing here is built yet. Written for review; no code before the owner says
go. Companion specs: `iec61850-explorer.md` and `dnp3-gaps.md` (this folder), and in voltrus-scada
`docs/specs/iec104-driver.md` (the SCADA driver that reuses this crate).

## Summary

- **What:** an Explorer for IEC 60870-5-104 (104, "IEC 101 over TCP"). It has two sides. The **client**
  is the *controlling station* (master), and the **server** simulates a *controlled station* (outstation, RTU or
  substation gateway). Both sides log and decode every APDU.
- **Why:** 104 is the usual telecontrol protocol between control centres and substations in Europe and much
  of Asia. Factories meet it at the utility interface: incomers, solar and battery plants, and substation
  gateways. Tools and the Explorers have no 60870 code today: a search of `apps/`, `crates/` and `docs/` for
  `60870|iec ?104|2404` finds nothing relevant.
  - PLN (Indonesia), from secondary sources (to confirm against the SPLN itself): a 2012 company standard
    (SPLN) names IEC 60870-5-101, -104 and DNP3 for RTU/gateway-to-control-centre links. A training deck
    ranks 101 (redundant) first and 104 as optional. RTUs and gateways need a PLN test certificate covering
    101, 104 and 61850. Sources: ITPLN PETIR journal, a DB FASOP training deck. Which protocol PLN uses at
    which voltage level and region is **to confirm**.
- **Shared crate:** `crates/mt-iec104`, in-house and permissive-dependency only, like `mt-dnp3`. It holds
  codec, link and session engine, and master and outstation APIs. voltrus-scada uses the same crate for its
  driver.
- **Shape:**
  - a standalone Tauri app (`apps/iec104-explorer`), following the DNP3 Explorer;
  - plus a 104 protocol in Voltrus Tools (`vt-engine/src/iec104`), following Tools' DNP3.
  - 101 (serial, FT 1.2) is a possible later phase; the ASDU layer is shared.
- **Effort:** phase 1 (crate + Explorer, master and simulator, no TLS) is about **8 developer-weeks**.
  Phase 2 (Tools, redundancy groups, files, TLS) is about **5**.

---

## 1. The protocol, in the depth the tool must show

References: IEC 60870-5-104:2006 (Ed.2) with Amendment 1 (2016); IEC 60870-5-101:2003 (Ed.2) for the
ASDU types; IEC 60870-5-4 (application information elements) and -5 (basic application functions) for data
encoding and procedures. Clause numbers below are **to confirm** against the purchased texts before the
crate's doc comments cite them.

### 1.1 APCI (transport layer framing)

| Field | Size | Values |
|---|---|---|
| Start | 1 | `0x68` |
| Length of APDU | 1 | 4–253 (control field + ASDU) |
| Control field | 4 | I, S or U format (below) |

| Format | Control octet 1 | Octets 2–4 | Meaning |
|---|---|---|---|
| I | bit 0 = 0 | N(S) (15 bits, octets 1–2), N(R) (15 bits, octets 3–4) | numbered information transfer, one ASDU |
| S | `0x01` | N(R) in octets 3–4 | acknowledge only |
| U | bits 0–1 = `11` | zero | STARTDT act `0x07` / con `0x0B`, STOPDT act `0x13` / con `0x23`, TESTFR act `0x43` / con `0x83` |

Parameters and the defaults the standard gives (all configurable per connection):

| Parameter | Default | Meaning |
|---|---|---|
| t0 | 30 s | connection establishment timeout |
| t1 | 15 s | timeout for an acknowledgement of a sent I frame or a U act; on expiry, close |
| t2 | 10 s | acknowledge received I frames at the latest after t2 (t2 < t1) |
| t3 | 20 s | send TESTFR act after this long without traffic |
| k | 12 | max unacknowledged I frames the sender may have outstanding |
| w | 8 | acknowledge at the latest after w received I frames (recommended w ≤ ⅔ k) |

The controlling station connects (TCP client, port 2404) and sends STARTDT act. Until STARTDT con, the
controlled station must not send I frames.

### 1.2 ASDU (application layer)

| Field | Size in 104 | Notes |
|---|---|---|
| Type identification | 1 | table 1.3 |
| Variable structure qualifier (VSQ) | 1 | SQ bit (bit 8): 0 = each object has its own IOA; 1 = one IOA, consecutive elements. Number of objects 0–127 |
| Cause of transmission (COT) | 2 | cause (6 bits), P/N bit (negative confirm), T bit (test), then the originator address octet |
| Common address (CA) | 2 | station address; `0xFFFF` = global (broadcast) |
| Information object address (IOA) | 3 | per object (or once when SQ = 1) |

101 lets projects choose COT (1–2), CA (1–2) and IOA (1–3) sizes; 104 fixes them as above. The crate keeps
the sizes as parameters (101 later, and a few non-standard 104 devices) with the 104 values as defaults.

Causes the UI names (others shown as numbers): 1 periodic/cyclic, 2 background scan, 3 spontaneous, 4
initialised, 5 request, 6 activation, 7 activation confirmation, 8 deactivation, 9 deactivation confirmation,
10 activation termination, 11 return info caused by a remote command, 12 … by a local command, 13 file
transfer, 20 interrogated by station interrogation, 21–36 interrogated by group 1–16, 37 requested by
general counter request, 38–41 by counter group 1–4, 44 unknown type ID, 45 unknown COT, 46 unknown CA,
47 unknown IOA.

### 1.3 Type identifications in scope

104 does **not** use the 101 types with the short CP24Time2a time tag (2, 4, 6, 8, 10, 12, 14, 16, 17, 18,
19) or C_TS_NA_1 (104) and C_CD_NA_1 (106). The decoder still recognises them and flags "not allowed in
104", because broken gateways send them.

| Group | Type IDs |
|---|---|
| Monitor, no time | 1 M_SP_NA_1, 3 M_DP_NA_1, 5 M_ST_NA_1, 7 M_BO_NA_1, 9 M_ME_NA_1 (normalised), 11 M_ME_NB_1 (scaled), 13 M_ME_NC_1 (float), 15 M_IT_NA_1 (integrated totals), 20 M_PS_NA_1 (packed SP with status change detection), 21 M_ME_ND_1 (normalised, no quality) |
| Monitor, CP56Time2a | 30 M_SP_TB_1, 31 M_DP_TB_1, 32 M_ST_TB_1, 33 M_BO_TB_1, 34 M_ME_TD_1, 35 M_ME_TE_1, 36 M_ME_TF_1, 37 M_IT_TB_1, 38 M_EP_TD_1, 39 M_EP_TE_1, 40 M_EP_TF_1 (protection equipment events) |
| Control, no time | 45 C_SC_NA_1, 46 C_DC_NA_1, 47 C_RC_NA_1 (regulating step), 48 C_SE_NA_1, 49 C_SE_NB_1, 50 C_SE_NC_1 (set points), 51 C_BO_NA_1 (bitstring 32) |
| Control, CP56Time2a | 58 C_SC_TA_1, 59 C_DC_TA_1, 60 C_RC_TA_1, 61 C_SE_TA_1, 62 C_SE_TB_1, 63 C_SE_TC_1, 64 C_BO_TA_1 |
| System, monitor | 70 M_EI_NA_1 (end of initialisation) |
| System, control | 100 C_IC_NA_1 (interrogation), 101 C_CI_NA_1 (counter interrogation), 102 C_RD_NA_1 (read), 103 C_CS_NA_1 (clock sync), 105 C_RP_NA_1 (reset process), 107 C_TS_TA_1 (test command with time) |
| Parameter | 110 P_ME_NA_1, 111 P_ME_NB_1, 112 P_ME_NC_1, 113 P_AC_NA_1 |
| File transfer | 120 F_FR_NA_1, 121 F_SR_NA_1, 122 F_SC_NA_1, 123 F_LS_NA_1, 124 F_AF_NA_1, 125 F_SG_NA_1, 126 F_DR_TA_1, 127 F_SC_NB_1 (query log, added in Ed.2 / A1: to confirm which) |

Phase 1 encodes and decodes everything except file transfer (120–127), which phase 2 decodes and later
implements (section 7).

### 1.4 Information elements

- **Quality:** SIQ / DIQ / QDS carry IV (invalid, 0x80), NT (not topical, 0x40), SB (substituted, 0x20), BL
  (blocked, 0x10); QDS adds OV (overflow, 0x01). Protection events carry QDP with EI (elapsed time invalid,
  0x08). Integrated totals (BCR) carry a 5-bit sequence number and CY (carry), CA (counter adjusted), IV.
- **DPI:** 0 indeterminate/intermediate, 1 off/open, 2 on/closed, 3 indeterminate (faulty).
- **CP56Time2a** (7 octets): milliseconds 0–59999, minutes + IV bit, hours + SU (summer time) bit, day of
  month + day of week, month, year 0–99. The decoder shows IV and SU; a time with IV set is shown and kept,
  but marked invalid.
- **Command qualifiers:** SCO/DCO/RCO: S/E (bit 8, 1 = select, 0 = execute), QU (bits 3–7: 0 no additional
  definition, 1 short pulse, 2 long pulse, 3 persistent). Set points: QOS with S/E and QL.
- **QOI** (interrogation): 20 station, 21–36 groups 1–16. **QCC** (counter interrogation): RQT 1–4 group,
  5 general; FRZ 0 read, 1 freeze without reset, 2 freeze with reset, 3 reset.

### 1.5 Procedures the tool must exercise

1. **Station initialisation:** the outstation sends M_EI_NA_1 COT 4 after a (re)start; the master then
   runs a general interrogation.
2. **General interrogation:** C_IC_NA_1 act → actcon → data at COT 20 (or 21–36 for groups) → actterm.
3. **Counter interrogation:** C_CI_NA_1 with QCC → actcon → M_IT at COT 37–41 → actterm.
4. **Spontaneous data:** COT 3, with and without time tags. Deadbands are configured in the outstation
   (or remotely with P_ME_* / P_AC_NA_1).
5. **Cyclic data:** COT 1 at a configured period.
6. **Read:** C_RD_NA_1 for one IOA → data at COT 5.
7. **Clock synchronisation:** C_CS_NA_1 act / actcon. 104 has no delay acquisition, so its accuracy is
   bounded by network delay; NTP/PTP in the station is the usual alternative.
8. **Commands:** direct execute, or **select-before-operate**: select (S/E = 1) → actcon → execute (S/E = 0)
   → actcon → actterm, then the position point changes spontaneously (COT 3 or 11). Deactivation (COT 8)
   cancels a selection. Commands with time tags (58–64) are rejected by an outstation when the time is
   too old (a configurable window).
9. **Test command:** C_TS_TA_1 round trip.
10. **Redundancy groups (Ed.2):** a controlled station accepts several connections in one redundancy group.
    Only one is started (STARTDT) at a time; the others stay connected, stopped, and supervised by TESTFR.
    The controlling side switches with STOPDT on one and STARTDT on another. The rules for buffered
    unconfirmed data across the switch are **to confirm** against the standard's text.

---

## 2. The crate: `crates/mt-iec104`

### 2.1 Build or buy

| Option | Licence | State (crates.io / GitHub, 2026-12-07) | Verdict |
|---|---|---|---|
| Own crate, as `mt-dnp3` | ours (GPL-3.0-or-later, CLA) | – | **chosen.** 104 is small (APCI + ASDU codec + a session state machine), and the repo already owns every other protocol stack except OPC UA and EtherCAT. Same house style, tap and test approach as `mt-dnp3` |
| `iec104` (mzaniolo) | MIT | 0.6.0, created 2025-07, 14 stars, ~3.9k downloads | reference and interop oracle in tests, not a dependency |
| `iec60870` (hupe1980) | MIT OR Apache-2.0 | 0.6.0, created 2026-11, 0 stars | too new to depend on; useful to read |
| `fegrid-iec60870-*` | MIT OR Apache-2.0 | 0.1.0, created 2026-10, includes 62351-5 "scaffolding" and file transfer | too new; watch it |
| `voltage_iec104` | MIT OR Apache-2.0 | 0.1.0, one release (2025-12) | no |
| `lib60870` / `lib60870-sys` (bindings to MZ Automation lib60870-C) | **GPL-3.0** (C library is GPL-3.0 or commercial) | mature C library, 611 stars | **not usable**: GPL-only bindings conflict with the CLA-based App Store and closed builds (`CLA.md:8-11`). A commercial lib60870 licence would be needed (price to confirm). Use the C library's examples as the interop peer in CI instead |

The workspace denies `unsafe_code`; the crate needs none.

### 2.2 Modules

| Module | Content |
|---|---|
| `apci` | frame parse/build, length bounds 4–253, N(S)/N(R) arithmetic mod 2^15, U codes |
| `asdu` | header with configurable sizes, SQ = 0 and SQ = 1, every type ID in 1.3 (file transfer decode-only in phase 1), round-trip tests per type |
| `elements` | SIQ/DIQ/QDS/QDP/BCR/SCO/DCO/RCO/QOS/QOI/QCC/QRP, normalised (±1 − 2⁻¹⁵) and scaled values, CP56Time2a ↔ `chrono` (UTC or a configured station zone, SU bit honoured) |
| `session` | sans-IO state machine for one connection: STARTDT/STOPDT/TESTFR, k/w windows, t0–t3, sequence checking, closes on protocol errors with a reason. Pure functions of (events, time) → actions, so it can be tested with a simulated clock |
| `master` | tokio client: connect, auto-STARTDT, GI on start / reconnect / M_EI_NA_1, counter interrogation, read, clock sync, commands (direct and SBO with per-command timeout and actterm wait), per-CA point images |
| `outstation` | tokio server: several connections, redundancy group policy (phase 2), per-CA databases, spontaneous with deadbands, cyclic, GI / counter interrogation answering, command handling (direct, SBO with select timeout, time-tagged command age check), M_EI_NA_1 on start |
| `tap` | `TrafficTap` like `mt-dnp3` (`crates/mt-dnp3/src/client.rs:51-65`): every APDU with direction, raw octets, decoded APCI, decoded ASDU, session state, and window and timer snapshots |
| `profile` | the standard's **interoperability list** (the device "interop table") as data: which types, causes, parameters, and k/w/t values a device supports. Import/export as JSON; used by the simulator and the driver |

`mt-protocol::ProtocolClient` (`crates/mt-protocol/src/traits.rs:3-15`) is implemented for the master, so the
generic connect/read/write path works.

### 2.3 Strictness

- **Parser:** lenient by default; every deviation becomes a warning in the log, never a silent drop. Examples:
  - wrong length;
  - an I frame before STARTDT con;
  - N(S) out of sequence;
  - a type not allowed in 104;
  - an unknown COT;
  - a reserved bit set.
- **Strict mode:** the master closes the connection on what the standard treats as a protocol error. That
  mode is the one a SCADA driver uses.
- The grid lab's codec (`control-centre-infra-lab/app/ccl/iec104.py`) shows the failure modes to test
  against:
  - 2-octet COT with the originator forced to 0;
  - the T bit dropped;
  - SQ = 1 unsupported;
  - QDS and DIQ quality lost;
  - no length or sequence checks;
  - I frames accepted before STARTDT.

  Every one of these becomes a test case.

---

## 3. Explorer features

### 3.1 Client (controlling station)

- Connection: host (name or IP; the DNP3 crate's IP-literal limitation at
  `crates/mt-dnp3/src/client.rs:240-243` is not repeated), port 2404, CA, originator address, k/w/t0–t3,
  auto-STARTDT on/off, auto-GI on/off, GI period, time zone of the station's timestamps (UTC default).
- Buttons: STARTDT / STOPDT / TESTFR, GI (station or group 1–16), counter interrogation (QCC builder),
  read IOA, clock sync (now or a chosen time), test command, reset process (with a confirm).
- **Point table** per CA, filled from what arrives:
  - Columns: IOA, type, value, quality flags as chips, source time (CP56) and receive time with the
    difference, COT of the last update, update count.
  - Named points from a tag file (3.4). Unknown IOAs are listed, not dropped.
- **Event list (SOE):** every time-tagged object in arrival order with its source time. It sorts by
  source time and shows out-of-order arrivals: buffered events after a reconnect arrive late, and that is
  the point of time tags.
- **Commands:**
  - A dialog per point builds C_SC/C_DC/C_RC/C_SE/C_BO, with or without time tag, and QU.
  - Mode: direct, or **select → execute** as two explicit steps with a countdown for the outstation's select
    timeout, or "select and execute" as one action.
  - The dialog shows each step's reply (actcon, P/N, actterm). It then waits for the position feedback,
    and says "accepted" (actcon), "completed" (actterm) and "position confirmed" (the monitored point
    changed) separately. The lab deck makes the same distinction: "Actcon only means the RTU accepted it".
- **Session panel:**
  - live V(S)/V(R)/ack values, the k window as a bar (unacknowledged I frames), the w counter;
  - t1/t2/t3 as running countdowns;
  - STARTDT state;
  - reconnect count and last close reason.

  This is the "timers and windows shown" requirement: it is what makes 104 learnable, and it is what field
  engineers debug.

### 3.2 Server (controlled-station simulator)

- One or more CAs per server; device templates (3.5) fill the point database; values move as in the DNP3
  simulator (`crates/mt-dnp3/src/simulation.rs`).
- Spontaneous with per-point deadband, cyclic group, GI groups, counters with freeze, time-tagged events,
  protection events.
- Commands: direct and SBO, select timeout, command age window for time-tagged commands, interlock
  simulation (refuse with P/N), feedback after a configurable operating time (breaker travel), actterm.
- **Fault injection** (Pro): drop or delay acknowledgements (to hit t1), stop answering TESTFR, send I
  frames before STARTDT, wrong N(S), invalid quality bursts, time jumps, an event burst (an "alarm storm"
  of N changes in M ms), buffer overflow, restart with M_EI_NA_1.
- Connection policy: "one started connection per redundancy group" (Ed.2 behaviour) or "accept any" (to show
  why the rule exists: two masters started at once).

### 3.3 Frame log and decoder

- Every APDU: time, direction, format (I/S/U), N(S)/N(R), raw hex, and a decoded tree (APCI → ASDU header →
  objects → elements, bit by bit for quality and qualifiers). The byte walk-through format of the grid course
  (lesson 03) is the model: each octet labelled.
- Filters: format, type ID, COT, CA, IOA, P/N, T bit, warnings only.
- "Paste hex" decoder: a frame or a hex dump from Wireshark or a vendor tool, decoded offline. Free.
- Export: CSV and the capture session format of `protocol-capture.md` when that lands. pcap import of 104
  traffic is a natural phase-2 decoder for that spec (TCP 2404).

### 3.4 Station/IOA tag table

- Columns: name, CA, IOA, expected type, unit, scale, description, group (GI group number), command type and
  mode (direct/SBO), feedback IOA for a command.
- CSV import/export, like `apps/dnp3-explorer/src/points.ts:39`. A *signal list* (the substation's
  point list, often a spreadsheet) is the usual source; the CSV columns match what such lists commonly
  carry (to confirm with a real one).

### 3.5 Device templates

The same shape as the DNP3 ones (`apps/dnp3-explorer/src/templates.ts:1-21`), plus CA, IOA, type ID, GI
group, deadband and command definitions. Built-ins:

- 20 kV feeder bay: breaker DP + trip/close command, P/Q/I/U floats, protection events;
- 150/20 kV transformer bay: tap position M_ST + regulating step command, temperatures;
- solar plant at the grid connection point: P/Q set points (C_SE_NC_1), curtailment status, energy totals;
- factory incomer: breaker, energy counters (M_IT), power factor.

Voltage levels are examples; Indonesian levels are given as typical, not as a PLN specification.

The Tools copy uses `vt-engine/src/templates.rs`, so the simulator plays the same devices in both apps.

### 3.6 Security (phase 2+)

- **TLS per IEC 62351-3** (with the 104 profile of IEC 62351-3 / -5 as applicable): `rustls`, client and
  server certificates, certificate panel shared with the OPC UA Explorer's. Phase 2.
- **Secure authentication** for 101/104 (IEC 60870-5-7, based on IEC 62351-5): later, only if a customer
  asks; adoption in the field is **to confirm**.

---

## 4. Community vs Pro

Consistent with DNP3 Explorer (`README.md:91-94`): one live connection and a point cap in Community,
commands and the simulator in Pro. Constants follow `apps/dnp3-explorer/src/App.tsx:129-130`.

| Capability | Community (free) | Pro |
|---|---|---|
| Connect to one station, STARTDT/STOPDT/TESTFR, GI, read | yes | yes |
| Point table | 10 points shown live (*proposal*, like DNP3) | unlimited |
| Frame log with full decode, timers and windows panel, paste-hex decoder | yes (this is the learning value and the shop window) | yes |
| Event list (SOE) | last 100 events (*proposal*) | unlimited, CSV export |
| Counter interrogation, clock sync, test command | – | yes |
| Commands (direct, SBO, set points, time-tagged) | – | yes |
| Outstation simulator | – | yes, with templates |
| Fault injection, redundancy-group policy | – | yes |
| Several stations at once, tag table CSV import/export, saved profiles > 1 | – | yes |
| Trends | – | yes |
| TLS (phase 2) | – | yes |

Price and `free_since` follow the other Explorers' `store.json`, an owner decision. In
`docs/tools-upsell.md`, the "Only in Voltrus Tools" panel gets an IEC 104 row with handoff
`iec104` host, port, CA.

---

## 5. App Store and platforms

104 is plain TCP. The sandboxed App Store build needs only the network client entitlement for the master,
and network server for the simulator; both are already in `apps/dnp3-explorer/src-tauri/entitlements.plist`.
There are no raw sockets. iOS is possible later, as for the other Explorers (out of scope here).

---

## 6. Tests

- **Golden frames:** from the standard's examples where available (to confirm availability), from the
  grid course `decode_104.py` output, and from public Wireshark sample captures of 104 traffic. Each sample
  is checked for its licence before it is committed.
- **Round trip:** every type ID encoded and decoded; SQ = 0 and 1; boundary values (normalised −1, scaled
  ±32767, NaN float flagged).
- **Session state machine on a simulated clock:**
  - t1 expiry closes;
  - t2 sends S;
  - t3 sends TESTFR;
  - k window blocks;
  - w forces an acknowledge;
  - a wrong N(S) closes in strict mode;
  - STOPDT drains outstanding I frames first.
- **End-to-end:** master ↔ own simulator (GI, counters, SBO, timeouts, reconnect with buffered events).
- **Interop in CI:** against lib60870-C's example server and client (GPL-3.0 programs run as separate
  processes in CI only, never linked or shipped), and against the `iec104` crate.
- **Conformance:** the test cases of IEC TS 60870-5-604 (104 conformance tests; number and edition to
  confirm) as a checklist, not as a certification claim.
- Fuzzing of `apci` and `asdu` parsers (cargo-fuzz), like the 61850 crates under evaluation do.

---

## 7. Phases and effort

Developer-weeks for one developer working with coding agents, as in `protocol-capture.md`.

### Phase 1: crate + standalone Explorer

| Work | Weeks |
|---|---:|
| `mt-iec104` codec (APCI, ASDU, all non-file type IDs, elements, CP56Time2a), golden and fuzz tests | 1.5 |
| `session` state machine (k/w, t0–t3, STARTDT/STOPDT/TESTFR, strict and lenient) with clock-driven tests | 1.0 |
| `master` (GI, counters, read, clock sync, commands direct/SBO, reconnect) and `tap` | 1.0 |
| `outstation` simulator (databases, spontaneous, cyclic, GI groups, commands, SBO, M_EI_NA_1, fault injection) | 1.5 |
| Tauri app: connection, point table, event list, session panel, command dialog, frame log with decode tree, paste-hex | 2.0 |
| Templates, tag table CSV, Community/Pro gating, store.json, docs page, interop CI with lib60870 examples | 1.0 |
| **Total** | **≈ 8** |

### Phase 2: Tools, redundancy, TLS, files

| Work | Weeks |
|---|---:|
| `vt-engine/src/iec104` master and outstation, Tools UI (points, inspector, palette commands), handoff kind `iec104` | 1.5 |
| Redundancy groups in master (several connections, one started, switch-over) and simulator | 1.0 |
| TLS (IEC 62351-3) on `rustls` for master and simulator, certificate UI | 1.0 |
| File transfer (120–127): directory, read a disturbance record or log file from the outstation | 1.0 |
| Parameter loading (P_ME_*, P_AC_NA_1) and the interoperability profile import/export | 0.5 |
| **Total** | **≈ 5** |

### Later

- **101 over serial:** FT 1.2 link layer, balanced and unbalanced, link address, polling of class 1/2 data.
  It reuses `asdu`/`elements`, with configurable field sizes. About 3 weeks; only if there is demand. PLN's
  use of 101 (above) is the reason to keep it on the list.
- Secure authentication (IEC 60870-5-7).
- pcap import of 104 for the capture spec.

---

## 8. Open questions

1. **PLN usage:** which of 101, 104 and DNP3 PLN uses per region and level, and whether it publishes a
   104 interoperability profile (SPLN number to confirm). This decides the built-in templates and
   whether 101 moves up.
2. **Community point cap** (10, like DNP3) and the event list cap: owner decision.
3. Is a separate **standalone app** wanted, or is 104 Tools-only? The spec assumes both, as for DNP3; Tools-only
   saves about 1.5 weeks in phase 1.
4. **Golden test material:** buy IEC 60870-5-104 and the 604 test spec, or rely on public captures and
   lib60870 interop?
5. **Name:** "IEC 104 Explorer" in the UI, `iec104-explorer` in the repo.
