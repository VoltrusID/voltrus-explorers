# DNP3 Explorer and `mt-dnp3`: gap list against IEEE 1815

Status: draft spec, 2026-12-07. An audit of what exists, and a prioritised list of what is missing. No code
before the owner says go.

## Summary

- `mt-dnp3` is an in-house stack (`crates/mt-dnp3/src/lib.rs:3-6`, "extracted from the Voltrus SCADA
  platform") with no external DNP3 dependency, so there is no stepfunc licence question.
  - It is a solid **level 1–2 master** with a useful outstation simulator. Highlights: SBO and direct
    operate with echo and status checks, multi-fragment reassembly, IIN handling, CROB with every control
    code, and 13 conformance tests against published captures.
- Four groups of gaps:
  1. **No security at all:** no secure authentication (SAv5/SAv6), no TLS.
  2. **TCP only:** no UDP, no serial.
  3. **Outstation behaviour that is wrong rather than missing:**
     - events are discarded before the master confirms them;
     - no unsolicited responses are ever generated;
     - IIN2.3 (event buffer overflow) is never set;
     - freeze does nothing.
  4. **The standalone DNP3 Explorer app uses less of the crate than Voltrus Tools does:**
     - no frame log;
     - flags, IIN and event time stamps are dropped by the `read_tags` path.
- Correction to the original brief: the **crate** handles *received* unsolicited responses (master side),
  but the outstation simulator never *sends* them. "Unsolicited support" is half there.
- Priorities (section 3):
  - P1: fix the outstation's correctness and wire the app to what the crate already does.
  - P2: TLS, serial and UDP, unsolicited generation.
  - P3: SAv5, file transfer, device profile.

## 1. Reference points

- **IEEE 1815-2012**: the current DNP3 standard. It incorporates Secure Authentication version 5 (SAv5)
  and defines the subset levels 1–4.
  - Which objects, function codes and qualifiers each level requires is in the standard's subset
    definition tables. The level assignments in section 2 are my reading and are **to confirm** against
    those tables before any is quoted on the website.
- **SAv6:** developed by the DNP Users Group to replace SAv5. Whether it has been published in an IEEE 1815
  revision, or only as a DNP Users Group document, is **to confirm**.
- **TLS:** IEC 62351-3 (TLS profile for TCP-based power protocols), applied to DNP3 per IEEE 1815 / DNP
  Users Group guidance. Exact clause and tech bulletin: **to confirm**.
- **Device profile:** the DNP3 Device Profile document, which has an XML schema maintained by the DNP Users
  Group. Masters and test tools import it to know an outstation's points and capabilities.

## 2. Inventory and gaps

Evidence paths are in `crates/mt-dnp3/src/` unless stated. "App" means `apps/dnp3-explorer`; "Tools" means
`apps/voltrus-tools`.

### 2.1 Transport and link

| Item | State | Evidence | Level (to confirm) |
|---|---|---|---|
| TCP master and outstation | yes | `client.rs:7,245`, `server.rs:241` | all |
| Hostnames | **no**, IP literals only | `client.rs:240-243` | – (usability) |
| UDP, dual end point, listen-mode master | **no** | – | optional (IP networking) |
| Serial | **no** (the repo has `mt-serial`) | – | common in the field |
| Link reset, link status, test link | yes | `client.rs:263-288,658-668`, `server.rs:396-435` | 1 |
| Confirmed user data with FCB/FCV, link retries | **no**: always unconfirmed `0xC4`, FCB never toggled | `datalink.rs:108-111,133-136` | optional; some serial outstations insist |
| Transport segment sequence | **bug**: restarts at 0 for every fragment instead of continuing | `transport.rs:51` | 1 |
| TLS (IEC 62351-3) | **no** | – | security |
| Secure Authentication SAv5 (g120, FC 0x20/0x21/0x83) | **no** | function code enum stops at 0x17, `application.rs:12-34` | security; IEEE 1815-2012 |

### 2.2 Application functions

| Function | Master | Outstation simulator | Evidence |
|---|---|---|---|
| READ class 0/1/2/3, integrity | yes | yes | `application.rs:274-279`, `server.rs:810-866` |
| READ of a range or specific points | **no builder** | serves any variation of g1/g10/g20/g30/g40 but ignores the requested variation | `server.rs:810-866` |
| WRITE time (g50v1), clear restart (g80v1) | yes | yes | `application.rs:301-325` |
| SELECT / OPERATE / DIRECT_OPERATE | yes, one object per request | yes, 10 s select timeout | `client.rs:411-481`, `server.rs:25,669-735` |
| DIRECT_OPERATE_NR | not sent | applied | `server.rs:621-626` |
| IMMED_FREEZE / FREEZE_CLEAR (+NR) | IMMED_FREEZE only | **logged, no frozen counters made** | `server.rs:627-634` |
| FREEZE_AT_TIME | no | answers "not supported" | `server.rs:647-650` |
| COLD / WARM restart | yes | yes | `server.rs:635-645` |
| ENABLE / DISABLE_UNSOLICITED | not sent by the crate | **null response, no effect** | `server.rs:646` |
| Unsolicited responses | received, confirmed, then discarded by the crate's client | **never generated** | `client.rs:515-520` |
| ASSIGN_CLASS | no | no; classes fixed (analog 1, counter 2, binary 3) | `server.rs:70-100` |
| Time sync LAN (RECORD_CURRENT_TIME + g50v3) / non-LAN (DELAY_MEASURE + g52) | **no**: absolute g50v1 write only | not handled | `application.rs:300-310` |
| File transfer (g70, FC 0x19–0x1E) | no | no | – |
| INIT/START/STOP_APPL, SAVE_CONFIG, ACTIVATE_CONFIG | no | no | – |

voltrus-scada's own DNP3 master *does* do LAN and non-LAN time sync (`voltrus-scada/src/dnp3/master.rs:244-282`).
The two stacks have diverged since the extraction. One of the decisions below is whether to merge them back.

### 2.3 Objects

Parsed today: g1v1-2, g2v1-3, g3v1-2, g4v1-3, g10v1-2, g11v1-2, g12v1, g20v1/2/5/6, g21v1/2/5/6/9/10,
g22/g23 v1/2/5/6, g30v1-6, g32v1-8, g40v1-4, g41v1-4 (parse), g42v1-8, g50v1/v3, g51v1-2, g52v1-2, g60v1-4,
g80v1 (`objects.rs:47-283`).

Missing:

- **g0** device attributes (level 4, to confirm);
- **g34** analog input deadbands;
- **g43** analog output events;
- **g13** binary output command events;
- **g110–113** octet strings;
- **g102** unsigned int8;
- **g70** file;
- **g120** authentication;
- delta and other counter variations (g20v3/4/7/8, g21v3/4/7/8/11/12);
- g11v3;
- g50v4.

Other object handling:

- An unknown object **stops the parse** of the rest of the fragment (`objects.rs:329-354`). The points
  before it are kept, the ones after it are lost silently.
- g2v3 relative-time events are sized, but their time is **not combined with the g51 CTO**
  (`objects.rs:277,305-309`).
- The master can send only g12v1 CROB and g41v3 float AO; g41v1/v2/v4 can't be sent (`control.rs:58-64,170-175`).

### 2.4 Qualifiers

- **Controls use qualifier 0x17 only** (1-octet index), so point indexes above 255 cannot be commanded
  (`control.rs:8-9,24-25,178-184`). 0x28 (2-octet index) is needed. This is the most likely gap to bite in
  the field.
- Object-size prefixes 4–6 and free-format 0x5B are rejected (`objects.rs:651-654`); 0x5B is needed for
  SA and files.

### 2.5 Outstation correctness

| Issue | Evidence | Why it matters |
|---|---|---|
| Events removed from the buffer when the READ is answered, **before the CONFIRM** | `server.rs:841` vs `872-899` | A lost response loses events. The standard keeps them until confirmed. A test tool must model this right, because "did the master confirm?" is what users test |
| Event buffer silently drops past 1024 and **never sets IIN2.3** | `server.rs:115-118,569-578` | The master can't detect lost events; overflow handling can't be tested |
| Freeze does nothing | `server.rs:627-634` | Counter freeze is a level 2 function (to confirm) |
| No unsolicited | `server.rs:646` | Unsolicited reporting is how most modern DNP3 outstations run |
| Built-in templates say g30v4 (int16) while the server serves g30v5 | `apps/dnp3-explorer/src/templates.ts:29`, `server.rs:918` | User-visible mismatch |

### 2.6 The standalone app versus the crate

| Item | Evidence |
|---|---|
| No frame log: the app calls `Dnp3Client::connect`, not `connect_with_tap`, so the `TrafficTap` the crate offers is unused; the log is free text | `apps/dnp3-explorer/src-tauri/src/lib.rs:36,170`; `client.rs:51-65,236` |
| `read_tags` → integrity poll → values by group and index: **flags, IIN and event time stamps dropped** | `lib.rs:42-63`, `client.rs:118-136` |
| Master does not act on NEED_TIME, RESTART or overflow automatically (Tools does) | `apps/voltrus-tools/README.md:89-90` |
| `configure_outputs` and `set_flags` (outstation) have no app commands, so the simulator can't force flags or offline points from the app | `lib.rs:371-377` |
| One outstation at a time | `lib.rs:15-17` |
| `write_tag` sends a fixed 1 s pulse CROB | `client.rs:138-144` |

Voltrus Tools already shows flags, variations, event time stamps and an SOE log
(`apps/voltrus-tools/README.md:78-97`). Some of these gaps are deliberate: the "Only in Voltrus Tools"
panel lists DNP3 (`docs/tools-upsell.md`). Flags and the frame log are basic for a protocol Explorer,
though, and the 104 Explorer will have them; leaving them out of the DNP3 Explorer would be inconsistent.

## 3. Prioritised plan

Effort in developer-weeks, as in the other specs.

### P1: correctness and wiring (≈ 3 weeks)

| # | Work | Weeks |
|---|---|---:|
| 1 | Outstation: keep events until CONFIRM; IIN2.3 on overflow with configurable buffer size; real freeze (g21/g23 frozen counters and frozen events) | 0.75 |
| 2 | Continuing transport sequence; parse past unknown objects when the size is known (else stop, and log it); combine g2v3/g4v3 with g51 CTO | 0.5 |
| 3 | Controls with qualifier 0x28 (index > 255) and several objects per request; send g41v1/v2/v4 | 0.5 |
| 4 | App: `connect_with_tap` → hex and decoded frame log; flags, IIN and source times in the point table; event (SOE) list; simulator flag forcing and offline points | 1.0 |
| 5 | Hostnames; template variation fix | 0.25 |

### P2: field readiness (≈ 4.5 weeks)

| # | Work | Weeks |
|---|---|---:|
| 6 | Unsolicited engine in the outstation (ENABLE/DISABLE per class, confirm and retry, startup null unsolicited) and a master toggle in the app | 1.0 |
| 7 | Time sync LAN and non-LAN in `mt-dnp3`, ported from voltrus-scada's master | 0.5 |
| 8 | ASSIGN_CLASS, g34 deadbands (master write, outstation apply), configurable classes | 0.5 |
| 9 | Serial (on `mt-serial`) with confirmed user data and link retries; UDP | 1.5 |
| 10 | TLS (IEC 62351-3) on `rustls`, master and outstation, cert UI shared with OPC UA | 1.0 |

### P3: grid-grade extras (≈ 5+ weeks)

| # | Work | Weeks |
|---|---|---:|
| 11 | Secure Authentication v5 (IEEE 1815-2012): challenge/response, aggressive mode, session key change, update key (symmetric first; asymmetric update key change later) | 3.0 |
| 12 | File transfer (g70, open/read/close/delete/get info) in master and outstation | 1.0 |
| 13 | Device profile XML import (points and capabilities into the point table) and export from the simulator | 1.0 |
| 14 | g0 device attributes, g43, g13, g110 | 0.5 |
| 15 | SAv6, if it is published and asked for (to confirm status) | – |

Subset level claims on the website ("Level 2 master") only after the conformance checks in
`tests/conformance.rs` cover the level's table, and after the level contents are confirmed against
IEEE 1815-2012.

## 4. Tests to add

- Interop in CI against a second implementation, run as a separate process:
  - OpenDNP3 (Apache-2.0, now archived; to confirm), or
  - stepfunc `dnp3` examples (its licence is non-standard; run as a test peer only, never linked).
- Event-retention test: drop the CONFIRM and check that the events come again.
- Overflow test: 1,100 events with no poll set IIN2.3.
- SAv5 test vectors from the standard (if available) or the DNP Users Group (to confirm).

## 5. Decision for the owner

1. **One DNP3 stack or two?** voltrus-scada's `src/dnp3` (about 5.1k lines, has time sync) and `mt-dnp3`
   have diverged. Proposal: make `mt-dnp3` the one stack and have voltrus-scada depend on it, as the 104
   driver will depend on `mt-iec104`. That costs about 2 weeks extra in voltrus-scada, but fixes every gap
   once.
2. Is SAv5 worth 3 weeks before a customer asks? Proposal: no. Do P1 and P2, and put SA and TLS on the
   website as "on request".
3. Do flags and the frame log go into the Community tier of the DNP3 Explorer (as proposed for 104), or Pro?
