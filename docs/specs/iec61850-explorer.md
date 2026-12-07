# IEC 61850 Explorer

Status: draft spec, 2026-12-07. Nothing here is built yet; no code before the owner says go. Related:
`iec104-explorer.md`, `protocol-capture.md` (raw capture and the App Store limits), and the EtherCAT
Explorer's raw-Ethernet handling.

## Summary

- **What:** an Explorer for IEC 61850, the standard used inside substations (and increasingly in solar and
  battery plants and DER) between IEDs and the station level. It has four parts:
  - an **MMS client** that browses and operates an IED;
  - an **SCL file viewer** (ICD/CID/SCD);
  - a **GOOSE/SV sniffer**;
  - an **IED server simulator**.
- **Where it fits:** 104 (`iec104-explorer.md`) is the substation-to-control-centre link. 61850 is what the
  gateway at the substation end speaks to its bay IEDs. In PLN substations, a SlideShare deck and a PLN
  journal say that 61850 sits inside the substation automation system (SAS) and that PLN tests RTUs and
  gateways for 61850 (to confirm).
- **Scope is larger than 104** by an order of magnitude:
  - MMS rides on the full OSI upper stack (ISO transport over TCP, RFC 1006 / ISO 8073, then ISO session,
    presentation and ACSE), with ASN.1 BER;
  - the data model is deep (LD/LN/DO/DA, functional constraints, CDCs);
  - SCL is a large XML schema.

  Build-or-buy is therefore the first decision (section 2).
- **Licensing is the constraint:**
  - libiec61850 (the reference open stack) is **GPL-3.0 or commercial**. That conflicts with the CLA-based
    App Store and closed builds (`CLA.md:8-11`, `docs/specs/protocol-capture.md` section 5) unless a
    commercial licence is bought.
  - The one permissive Rust stack, `iec61850-*` by csp0924, is MIT OR Apache-2.0 and feature-rich, but 3
    months old, single-maintainer, and has no interop testing claimed.
- **Recommendation:** phase 0 is a 2-week interop spike of the csp0924 crates against libiec61850's example
  server/client (run as separate processes, never linked) and against one real IED. Then phases 1–3:
  1. read-only MMS browser + SCL viewer;
  2. reports, control (SBO enhanced) and the server simulator;
  3. GOOSE/SV, direct-download builds only.
- **Effort:** spike 2 weeks; phases 1–3 about **6 + 6 + 4 developer-weeks** if the spike passes, more if
  the stack must be written or heavily forked (section 7).

---

## 1. The standard, as far as the tool must cover it

| Part | Content | Tool scope |
|---|---|---|
| IEC 61850-6 | SCL (System Configuration description Language): SSD, ICD, IID, CID, SCD, SED files | import, view, diff (phase 1) |
| IEC 61850-7-1 / 7-2 | principles; ACSI abstract services: associations, GetServerDirectory / LogicalDeviceDirectory / LogicalNodeDirectory / DataDirectory, GetDataValues / SetDataValues, data sets, reporting (BRCB/URCB), logging, control, GOOSE control blocks (GoCB), SV control blocks, setting groups, files | client phases 1–2 |
| IEC 61850-7-3 | common data classes (SPS, DPS, INS, ENS, MV, CMV, WYE, DEL, SPC, DPC, INC, APC, BSC, ISC …) | renderers per CDC |
| IEC 61850-7-4 | logical node classes (XCBR, XSWI, CSWI, MMXU, MMTR, PTOC, PDIS, LLN0, LPHD …) | names and descriptions in the browser |
| IEC 61850-7-420 | DER logical nodes | browser names (phase 2) |
| IEC 61850-8-1 | mapping to MMS (ISO 9506) over TCP 102, and GOOSE on Ethernet (EtherType 0x88B8) | client, server, GOOSE |
| IEC 61850-9-2 | Sampled Values on Ethernet (EtherType 0x88BA); the UCA "9-2LE" implementation guideline and IEC 61869-9 define the common profiles | SV sniffer (phase 3) |
| IEC 61850-90-5 | routable GOOSE/SV (R-GOOSE/R-SV) over UDP | later, if asked |
| IEC 62351-3 / -4 / -6 | TLS for MMS (port 3782 commonly; to confirm), MMS application security, GOOSE/SV security | TLS in phase 2; -6 decode-only later |
| IEC 61850-10 | conformance testing | test checklist, no certification claim |

Editions:

- Ed.1 (2003–2005), Ed.2 (2009–2011) and Ed.2.1 (amendments around 2020; to confirm per part) differ in
  SCL schema versions and some services. The tool reads all three SCL schema versions, shows which edition
  an IED declares, and does not refuse an Ed.1 IED.

