# mt-secsgem

A pure-Rust **SECS/GEM** stack: an async GEM **host** (client) and a GEM **equipment simulator**,
both on top of the same HSMS and SECS-II implementation. No C library is involved, so it builds
and runs on macOS (and anywhere else Rust does).

- `hsms`: HSMS (SEMI E37) over TCP: framing, Select / Deselect / Linktest / Separate / Reject,
  timers T3 T5 T6 T7 T8, active and passive connections, a message log stream.
- `item` and SML: the SECS-II (SEMI E5) item codec and the SML text notation
  (`S1F13 W <L [2] <A "MDLN"> <A "SOFTREV">>.`), rendering and parsing.
- `GemHost`: typed async helpers for the GEM (SEMI E30) messages a host uses, plus raw sends.
- `EquipmentSimulator`: a wafer processing chamber behind a GEM interface, driven by a mutable,
  serde-serializable `EquipmentModel` a UI can change while a host is connected.

```rust
let host = GemHost::connect(GemHostConfig::new("192.168.1.60:5000")).await?;
let (ack, tool) = host.establish_communications().await?;     // S1F13/S1F14
host.define_reports(&[ReportDef { rptid: 1, vids: vec![12, 4] }]).await?;          // S2F33
host.link_event_reports(&[EventLink { ceid: 100, rptids: vec![1] }]).await?;       // S2F35
host.enable_events(true, &[100]).await?;                                           // S2F37
let mut events = host.subscribe();                                 // S6F11 arrive here, already acked
host.remote_command("START", &[CommandParam::new("PPID", Item::ascii("ETCH_SIO2"))]).await?;
host.disconnect();
```

```text
cargo run -p mt-secsgem --example gem_sim -- 5000 127.0.0.1 --run
```

## Not verified against real equipment

**This crate has never talked to real semiconductor equipment or a real factory host.** It was
tested against itself and against one third-party implementation (below). The SEMI standards
(E37, E5, E30) are paid documents and were **not consulted**; message layouts and codes come from
the sources listed under "Sources", so a misreading shared by those sources and this crate would not
have been caught. Real tools differ in id types, optional items, state-model details and which GEM
capabilities they implement; expect to adjust `IdFormat`, timers and the raw message API.

## What is implemented

### HSMS (E37)

- Frame: 4-byte length, 10-byte header (session id, byte 2, byte 3, PType, SType, system bytes).
  Frames split across reads or coalesced in one read are handled; lengths below 10 or above
  `max_message_len` (16 MiB) close the connection.
- Control messages: Select.req/rsp (status 0 ok, 1 already active, 2 not ready, 3 exhausted),
  Deselect.req/rsp, Linktest.req/rsp (session id `0xFFFF`), Separate.req, Reject.req (SType not
  supported, PType not supported, transaction not open, entity not selected).
