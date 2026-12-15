# Golden files

Each `<fixture>.expected.json` is what Voltrus Commissioning's drawing import (v0.9.0,
`src/shared/drawings/`) reads from `../fixtures/<fixture>`. `tests/golden.rs` checks that
`mt-drawings` reads every fixture the same way, field by field, so the Commissioning I/O list import
and Voltrus Tools agree on every file.

Regenerate after a change to either parser, from a Commissioning checkout:

```bash
bun tests/golden/generate.ts <commissioning>/src/shared tests/golden tests/fixtures/*.{qet,csv,xlsx,aml,json,xls,sdf,txt,dxf}
```

The fixtures are the hardware lab's I/O, written in the layouts of real EPLAN, AutoCAD Electrical
and AutomationML exports, plus EPLAN's `ARAPCExample.aml` (AutomationML e.V., MIT, see
`eplan-arapc-example.LICENSE.txt`). The QElectroTech project embeds symbols from the QElectroTech
element collection (CC-BY 3.0).

Real exports found online that carry no licence are not committed. To check them too, put each
file and its `.expected.json` (from the same script) in one folder and run
`MT_DRAWINGS_REAL_SAMPLES=<folder> cargo test -p mt-drawings`. Autodesk's WDDEMO drawings:
`MT_DRAWINGS_DWG_SAMPLES=<folder with DEMO01.DWG…DEMO09.DWG>` (54 points, 35 with their device, the
same as Commissioning).