### 1.1 Control models (61850-7-2, `ctlModel`)

| ctlModel | Name | Sequence the client runs |
|---|---|---|
| 0 | status-only | none (refuse to operate) |
| 1 | direct-with-normal-security | Oper |
| 2 | sbo-with-normal-security | read `SBO` → Oper |
| 3 | direct-with-enhanced-security | Oper → wait for CommandTermination (report on `Oper` with `LastApplError` on failure) |
| 4 | sbo-with-enhanced-security | `SBOw` (select with value) → Oper → CommandTermination; Cancel possible; `sboTimeout` applies |

Every control carries `ctlVal`, `origin` (orCat, orIdent), `ctlNum`, `T`, `Test` and `Check` (interlock
check, synchrocheck). The command dialog shows each, and on a negative response shows `AddCause` from
`LastApplError` in words (for example "Blocked-by-interlocking", "Select-failed", "Time-limit-over"). This
mirrors the 104 dialog's accepted/completed/confirmed split.

### 1.2 Reporting

- Buffered (BRCB) and unbuffered (URCB) report control blocks with data sets.
- Settings:
  - trigger options: data change, quality change, data update, integrity, GI;
  - optional fields: sequence number, time stamp, reason, data set, data reference, buffer overflow,
    entry ID, conf rev;
  - `IntgPd`, `BufTm`, `EntryID`, `PurgeBuf`, `ResvTms`, `Owner`.
- The client reserves, enables and disables an RCB, triggers GI, and shows reports as an event list with
  the IED's time stamps and quality (61850 quality: validity good/invalid/reserved/questionable plus detail
  bits, source process/substituted, test, operatorBlocked).
- **Time stamps carry `TimeQuality`**: leap seconds known, clock failure, clock not synchronised, time
  accuracy. The UI shows these; they matter for the same SOE reasons as 104's CP56Time2a.

---

## 2. Stack: build or buy

| Option | Licence | What it covers | Risks | Verdict |
|---|---|---|---|---|
| **`iec61850-*` crates (csp0924/iec61850-rust)**: `-mms`, `-client`, `-server`, `-scl`, `-scl-build`, `-goose`, `-tls`, 0.4.0 (2026-11-01) | MIT OR Apache-2.0 | Per its README: MMS client and server (COTP, session, presentation, ACSE, PDUs), BRCB/URCB, all five control models including SBO enhanced, logging, setting groups, GOOSE publish/subscribe, 9-2LE SV, SCL parser, TLS per 62351-3 on rustls, about 3,800 tests, nine fuzz targets | Created 2026-08-31, 1 maintainer, 4 stars, about 1k downloads per crate. Says "No test laboratory has certified this implementation". Integration tests are loopback only; no stated interop with other stacks or IEDs. Known gaps: no MMS file services, GetNameList follows run-time registries not SCL, no SVCB over MMS, no R-GOOSE/R-SV. Windows/macOS GOOSE/SV "not a supported deployment path" | **candidate; decide after the phase 0 spike.** Permissive, so it can be vendored and forked if the maintainer stops |
| **libiec61850** (MZ Automation, C, since 2013; GitHub 1.2k stars) | **GPL-3.0 or commercial** | The de facto open stack: MMS client/server, GOOSE, SV, reporting, control, files, TLS; widely used in tools and products | Under GPL it would force the whole app to GPL-only terms, losing the App Store and closed builds that the CLA exists for. Commercial licence price and terms: to confirm with MZ Automation. FFI adds `unsafe` in a binding crate (the workspace denies `unsafe_code`; the binding would need an exception) | **fallback** if the spike fails, with a commercial licence. Always useful as the **interop peer in CI** (run its example programs as separate processes) |
| `iec61850` (mzaniolo) 0.1.0 | MIT | Early, one release (2025-11) | Too early | no |
| Commercial SDKs (for example Triangle MicroWorks, SystemCORP) | proprietary | Mature, certified stacks | Cost (to confirm); usually C/C++/.NET; licence terms for redistribution in an app | only if the owner wants a certified stack |
| **Own stack** | ours | Everything, house style | The OSI upper layers plus ASN.1 BER plus the MMS subset plus ACSI semantics is roughly 4–6× the 104 work before any UI. Without a reference to test against it would be slow to make interoperable | no, unless both options above fail |

**Phase 0 spike (2 weeks).** Pass criteria, all measured and written down:

1. Browse, read and write against the libiec61850 `server_example_*` programs, and against at least one
   real IED (vendor and model to be chosen; access to confirm).