- Active mode (`HsmsConnection::connect`, `GemHost::connect`) and passive mode (`HsmsListener`,
  `GemHost::accept`, the simulator's default). Both ends use the same `HsmsConnection`.
- Timers, with E37 defaults: **T3** reply 45 s (fails the one call, `Timeout(T3)`), **T5**
  connect separation 10 s (`Connector` waits between attempts; the simulator's active mode uses
  it), **T6** control transaction 5 s (closes the connection), **T7** not-selected 10 s (runs
  while TCP is up and the session is not selected, also after a Deselect), **T8** inter-character
  5 s (applied between reads inside a frame; an idle line is not a T8). Optional periodic Linktest.
  All are `HsmsConfig` fields in milliseconds.
- System bytes, device id, a log stream (`subscribe_log`) of every message in both directions,
  and `start_io` to run HSMS over any byte stream.

### SECS-II (E5) items

List, Binary, Boolean, ASCII, JIS8 (raw JIS-X-0201 bytes, no transcoding), I1 I2 I4 I8, U1 U2 U4
U8, F4 F8. One to three length bytes: the encoder uses the fewest, the decoder accepts all three.
Truncation, unknown format codes, trailing bytes, bad array lengths and nesting deeper than 64 are
errors. ASCII keeps one char per byte (bytes above 0x7f survive a round trip as U+0080..U+00FF).

SML: `Item::to_sml` / `to_sml_pretty` / `from_sml`, `SecsMessage::to_sml` / `from_sml`. Text
that is not printable ASCII is written as `0x..` bytes (`<A "line" 0x0A "next">`) instead of an
escape syntax; the parser also takes `[n]` sizes (checked), hex or decimal numbers and
`T`/`F`/`TRUE`/`FALSE`.

### GEM host (`GemHost`)

| Helper | Messages |
| --- | --- |
| `are_you_there` | S1F1 / S1F2 |
| `establish_communications` | S1F13 / S1F14 |
| `request_offline`, `request_online` | S1F15 / S1F16, S1F17 / S1F18 |
| `status_variables`, `status_variable_names` | S1F3 / S1F4, S1F11 / S1F12 |
| `equipment_constants`, `set_equipment_constants`, `equipment_constant_names` | S2F13 / S2F14, S2F15 / S2F16, S2F29 / S2F30 |
| `define_reports`, `link_event_reports`, `enable_events` | S2F33 / S2F34, S2F35 / S2F36, S2F37 / S2F38 |
| `remote_command` | S2F41 / S2F42 |
| `enable_alarms`, `list_alarms` | S5F3 / S5F4, S5F5 / S5F6 |
| `process_program_list` | S7F19 / S7F20 |
| `terminal_display` | S10F3 / S10F4 |
| `send_raw`, `send_sml` | anything else |

Received and answered automatically, and published on `subscribe()` as `HostEvent`: S6F11 event
report (S6F12 `<B 0>`), S5F1 alarm report (S5F2), S10F1 terminal request (S10F2), S1F1 (S1F2
`<L>`), S1F13 (S1F14 with `COMMACK` 0); S9Fx messages from the equipment; unknown primaries get
S9F5 (known stream) or S9F3 (unknown stream) and appear as `HostEvent::Unhandled`.

Acks are typed enums (`Hcack`, `Eac`, `Drack`, `Lrack`, `Erack`, `OnlAck`, `Ackc5`, ...); an
equipment refusing is a normal answer. Errors (`SecsError`) are: `Timeout(T3|T5|T6|T7|T8)`,
`S9(S9Error)` (an S9Fx the equipment sent about this very transaction, matched by the system bytes
in its `MHEAD`, so it fails at once instead of after T3), `Rejected { reason }` (Reject.req),
`Aborted` (`S{n}F0`), `SelectRefused`, `UnexpectedReply` (the reply is not the documented shape),
codec and I/O errors. The id item type the host sends is `IdFormat` (default U4); every integer
width is accepted on receipt.

### Equipment simulator (`EquipmentSimulator`)

Passive on `127.0.0.1:5000`, device id 0, by default (`SimulatorConfig`); `SimMode::Active` connects
to a host instead and reconnects after T5. One selected session at a time; a second connection is
closed. Simulated time advances on a tick (`tick_ms`) or by hand (`advance`).

- **Control state** (E30): equipment offline, attempt online, host offline, online local, online
  remote (`ControlState`, SV 2). S1F15 takes an online tool to host offline, S1F17 takes host offline
  online (`ONLACK` 2 when already online, 1 when the operator holds it offline); the operator's
  side is `operator_offline`, `operator_online`, `operator_set_remote`. Attempt online succeeds when
  the host is communicating and otherwise falls back to equipment offline. While equipment offline,
  S1F1 is answered with S1F0.
- **Communication state**: disabled, wait CRA, wait delay, communicating. After Select the
  simulator sends S1F13 until the host answers `COMMACK` 0, waiting the establish-communications
  timeout (EC 1005) between attempts (`initiate_communication`, on by default); a host S1F13 is
  answered at once. Events and alarms are only sent while communicating and online.
- **Tool**: a chamber with process state (idle, executing, paused), pressure and temperature that
  follow the process setpoints, wafer count, lot id and active PPID. Remote commands `START`
  (`PPID`, `LOTID`), `STOP`, `PAUSE`, `RESUME` (only online remote; `HCACK` 2 otherwise).
- **SVIDs** 1 Clock, 2 ControlState, 3 PreviousControlState, 4 ProcessState, 5
  PreviousProcessState, 6 CommunicationState, 10 ChamberPressure, 11 ChamberTemperature, 12
  WaferCount, 13 ActivePPID, 14 ProcessElapsed, 15 LotID, 16 AlarmsSet.
- **ECIDs** with ranges (1001 ProcessTemperature 20-400, 1002 ProcessTime 1-3600, 1003
  ProcessPressure 1-1000, 1004 MaxWafersPerLot 1-25, 1005 EstablishCommTimeout 1-120). S2F15 checks
  existence (`EAC` 1), busy (2; the three process constants are locked while a process runs) and
  range/type (3) for the whole message before applying any of it; a number of another type is
  converted when it fits.
- **CEIDs** 100 ProcessStarted, 101 ProcessCompleted, 102 ProcessStopped, 103 ProcessPaused, 104
  ProcessResumed, 201-204 control state entered (offline, local, remote, host offline), 300 AlarmSet,
  301 AlarmCleared. All start disabled; S2F37 enables them.
- **Reports**: S2F33 and S2F35 are stored as the spec describes (`DRACK` 1-4, `LRACK` 1-5, empty
  lists delete, a report with no VIDs deletes it). VIDs are status variables and equipment
  constants. An enabled event is sent as S6F11 with the values of that moment, linked or not.
- **Alarms** (ALID with ALCD and ALTX): 1 chamber over temperature (category 2), 2 door open (1), 3
  pump warning (6). `raise_alarm` / `clear_alarm` send S5F1 (set bit in `ALCD`) when the alarm is
  enabled (S5F3), then fire the AlarmSet / AlarmCleared event. S5F5 lists them.
- S7F19 process program list (`ppids`), S10F3 terminal display (kept in `terminal_messages`).
- Unknown streams and functions get S9F3 / S9F5, malformed text gets S9F7, a wrong device id gets
  S9F1.
- The model is `Serialize`/`Deserialize`; `with_model` changes it under the lock the handlers use
  and sends what the change queued. `subscribe_log` streams every message.

### Not implemented

Spooling (S6F23 and the spool state model: events during a lost connection are dropped), trace
data (S2F23, S6F1), limits monitoring (S2F45), data variables as a separate id space, multi-block
messages (S6F5), S6F15/S6F19 event report requests, S1F21-S1F23, S2F17/S2F31 clock, S2F21 remote
command without parameters, S2F43 spooling streams, process program transfer (S7F1-S7F6, S7F17),
S5F7, S9F9/S9F11/S9F13 generation, the E37 selected-state edge cases not listed above, HSMS-SS
generic sessions, TLS, SECS-I (serial), and every other stream (3, 4, 14, 16, 17...). Use
`send_raw` for the other messages; the simulator answers them with S9F5.

## What was verified

- `cargo test -p mt-secsgem`: codec round trips for every item type, byte-exact layouts, the
  three length-byte forms, malformed input; SML render/parse round trip (single line and
  indented); byte-exact HSMS control handshakes, reject cases, framing (split, coalesced,
  byte by byte), typed select/abort/S9/reject errors; **T3, T6, T7, T8 and periodic linktest with a
  paused tokio clock** (exact durations); T5 spacing; host and simulator over loopback TCP for
  every helper (establish communications, online/offline, SV read and names, EC read/names/set with
  range, busy and type checks, define/link/enable then S6F11 on process start and completion with
  the right values, alarms set/clear/enable/list, remote commands, process program list, terminal
  display, S9 errors, equipment-initiated S1F13 with retry, active-mode simulator with T5
  reconnect, model changes while running, log stream).
- **Interop with independent stacks**: see [Interop matrix](#interop-matrix) below. Automated in CI
  since 2026-12-06 (`interop/run.sh`, `.github/workflows/secsgem-interop.yml`). Before that, the
  secsgem pairing was run once by hand (2026-11, 21 + 21 checks, all passed).
  - What the secsgem pairing showed: secsgem leaves the W-bit clear on S5F3, S5F1 and some others and still waits
    for the reply, so both sides here answer recognized primaries without the W-bit too (a reply nobody
    expects is harmless; a missing one is a hang). When both sides send S1F13 at once secsgem logs
    "unexpected function s01f14" and carries on. secsgem encodes EC min/max as I8 and equipment
    constant values as the type declared in Python; this crate returns whatever type arrives.
- **Not verified:** anything against real equipment or a commercial host, the exact wording of
  any SEMI document, Windows/macOS runs (the tests ran on Linux).

## Interop matrix

Run on 2026-12-06 with `crates/mt-secsgem/interop/run.sh` (Linux, JDK 21, Python 3.12) and in CI on every
change to this crate. Versions: **mt-secsgem 2.0.0** (this workspace); **secs4java8** commit
[`66aca24`](https://github.com/kenta-shimizu/secs4java8/commit/66aca24d09f24540413f07b671f2ff55f5f25502)
(2024-05-06; the project has no releases) with one race fix applied (see `interop/README.md`);
**bparzella/secsgem 0.3.0** from PyPI, unchanged. What each peer contributes, and the equipment
profile both third-party equipments implement, are in [`interop/README.md`](interop/README.md).

Pass = the check ran against the other stack and the answer was the documented one (values compared,
not just "a reply came"). "n/a" = the check does not apply to that pairing.

### Their equipment, our host (`GemHost`)

| Check | secs4java8 equipment | secsgem equipment |
| --- | --- | --- |
| HSMS connect + Select | pass | pass |
| S1F13/S1F14 establish communications (`COMMACK` 0, `MDLN`) | pass | pass |
| S1F3/S1F4 status variables (U4 and ASCII values) | pass | pass |
| S1F11/S1F12 SV names and units | pass | pass |
| S2F13/S2F14 equipment constants | pass | pass |
| S2F29/S2F30 EC names, min, max, units | pass | pass |
| S2F15/S2F16 EC write, accepted and read back | pass | pass |
| S2F15/S2F16 out of range (`EAC` 3, value unchanged) | pass | pass |
| S2F15/S2F16 unknown ECID (`EAC` 1) | pass | pass |
| S2F33/S2F34 define report | pass | pass |
| S2F35/S2F36 link report to two events | pass | pass |
| S2F37/S2F38 enable events | pass | pass |
| S5F3/S5F4 enable alarm | pass | pass |
| S2F41/S2F42 START with `PPID` (`HCACK` 0, or 4 from secsgem) | pass | pass |
| S6F11 on START, report values checked (S6F12 sent) | pass | pass |
| S5F1 alarm set (S5F2 sent) | pass | pass |
| S5F5/S5F6 alarm list shows it set | pass | pass |
| S2F41 STOP, then S6F11 with the new values | pass | pass |
| S5F1 alarm cleared | pass | pass |
| S2F41 unknown command (`HCACK` 1) | pass | pass |
| Link loss (equipment drops TCP) noticed | pass | pass |
| Reconnect, Select, S1F13 and S1F3 again | pass (with the race fix) | pass |
| **Total** | **23/23** | **23/23** |

### Our equipment simulator, their host

| Check | secs4java8 host | secsgem host |
| --- | --- | --- |
| HSMS connect + Select | pass | pass |
| Equipment-initiated S1F13 after Select, answered by the host | pass | n/a (GemHostHandler answers it internally) |
| S1F13/S1F14 from the host (`COMMACK` 0, `MDLN`) | pass | pass |
| S1F3/S1F4 status variables | pass | pass |
| Remote control state: `ControlState` SV is 5 (online remote) | pass | pass |
| S1F11/S1F12 SV names and units | pass | pass |
| S2F13/S2F14 equipment constants | pass | pass |
| S2F29/S2F30 EC name, min, max | pass | pass |
| S2F15/S2F16 EC write, accepted and read back | pass | pass |
| S2F15/S2F16 out of range (`EAC` 3, value unchanged) | pass | pass |
| S2F15/S2F16 unknown ECID (`EAC` 1) | pass | pass |
| S2F33/S2F34 define report | pass | pass |
| S2F35/S2F36 link report | pass | pass |
| S2F37/S2F38 enable events | pass | pass |
| S5F3/S5F4 enable alarms | pass | pass |
| S2F41/S2F42 START with `PPID` (`HCACK` 0) | pass | pass |
| S6F11 ProcessStarted with the report's values | pass | pass |
| S2F41 STOP (`HCACK` 0), S6F11 ProcessStopped | pass | pass |
| S2F41 unknown command (`HCACK` 1) | pass | pass |
| S5F1 alarm report (W-bit set, answered) | pass | pass |
| S5F5/S5F6 alarm list (ALID as vector / as list) | pass (after the fix below) | pass |
| S1F15 offline: `OFLACK` 0, `ControlState` 3, START refused (`HCACK` 2) | pass | pass |
| S1F17 online: `ONLACK` 0, `ControlState` 5 | pass | pass |
| Host drops the link and reconnects: Select, S1F13, S1F3 | pass | pass |
| **Total** | **25/25** | **24/24** |

Not covered by any pairing: real equipment, a commercial host, online local (the simulator's
operator side; no host message selects it), spooling, SECS-I.

### Found by these runs

- **Fixed here:** the simulator answered S5F5 with S9F7 when `ALID` came as one integer vector
  (`<U4>`, `<U4 [2] 1 3>`), which is how secs4java8-based hosts and many GEM manuals send it; it only took
  secsgem's list of single ids. It now takes both (test: `sim::handler::tests::alarms`). The host still
  sends the list form, which secsgem's equipment requires; whether a given real tool takes the list form is
  not known.
- **secs4java8 bug, not changed on our side:** a constructor race leaves a session selected with a dead
  reader (details and the patch in `interop/README.md`). Our host handles it the way a host should: the
  linktest times out (T6), the connection closes, and it connects again.
- **secsgem behaviour, not changed on our side:** its equipment marks an alarm set only after the host
  has answered its S5F1, so an S5F5 sent in that gap still shows it cleared; it ignores the `MDLN` the
  application would set (only a private field holds it); when both sides send S1F13 at once its host logs
  "unexpected function s01f14" and carries on; on Python 3.14 its passive equipment closes its listening
  socket after a client that connects and leaves without selecting (`OSError: Bad file descriptor` in
  its accept thread), so it accepts nobody after a port probe.

### Inferred, not from a source I could check

- E37 details taken from memory and secsgem rather than the standard: Select.rsp echoes the
  request's session id; Reject.req uses the rejected message's session id and system bytes, with
  byte 2 the rejected PType/SType (0 for a data message) and byte 3 the reason; the
  Reject for a reply with no open transaction; T7 also applies after Deselect.
- GEM behaviours that real equipment may do differently: unknown SVID/ECID values come back as a
  zero-length list, unknown names as empty strings; S5F3 with a zero-length `ALID` means all alarms;
  S1F1 in equipment offline is aborted; control-state CEIDs are the only events sent while host
  offline; the `HCACK` choices for STOP/PAUSE/RESUME ("already in condition" is 5); the ids,
  names, ranges, alarm texts and process dynamics are made up to look plausible.
- Ack code names (`Hcack`, `Eac`, ...) and meanings follow the secsgem data-item documentation.

## Naming

SECS/GEM, SECS-II, HSMS and the SEMI standards E5, E30 and E37 belong to **SEMI**. `mt-secsgem` is an
independent implementation; it is not affiliated with, endorsed by or certified by SEMI, and it
contains no text from the SEMI standards. Passing its tests says nothing about SEMI compliance.

## Sources

- [bparzella/secsgem](https://github.com/bparzella/secsgem) (Python, LGPL-2.1-or-later): stream and
  function layouts, data item meanings, ack codes, the state models and the HSMS header layout
  were read from its source and ported to Rust; used as the cross-check peer. See `NOTICE`.
- The SML notation as printed by secsgem and the usual SECS tools (`S1F13 W <L ...>.`).
- Public descriptions of HSMS (E37), SECS-II (E5) and GEM (E30), as reflected in the source above.
  The standards themselves are available from [semi.org](https://www.semi.org) and were not used.

This crate is licensed GPL-3.0-or-later like the rest of the workspace.
