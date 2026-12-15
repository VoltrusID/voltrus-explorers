# Drawing I/O lists and PLC drift

Since 1.6.0 Voltrus Tools reads the PLC I/O list out of electrical drawings and compares it with
what the PLC has. The problem it answers: during commissioning the drawings' I/O list and the PLC
tags drift apart (a signal moved to another input on site, a tag renamed in the PLC program, a lamp
added to the drawing and never to the PLC), and nobody sees it until a loop check fails.

It is a reader and a comparison, not a CAD editor: nothing is written back to the drawing.

## Design

| Question | Decision |
| --- | --- |
| Where in Tools | A sheet: **⌘K / Ctrl+K → "Open drawing I/O list…"**, or drop a `.qet`, `.aml`, `.sdf`, `.dwg` or `.dxf` file on the window. Two tabs: **Points** and **Compare with PLC**. "Show drawing I/O list" in the palette opens the last one again. |
| What it shows | One row per drawn PLC point: tag, I/O type, address, description, panel (the `+` location only), sheet/page/folio, device and PLC card terminal (`S1 → -A1:I0.0`). Spare and unwired channels are counted, not listed. |
| What it compares with | A saved connection's tags: its running session's points (with live values), else its saved S7, EtherNet/IP or one-value Modbus tags (no connection needed). Or a **PLC tag table file**: a Siemens PLC tag table (XML, XLSX or CSV export) or any list the sheet reads. |
| How rows match | By address first, compared the way engineers write them (`%I0.0` = `I0.0` = `%IX0.0`, German `E0.0` = `I0.0`, `PIW64` = `IW64`, Modbus `40101` = `400101`), then by name (case, blanks, `-`, `_` and `.` ignored). |
| What it reports | **Same**; **Name differs** (same address, another name); **Address differs** (same name, another address); **Type differs** (digital on one side, analog on the other); **Only in drawing**; **Only in PLC** (a PLC tag on an I/O address no drawn point has; tags on memory or data blocks are counted and left out); **Check by hand** (an address on several PLC tags). |
| Acting on it | **Add N missing to <connection>** puts the points only the drawing has on the compared S7 client (a tag per point: Bool for a bit, Int for a word, Real for an analog double word), Modbus client (a one-value block per Modbus reference) or EtherNet/IP client (a tag per Logix tag path). Nothing is removed or renamed. CSV of the points or of the comparison. |
| Command line | `voltrus drawings read <files>` and `voltrus drawings drift <files> --plc <tag table>` (exit code 4 when they differ, for scripts and CI). See [cli.md](cli.md). |
| No new product | It is a Tools feature (and Voltrus Commissioning's import already uses the same mapping), not a separate app. |

### Free and Pro

Following the existing gating (`vt_store::Feature`): what reads a file is free (as the OPC UA
inventory viewer and `voltrus opcua inventory` are), what compares or goes beyond is Pro.

| | Community | Pro (trial, fallback licence, old unlock included) |
| --- | --- | --- |
| Open a drawing, its point list, its CSV | yes | yes |
| `voltrus drawings read` | yes (free in every licence, like `voltrus opcua inventory`) | yes |
| Add drawn points to a connection | yes (the protocol's own tier applies when it connects: S7 and EtherNet/IP are Pro, Modbus is free) | yes |
| Compare with a connection or a tag table, its CSV | no: the upsell (`Upsell::DrawingDrift`) | yes (`Feature::DrawingDrift`, a local feature) |
| `voltrus drawings drift` | no | yes (the CLI is Pro) |

The owner may move the line (for example make "Only in drawing" counts free as a taste); the
feature is one `Feature` variant, so it is a one-line change in `vt-store`.

### One reader for Tools and Commissioning

Voltrus Commissioning (v0.8.0–0.9.0) imports drawings into its I/O list with a TypeScript parser in
the browser. Tools is native Rust, so the parser is ported to Rust in the shared crate
[`crates/mt-drawings`](../../../crates/mt-drawings) (also usable by Voltrus PLC and the other Rust
apps), rule for rule. To keep the two from drifting themselves, `mt-drawings/tests/golden` holds
what Commissioning's parser reads from every fixture, written by that parser
(`tests/golden/generate.ts`), and the Rust tests compare field by field (tag, type, address,
description, range, unit, panel, how the type was found, sheet, device, warnings, spares). The same
check passed on 14 real exports found online (EPLAN SDF and AutomationML, AutoCAD Electrical XLS,
AR APC files) and on Autodesk's WDDEMO drawings (54 points, 35 with their field device, as in
Commissioning). Change a rule in one parser, regenerate the golden files, and the other one's tests
say what to port.

What Tools adds over Commissioning's reader: Siemens PLC tag tables as XML, the comparison with a
PLC, adding points to connections, and the CLI.

## Formats

| Source | Files | Notes |
| --- | --- | --- |
| EPLAN Electric P8: PLC data export, assignment list | `.csv`, `.txt` (`;`, `,` or tab; UTF-8, UTF-16 or Windows-1252), `.sdf` (headerless STEP 7 symbol table), `.aml` (AutomationML AR APC) | English and German property names; EPLAN's `(automatic)`, `(identifying)` qualifiers ignored. EPLAN project files (`.elk`, `.edb`, `.zw1` …) can't be read outside EPLAN: the sheet says which export to run |
| AutoCAD Electrical | PLC I/O Utility spreadsheet and the "PLC I/O Address and Descriptions" report (`.csv`, `.xlsx`, `.xls`); the drawings themselves (`.dwg` R13 to 2018 format, which current AutoCAD still saves; `.dxf` ASCII or binary; several sheets at once) | The field device of a point is found the way AutoCAD Electrical copies it (description lines or the device tag), across all sheets opened together; wires are not traced |
| QElectroTech | `.qet` | Follows the conductors from each PLC card pin through junctions and terminals to the device |
| AutomationML | `.aml` | AR APC tag tables (ExternalInterfaces linked to channels) and Tag-role InternalElements |
| Siemens PLC tag table (XML/CSV export) | `.xml`, `.xlsx`, `.csv` | Name, logical address, data type, comment (English preferred) |
| OpenECraft | `plc_points` `.json`, `plc_table` `.csv` | |

The field mapping (which column is the tag, how the panel is found, spares) is documented with
Commissioning's import and is the same here.

## Code

- `crates/mt-drawings`: the readers (`table.rs`, `tags.rs`, `qet.rs`, `cad.rs`, `dxf.rs`,
  `sheet.rs`), shared rules (`rules.rs`), the comparison (`drift.rs`). DWG and binary DXF through
  [acadrust](https://crates.io/crates/acadrust) (MPL-2.0, pure Rust, `dwg` feature).
- `vt-app-core/src/drawings.rs`: a connection's tags, adding points to S7/Modbus/EtherNet/IP.
- `vt-app/src/model/drawings.rs`, `views/drawings.rs`: the sheet; `--demo drawings-points`,
  `drawings-compare` (live S7 simulator), `drawings-community`.
- `vt-cli`: `voltrus drawings read|drift`.
- Tests: `mt-drawings` unit and golden tests, `vt-app-core` adding points, the UI test
  `the_drawing_sheet_lists_points_compares_and_adds`, `vt-cli` `drawings_read_and_drift`,
  `vt-store` `the_drawing_drift_is_a_local_pro_feature`.

## Not done

- No `.qet` export or any write-back to a drawing (planned as the next step of the backlog).
- No wire tracing in DWG/DXF (as in Commissioning).
- Voltrus PLC's tag tables (`.s7tags`) don't import drawings yet; the crate is ready for it.