2. BRCB with GI, buffer overflow and resynchronisation by EntryID.
3. SBO enhanced: select, operate, CommandTermination, and a refused select (interlock) with
   `LastApplError`.
4. Load three real SCD files (public samples; licences checked) without error.
5. GOOSE decode of public pcaps.
6. Code read of the crates: no `unsafe` outside platform glue, panics on malformed input (fuzz 1 hour per
   target), API stable enough to wrap in `crates/mt-iec61850`.

If 1–3 pass, use the crates, wrapped in `crates/mt-iec61850` as `mt-opcua` wraps async-opcua
(`crates/mt-opcua/Cargo.toml:14`). If they fail, decide between fixing upstream (permissive fork) and
buying a libiec61850 commercial licence.

---

## 3. Features

### 3.1 MMS client (phase 1 read-only, phase 2 full)

- **Connect:** host, port 102, ISO addressing parameters (AP-title, AE-qualifier, P/S/T selectors), with
  defaults that work for most IEDs. Authentication: none or password (ACSE). TLS comes in phase 2.
- **Browse** the model as a tree: server → logical devices → logical nodes (with 7-4 descriptions) → data
  objects (with CDC) → data attributes (with functional constraint ST/MX/CO/CF/SP/DC/EX …).
  - Lazy loading.
  - Filter by FC.
  - "Show as SCL": rebuild an IID-like XML of what the IED reports.
- **Read / poll:** pick attributes into a watch list, poll at an interval, and show quality and time
  quality.
- **Write:** CF/SP/DC attributes, with confirm. Pro.
- **Data sets:** list, read, create and delete dynamic data sets (where the IED allows).
- **Reports:** RCB list, configure and enable, live report view, SOE list sorted by IED time.
- **Control:** a dialog per controllable DO (SPC/DPC/INC/APC/BSC). It reads `ctlModel` and `sboTimeout` and
  runs the right sequence (1.1), with `Check` flags and `origin`. Pro.
- **Setting groups:** read active group, select active group (with confirm). Phase 2.
- **Files:** directory and get (disturbance records, COMTRADE). This needs MMS file services, which the
  candidate crates lack; phase 2 adds them upstream or in our wrapper.
- **Log:** every MMS PDU decoded (confirmed request/response, information report, error with class and
  code), like the 104 frame log.

### 3.2 SCL import and viewer (phase 1, Community)

- Open ICD/IID/CID/SCD/SSD.
- **IED view:**
  - data model tree;
  - data sets;
  - RCBs;
  - GoCBs and SVCBs with their communication addressing (MAC, APPID, VLAN, priority);
  - inputs (`ExtRef`, the GOOSE subscriptions).
- **Substation view (SSD/SCD):** voltage levels, bays and equipment, linked to LNs.
- **Communication view:** subnetworks and IP and MAC addresses.
- **Validate** against the XSD of the declared edition, plus semantic checks: dangling references,
  duplicate APPIDs or MACs, data sets with missing members.
- **Diff** two SCL files (CID vs SCD, before and after a change). This is an everyday chore for
  substation engineers and a good free hook.
- **Use the file to drive the client:**
  - offline browsing;
  - "compare the IED to its CID" (model mismatch, ConfRev);
  - load a CID into the simulator (3.4).

### 3.3 GOOSE / SV sniffer (phase 3, direct download only)

- GOOSE: list publishers seen on the interface (source MAC, APPID, gocbRef, datSet, goID, stNum, sqNum,
  timeAllowedtoLive, test, ndsCom, confRev, simulation bit) and decode allData.
  - Map them onto the SCD when loaded (names instead of positions).
  - Flag anomalies: stNum jumps, sqNum resets, TTL expiry (a missed retransmission), confRev mismatch to SCD,
    and the test or simulation flag set.
- SV: streams per svID with sample rate, smpCnt continuity, lost samples, quality and smpSynch. Phasor
  view (RMS and angle by DFT) for 9-2LE 80 samples/cycle streams.
- GOOSE **publish** (send a test message, for example to trip-test a subscriber): Pro, behind an explicit
  "this can operate protection" confirmation, simulation bit on by default.
- **Raw Ethernet is the platform limit**, exactly as for EtherCAT (`apps/ethercat-explorer/src-tauri/entitlements.plist`,
  `README.md:153-156`):
  - macOS: `/dev/bpf*` is not available in the App Sandbox. Phase 3 is **direct-download only**. It
    reuses the EtherCAT Explorer's one-time BPF grant (`apps/ethercat-explorer/src-tauri/src/core.rs:244-246`).
  - Linux: `CAP_NET_RAW`.
  - Windows: Npcap, installed by the user; licence and GPL §7 notes as in `protocol-capture.md` section 6.3.
  - The App Store build offers **pcap import** of GOOSE/SV instead of live capture; it works inside the
    sandbox, as in `protocol-capture.md` phase 2.
