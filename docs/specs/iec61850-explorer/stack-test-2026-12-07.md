# IEC 61850 stack test and decision (2026-12-07)

Phase 0 of `docs/specs/iec61850-explorer.md` (branch `spec/grid-protocols`): can the permissive
`iec61850-*` Rust crates carry the IEC 61850 Explorer, or is a commercial libiec61850 licence needed?
No Explorer code is written here.

## Decision (proposal, for the owner)

**Use the `iec61850-*` crates (0.4.0, MIT OR Apache-2.0) for phase 1, wrapped in `crates/mt-iec61850`. Do not buy a
libiec61850 licence now.** Everything phase 1 needs from MMS worked against libiec61850 on the first run. The open
risks are real but testable before phase 2, and the licence allows forking if the single maintainer stops.

Conditions before phase 2:

1. **A real IED.** Nothing here was tested against vendor hardware. Borrow one, or get remote access, before
   committing to reports and controls in phase 2. If it fails there and upstream cannot fix it, revisit the
   commercial libiec61850 option. Its price is to confirm with MZ Automation.
2. **SCL leniency.** The parser is strict: a file that breaks a schema rule is refused. A viewer must show such files
   anyway, with the problems listed, because real SCD files carry errors. Either contribute a lenient mode upstream
   or keep a tolerant first pass in `mt-iec61850`.
3. **Fuzzing.** Run the crates' fuzz targets (the README lists nine) for an hour each, and our own fuzzing on the
   wrapper, before shipping.
4. **GOOSE/SV.** Untested here (below). Test before phase 3.

## What was run

- **Client:** `stack-test/main.rs` (Cargo manifest beside it). `iec61850-client`, `-mms`, `-model` and `-scl` 0.4.0,
  Rust 1.100, Linux.
- **Peer:** libiec61850 at commit `6e265c5` (GitHub, 2026-10-21), built with CMake. Its example programs ran on
  unprivileged ports as separate processes, never linked:
  - `server_example_basic_io` (model `simpleIO`, logical device `GenericIO`, data sets, URCBs and BRCBs);
  - `server_example_control` (one object per control model, check handlers).
- **SCL corpus:** every `.cid`, `.icd`, `.scd` and `.iid` in the libiec61850 repository, 46 files.
- **Raw output:** `stack-test/run-2026-12-07.txt`.

The first run showed 0 reports. The test registered its report handler without the RptID the CID configures
(`Events1`, `Events2`). With the RptID given, as the crate's own example does, the reports arrived. That was the
test's mistake, not the crate's.

## Results against the spec's pass criteria

| # | Criterion | Result |
|---|---|---|
| 1 | Browse, read, write against libiec61850 | **Pass.** GetServerDirectory, logical device and logical node directories (URCB, BRCB and DataSet lists match the CID), read of a float (MX), quality, UtcTime, write of a DC string. |
| 1 | …and against a real IED | **Not done:** no IED available. |
| 2 | BRCB with GI, overflow and EntryID resync | **Partly.** URCB and BRCB: reserve/enable, GI and integrity reports arrive (3 reports in 2.5 s each, the first with reason GI, 4 values). Not tested: buffer overflow, and EntryID resync after a reconnect (the run did not request EntryID in OptFlds). |
| 3 | SBO enhanced: select, operate, termination, refused select with LastApplError | **Pass.** All four control models (direct and SBO, normal and enhanced security) operate and the status follows. A select on an object with no handler is refused (add cause *Unknown*, no LastApplError). An operate without a select is refused with LastApplError *ObjectNotSelected*. |
| 4 | Real SCD files load | **42 of 46 load.** Of the 4 that do not, 2 are deliberately broken test files (`sampleModel_errors.icd`). The other 2 break schema rules: a `SampledValueControl` without `smpRate`, and a duplicate `DOType id="SPS"`. Each refusal names the line, column, element path and attribute. Strict is correct; for a viewer, see condition 2. |
| 5 | GOOSE decode of public captures | **Not done.** No captures to hand. Publishing needs raw sockets (`CAP_NET_RAW`, root on this machine). |
| 6 | Code read: `unsafe`, panics, API | See below. |

### Code read (6)

| Crate | Lines (src) | `unsafe` outside tests | `unwrap` / `expect` / `panic!` / `unreachable!` outside tests |
|---|---:|---:|---:|
| iec61850-asn1 | 302 | 0 (`unsafe_code` lint set) | 0 |
| iec61850-mms | 35,694 | 0 | 17 |
| iec61850-client | 11,441 | 0 | 0 |
| iec61850-model | 9,629 | 0 (`unsafe_code` lint set) | 4 |
| iec61850-scl | 12,191 | 0 | 14 |
| iec61850-hal | 2,032 | 17, all in the Linux raw-Ethernet socket code (GOOSE/SV), not on the MMS path | 3 |

The counts come from a text scan: in-file `#[cfg(test)]` modules and comments are left out, and the panic sites were
not each read. The 31 panic sites on the MMS/SCL path should be read before shipping. `rust-version` is 1.88. The
async API (tokio) fits `mt-*` crates, as `mt-opcua` wraps async-opcua.

## Not tested, and why

- A real IED: none available (condition 1).
- GOOSE/SV, and the Rust server (`iec61850-server`) against libiec61850's client: phase 2 and 3 subjects. The second
  is a quick test to add when phase 2 starts.
- TLS (IEC 62351-3) and MMS file services. The candidate crates do not implement file services (their README says
  so); the spec puts them in phase 2.
- Fuzzing (condition 3).

## Licence consequence

The crates are MIT OR Apache-2.0, which works with both the GPL-3.0 build and the CLA-based App Store build
(`CLA.md`). libiec61850 stays a test peer only: its GPL-3.0 example programs ran as separate processes here and
would do the same in CI, never linked or shipped.
