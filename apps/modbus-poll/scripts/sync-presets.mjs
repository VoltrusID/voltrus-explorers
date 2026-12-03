#!/usr/bin/env node
// Regenerates src/presets/presets.generated.json from the device register maps on the landing site
// (voltrus-landing/src/data/registers/devices/<vendor>/<model>.json), which stay the single source of truth.
// The app ships the generated file, so it works offline. Run:  bun run presets:sync [path/to/devices]
// The default path assumes the usual checkout layout: <workspace>/wt/<worktree> or <workspace>/voltrus-explorers next to voltrus-landing.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const REL = "voltrus-landing/src/data/registers/devices";
const candidates = [
  process.argv[2],
  process.env.VOLTRUS_LANDING_DEVICES,
  ...["../../../../..", "../../../../../.."].map((up) => resolve(here, up, REL)),
].filter(Boolean);
const devicesDir = candidates.find((p) => existsSync(p));
if (!devicesDir) {
  console.error(`Device maps not found. Pass the devices directory (…/${REL}) or set VOLTRUS_LANDING_DEVICES.`);
  process.exit(1);
}

/**
 * Which maps ship as presets, how far to trust each, and which registers form the "key values" view.
 * `confidence` is shown to the user next to the preset; never claim more than the source JSON supports.
 */
const PRESETS = [
  {
    path: "deep-sea-electronics/dse7320-mkii.json",
    confidence: "inferred",
    confidenceNote:
      "Inferred, not a confirmed DSE7320 MKII table. DSE says the module's register table is available on request; this map applies the generic GenComm standard (SP-228) and picks rows by the 72xx/73xx family headings. Registers a 7320 MKII does not implement read back as the document's sentinel values.",
    featured: [
      "Oil_Pressure", "Coolant_Temperature", "Fuel_Level", "Engine_Battery_Voltage", "Engine_Speed",
      "Gen_Frequency", "Gen_Voltage_L1_N", "Gen_Voltage_L2_N", "Gen_Voltage_L3_N",
      "Gen_Current_L1", "Gen_Current_L2", "Gen_Current_L3", "Gen_Total_Watts",
      "Gen_Power_Factor_Average", "Mains_Frequency", "Mains_Voltage_L1_N", "Engine_Run_Time", "Number_Of_Starts",
    ],
  },
  {
    path: "solis/inverter-modbus-protocol.json",
    confidence: "documented",
    confidenceNote: "From the Solis RS485_MODBUS protocol document. Not tested against a physical inverter.",
    featured: [
      "Active_Power", "Energy_Today", "Energy_Total", "DC_Voltage_1", "DC_Current_1", "DC_Voltage_2", "DC_Current_2",
      "Grid_Voltage_AB_Or_A", "Grid_Voltage_BC_Or_B", "Grid_Voltage_CA_Or_C", "Phase_Current_A", "Phase_Current_B", "Phase_Current_C",
      "Inverter_Temperature", "Grid_Frequency", "Inverter_Status",
    ],
  },
  {
    path: "schneider-electric/pm5560.json",
    confidence: "documented",
    confidenceNote:
      "From Schneider's public PM556x register list. The list does not state whether its numbers are one-based; this preset assumes one-based (wire address = printed number − 1). Confirm on the meter.",
    featured: [
      "Current_A", "Current_B", "Current_C", "Voltage_AN", "Voltage_BN", "Voltage_CN", "Voltage_AB", "Voltage_BC", "Voltage_CA",
      "Active_Power_Total", "Reactive_Power_Total", "Apparent_Power_Total", "Power_Factor_Total", "Frequency",
      "Active_Energy_Delivered_F", "THD_Current_A",
    ],
  },
];

const KEEP = ["address", "name", "label", "type", "scale", "unit", "access", "area", "words", "note"];
const out = PRESETS.map((cfg) => {
  const d = JSON.parse(readFileSync(join(devicesDir, cfg.path), "utf8"));
  const names = new Set(d.registers.map((r) => r.name));
  for (const f of cfg.featured) if (!names.has(f)) throw new Error(`${cfg.path}: featured register ${f} not in the map`);
  return {
    id: `${d.vendorSlug}/${d.slug}`,
    vendor: d.vendor,
    model: d.model,
    category: d.category,
    protocol: d.protocol,
    summary: d.summary,
    defaults: d.defaults,
    addressing: { printed: d.addressing.printed, note: d.addressing.note },
    wordOrder: d.wordOrder,
    wordOrderNote: d.wordOrderNote,
    source: { title: d.source.title, url: d.source.url, document: d.source.document, fetched: d.source.fetched },
    confidence: cfg.confidence,
    confidenceNote: cfg.confidenceNote,
    featured: cfg.featured,
    registers: d.registers.map((r) => Object.fromEntries(KEEP.filter((k) => r[k] !== undefined).map((k) => [k, r[k]]))),
  };
});

const target = resolve(here, "../src/presets/presets.generated.json");
mkdirSync(dirname(target), { recursive: true });
writeFileSync(target, JSON.stringify(out, null, 1) + "\n");
console.log(`Wrote ${out.length} presets (${out.reduce((n, p) => n + p.registers.length, 0)} registers) to ${target}`);