- The SV stream is up to about 4,000 frames/s per stream at 50 Hz × 80 samples. Decoding happens off the UI
  thread with drop counters (the same requirement as `protocol-capture.md` phase 3).

### 3.4 IED server simulator (phase 2)

- Serve an IED from a CID/ICD file (or a built-in template): data model, data sets, RCBs (buffered and
  unbuffered), controls with all control models (configurable `sboTimeout`, interlock refusal, operating
  time), setting groups, and values that move (simulation profiles as in `crates/mt-dnp3/src/simulation.rs`).
- Built-in templates: a feeder protection IED (XCBR, CSWI, PTOC, MMXU), a transformer bay, a PV inverter
  plant controller (7-420 LNs).
- Optional GOOSE publishing from the simulator in direct-download builds.
- **Gateway demo (phase 3):** the simulator exposes the same points as a 104 outstation through
  `mt-iec104`, as a substation gateway would. It shows the 61850 → CA/IOA mapping the grid course describes
  (lesson 03, `deck.json:2408`).

---

## 4. Community vs Pro

| Capability | Community (free) | Pro |
|---|---|---|
| SCL viewer, validation, diff | yes (the free hook) | yes |
| MMS connect, browse, read of one IED | yes | yes |
| Watch list | 10 attributes (*proposal*) | unlimited, trends, CSV |
| Reports | view one RCB (*proposal*) | all, SOE export |
| Writes, controls, setting groups, files | – | yes |
| Server simulator | – | yes |
| GOOSE/SV pcap import | 50 MB (as decided for capture) | any size |
| GOOSE/SV live sniff (direct build) | – | yes |
| GOOSE publish | – | yes |

---

## 5. Tests

- Phase 0 spike results committed as a report in `docs/specs/iec61850-explorer/spike-<date>.md`.
- CI interop: libiec61850 example server and client as processes (GPL programs used as test peers, never
  linked or shipped).
- SCL: the public sample files (licences checked), plus round-trip and diff tests.
- GOOSE/SV: decoders fuzzed; golden pcaps.
- Conformance: 61850-10 test areas as a checklist (no certification claim).

---

## 6. Platforms

| Feature | App Store (sandbox) | Direct download |
|---|---|---|
| MMS client and server (TCP) | yes | yes |
| SCL | yes (user-selected files) | yes |
| GOOSE/SV pcap import | yes | yes |
| GOOSE/SV live and publish | **no** | yes (BPF grant / CAP_NET_RAW / Npcap) |

---

## 7. Phases and effort

| Phase | Content | Weeks |
|---|---|---:|
| 0 | Spike (section 2) and decision | 2 |
| 1 | `mt-iec61850` wrapper; Tauri app: connect, browse, read, watch list, PDU log; SCL viewer, validation, diff; Community/Pro gating | 6 |
| 2 | Reports and SOE, data sets, controls (all models), writes, setting groups, server simulator from CID, TLS (62351-3), MMS files (adding file services to the stack) | 6 |
| 3 | GOOSE/SV live sniff (direct build), pcap import (App Store), GOOSE publish, gateway demo with 104 | 4 |
| **Total** | if the spike passes | **≈ 18** |

If the spike fails and a commercial libiec61850 is bought instead, add about 2 weeks for the binding crate
and the `unsafe` exception. Writing an own MMS stack is not costed; it is not recommended.

Tools integration (a 61850 protocol in `vt-engine`) follows after phase 2, about 2 weeks, like 104.

voltrus-scada (`docs/specs/iec104-driver.md` in that repo) may later use the same wrapper for a 61850
client driver (reports into the tag model), so the wrapper's API is shaped for both.

---

## 8. Open questions

1. **Licence path:** permissive crates (after the spike) or a commercial libiec61850 licence? The owner
   decides on the spike report.
2. **A real IED for testing:** who can lend one, or remote access to one? Without it, phase 2 interop is
   only proven against libiec61850.
3. **SCL sample files** for tests: public ones with clear licences; a partner's anonymised SCD with
   permission?
4. Is the SCL viewer worth a **web version** (WASM, nothing uploaded), as `protocol-capture.md` plans for
   pcaps? It would be a good free entry point.
5. PLN's use of 61850 (station bus only, or process bus too; editions) is **to confirm**.
