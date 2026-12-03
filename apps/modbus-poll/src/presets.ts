import type { ReadBlock, ValueMeta } from "./types";
import { typeStep } from "./helpers";
import generated from "./presets/presets.generated.json";

/** One register of a device map, as the landing site publishes it (see scripts/sync-presets.mjs). */
export interface PresetRegister {
  address: number;
  name: string;
  label?: string;
  type: string;
  scale?: number;
  unit?: string;
  access?: string;
  area?: string;
  words?: number;
  note?: string;
}

export interface DevicePreset {
  /** `<vendorSlug>/<modelSlug>`, the landing file's path. */
  id: string;
  vendor: string;
  model: string;
  category: string;
  protocol: string;
  summary: string;
  defaults?: string;
  /** How the vendor's printed register numbers relate to wire addresses. */
  addressing: { printed: string; note?: string };
  wordOrder: string;
  wordOrderNote?: string;
  source: { title: string; url?: string; document?: string; fetched?: string };
  /** `inferred` maps must never be shown as a verified table. */
  confidence: "inferred" | "documented";
  confidenceNote: string;
  /** Register names of the short "key values" view. */
  featured: string[];
  registers: PresetRegister[];
}

export const PRESETS = generated as unknown as DevicePreset[];
export const findPreset = (id: string) => PRESETS.find((p) => p.id === id);

/** Register types the poller can read; everything else (strings, 64-bit, bit fields) is left out and reported. */
const POLLABLE = new Set(["uint16", "int16", "uint32", "int32", "float32", "float64"]);
/** Bit fields are one raw register; they are polled as uint16 (the raw word is the value). */
const asPollable = (type: string) => (type === "bitfield16" ? "uint16" : type);

export interface WireRegister {
  address: number;
  area: "holding" | "input";
  type: string;
  reg: PresetRegister;
}

export interface SkippedRegister {
  name: string;
  reason: string;
}

/**
 * The wire address and table of a register, or why it can not be polled. The vendor's printed numbers are
 * zero-based (used as is), one-based (minus 1) or Modicon (30001/40001 prefix, minus the table base).
 * A map without an `area` is read from the holding table (function 03).
 */
export function wireRegister(preset: DevicePreset, reg: PresetRegister): WireRegister | string {
  const type = asPollable(reg.type);
  if (!POLLABLE.has(type)) return `${reg.type} is not a pollable register type`;
  let address = reg.address;
  let area: string = reg.area ?? "holding";
  if (area !== "holding" && area !== "input") return `${area} area is not supported`;
  switch (preset.addressing.printed) {
    case "zero-based": break;
    case "one-based": address -= 1; break;
    case "modicon":
      if (address >= 40001 && address <= 49999) { address -= 40001; area = reg.area ?? "holding"; }
      else if (address >= 30001 && address <= 39999) { address -= 30001; area = reg.area ?? "input"; }
      else return `Modicon address ${reg.address} is outside 30001-39999 and 40001-49999`;
      break;
    default: return `unknown addressing '${preset.addressing.printed}'`;
  }
  if (address < 0 || address + typeStep(type) - 1 > 65535) return `address ${address} is outside 0-65535`;
  return { address, area: area as WireRegister["area"], type, reg };
}

export interface PresetLoad {
  blocks: ReadBlock[];
  /** Word order to poll with, or null when the map does not state one (keep the user's setting). */
  endianness: "big" | "little" | null;
  skipped: SkippedRegister[];
}

/** Wire registers of a preset, sorted by table then address, with duplicate names made unique. */
export function presetRegisters(preset: DevicePreset, featuredOnly: boolean): { regs: WireRegister[]; skipped: SkippedRegister[] } {
  const wanted = featuredOnly ? new Set(preset.featured) : null;
  const regs: WireRegister[] = [];
  const skipped: SkippedRegister[] = [];
  for (const reg of preset.registers) {
    if (wanted && !wanted.has(reg.name)) continue;
    const wire = wireRegister(preset, reg);
    if (typeof wire === "string") skipped.push({ name: reg.name, reason: wire });
    else regs.push(wire);
  }
  regs.sort((a, b) => (a.area === b.area ? a.address - b.address : a.area < b.area ? -1 : 1));
  const seen = new Map<string, number>();
  for (const w of regs) {
    const n = (seen.get(w.reg.name) ?? 0) + 1;
    seen.set(w.reg.name, n);
    if (n > 1) w.reg = { ...w.reg, name: `${w.reg.name}_${w.area}_${w.address}` };
  }
  return { regs, skipped };
}

/**
 * Read blocks for a preset: neighbouring registers of the same table and type share one block, and each block
 * carries the per-value name, unit and scale (`meta`) so the table shows named, scaled values.
 */
export function presetToBlocks(preset: DevicePreset, opts: { featuredOnly?: boolean } = {}): PresetLoad {
  const { regs, skipped } = presetRegisters(preset, opts.featuredOnly ?? false);
  const blocks: ReadBlock[] = [];
  for (const w of regs) {
    const meta: ValueMeta = { name: w.reg.name, ...(w.reg.unit ? { unit: w.reg.unit } : {}), ...(w.reg.scale !== undefined && w.reg.scale !== 1 ? { scale: w.reg.scale } : {}) };
    const last = blocks[blocks.length - 1];
    const step = last ? typeStep(last.type) : 0;
    if (last && last.preset === preset.id && last.area === w.area && last.type === w.type && w.address === last.address + last.quantity * step) {
      last.quantity += 1;
      last.meta!.push(meta);
    } else {
      blocks.push({ name: `${preset.model} ${w.area} ${w.address}`, address: w.address, quantity: 1, type: w.type, area: w.area, preset: preset.id, meta: [meta] });
    }
  }
  const endianness = preset.wordOrder === "big" || preset.wordOrder === "little" ? preset.wordOrder : null;
  return { blocks, endianness, skipped };
}

/** Digits worth showing for a value stored in steps of `scale` (0.01 -> 2). */
export function scaleDecimals(scale: number, type: string): number {
  if (scale >= 1) return type === "float32" || type === "float64" ? 3 : 0;
  return Math.min(6, Math.max(0, Math.ceil(-Math.log10(scale) - 1e-9)));
}

/** A polled raw number as engineering units: scaled, rounded to the scale's precision, with its unit. */
export function formatScaled(raw: number, type: string, meta: ValueMeta): string {
  const scale = meta.scale ?? 1;
  const text = (raw * scale).toFixed(scaleDecimals(scale, type));
  return meta.unit ? `${text} ${meta.unit}` : text;
}

// ── Simulated device ──

/** How one simulated value behaves, in engineering units (after scaling). */
export interface SimSpec {
  value: number;
  /** Random-walk step per tick; 0 holds the value. */
  drift?: number;
  min?: number;
  max?: number;
  /** Units added per second (energy counters, run hours). */
  rate?: number;
}

/**
 * Starting values for the simulated devices. These are made-up but plausible numbers: the register map says where a
 * value lives and how it is scaled, never what it reads. Registers without an entry are not simulated.
 */
export const SIM_SPECS: Record<string, Record<string, SimSpec>> = {
  "deep-sea-electronics/dse7320-mkii": {
    Oil_Pressure: { value: 420, drift: 4, min: 350, max: 480 },
    Coolant_Temperature: { value: 82, drift: 0.4, min: 70, max: 95 },
    Fuel_Level: { value: 76, drift: 0, rate: -0.002, min: 0, max: 100 },
    Engine_Battery_Voltage: { value: 27.6, drift: 0.05, min: 26.5, max: 28.2 },
    Engine_Speed: { value: 1500, drift: 3, min: 1488, max: 1512 },
    Gen_Frequency: { value: 50.0, drift: 0.05, min: 49.7, max: 50.3 },
    Gen_Voltage_L1_N: { value: 230.4, drift: 0.4, min: 226, max: 234 },
    Gen_Voltage_L2_N: { value: 231.1, drift: 0.4, min: 226, max: 234 },
    Gen_Voltage_L3_N: { value: 229.8, drift: 0.4, min: 226, max: 234 },
    Gen_Current_L1: { value: 118.4, drift: 1.5, min: 90, max: 150 },
    Gen_Current_L2: { value: 121.0, drift: 1.5, min: 90, max: 150 },
    Gen_Current_L3: { value: 116.7, drift: 1.5, min: 90, max: 150 },
    Gen_Total_Watts: { value: 81500, drift: 600, min: 60000, max: 100000 },
    Gen_Power_Factor_Average: { value: 0.86, drift: 0.005, min: 0.8, max: 0.95 },
    Mains_Frequency: { value: 0, drift: 0 },
    Mains_Voltage_L1_N: { value: 0, drift: 0 },
    Engine_Run_Time: { value: 3 * 3600 + 1260, rate: 1 },
    Number_Of_Starts: { value: 412 },
  },
  "schneider-electric/pm5560": {
    Current_A: { value: 142.5, drift: 1, min: 100, max: 190 },
    Current_B: { value: 138.7, drift: 1, min: 100, max: 190 },
    Current_C: { value: 145.3, drift: 1, min: 100, max: 190 },
    Voltage_AN: { value: 230.2, drift: 0.3, min: 225, max: 236 },
    Voltage_BN: { value: 229.8, drift: 0.3, min: 225, max: 236 },
    Voltage_CN: { value: 230.5, drift: 0.3, min: 225, max: 236 },
    Voltage_AB: { value: 398.6, drift: 0.5, min: 390, max: 408 },
    Voltage_BC: { value: 398.1, drift: 0.5, min: 390, max: 408 },
    Voltage_CA: { value: 398.9, drift: 0.5, min: 390, max: 408 },
    Active_Power_Total: { value: 95.2, drift: 0.6, min: 60, max: 120 },
    Reactive_Power_Total: { value: 12.4, drift: 0.3, min: 5, max: 25 },
    Apparent_Power_Total: { value: 96.0, drift: 0.6, min: 60, max: 120 },
    Power_Factor_Total: { value: 0.96, drift: 0.003, min: 0.9, max: 0.99 },
    Frequency: { value: 50.0, drift: 0.01, min: 49.8, max: 50.2 },
    Active_Energy_Delivered_F: { value: 1587329, rate: 95.2 / 3600 },
    THD_Current_A: { value: 6.2, drift: 0.15, min: 3, max: 9 },
  },
  "solis/inverter-modbus-protocol": {
    Active_Power: { value: 56500, drift: 400, min: 40000, max: 60000 },
    Energy_Today: { value: 185.4, rate: 56.5 / 3600 },
    Energy_Total: { value: 452380, rate: 56.5 / 3600 },
    DC_Voltage_1: { value: 580.2, drift: 1.5, min: 540, max: 620 },
    DC_Current_1: { value: 52.1, drift: 0.6, min: 40, max: 62 },
    DC_Voltage_2: { value: 575.6, drift: 1.5, min: 540, max: 620 },
    DC_Current_2: { value: 49.3, drift: 0.6, min: 40, max: 62 },
    Grid_Voltage_AB_Or_A: { value: 230.5, drift: 0.3, min: 225, max: 236 },
    Grid_Voltage_BC_Or_B: { value: 229.8, drift: 0.3, min: 225, max: 236 },
    Grid_Voltage_CA_Or_C: { value: 230.2, drift: 0.3, min: 225, max: 236 },
    Phase_Current_A: { value: 81.2, drift: 0.8, min: 60, max: 95 },
    Phase_Current_B: { value: 79.9, drift: 0.8, min: 60, max: 95 },
    Phase_Current_C: { value: 80.6, drift: 0.8, min: 60, max: 95 },
    Inverter_Temperature: { value: 45.2, drift: 0.2, min: 30, max: 65 },
    Grid_Frequency: { value: 50.01, drift: 0.01, min: 49.8, max: 50.2 },
  },
};

export interface SimItem {
  wire: WireRegister;
  spec: SimSpec;
  /** Current value in engineering units. */
  value: number;
}

export interface PresetSim {
  preset: DevicePreset;
  items: SimItem[];
  /** Registers the preset's sim left out and why (no spec, unreadable type, address clash). */
  notes: string[];
  /** One past the highest register word the simulation writes: the slave needs at least this many registers. */
  registerCount: number;
  rngState: number;
}

/** Small deterministic generator, so a recording and a test see the same walk. */
export function nextRandom(state: number): [number, number] {
  let t = (state + 0x6d2b79f5) >>> 0;
  const next = t;
  t = Math.imul(t ^ (t >>> 15), t | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return [((t ^ (t >>> 14)) >>> 0) / 4294967296, next];
}

/**
 * The simulated device of a preset. Only read-only registers with a curated starting value are simulated, and only
 * one register per address: the slave has a single register file, so a map that reuses an address for a
 * different table keeps the first.
 */
export function createPresetSim(preset: DevicePreset, seed = 1): PresetSim | null {
  const specs = SIM_SPECS[preset.id];
  if (!specs) return null;
  const { regs } = presetRegisters(preset, false);
  const items: SimItem[] = [];
  const notes: string[] = [];
  const used = new Set<number>();
  for (const wire of regs) {
    const spec = specs[wire.reg.name];
    if (!spec) continue;
    if (wire.reg.access && !wire.reg.access.includes("R")) continue;
    const words = typeStep(wire.type);
    const clash = Array.from({ length: words }, (_, i) => wire.address + i).some((a) => used.has(a));
    if (clash) { notes.push(`${wire.reg.name} shares an address with another simulated register and was left out`); continue; }
    for (let i = 0; i < words; i++) used.add(wire.address + i);
    items.push({ wire, spec, value: spec.value });
  }
  if (items.length === 0) return null;
  const registerCount = Math.max(...items.map((it) => it.wire.address + typeStep(it.wire.type)));
  return { preset, items, notes, registerCount, rngState: seed >>> 0 };
}

/** Advance every simulated value by `dtSec` seconds. Returns a new sim; `sim` is not changed. */
export function stepPresetSim(sim: PresetSim, dtSec: number): PresetSim {
  let rng = sim.rngState;
  const items = sim.items.map((it) => {
    const { drift = 0, rate = 0, min, max } = it.spec;
    let value = it.value + rate * dtSec;
    if (drift > 0) {
      const [r, s] = nextRandom(rng);
      rng = s;
      value += (r - 0.5) * 2 * drift;
    }
    if (min !== undefined) value = Math.max(min, value);
    if (max !== undefined) value = Math.min(max, value);
    return { ...it, value };
  });
  return { ...sim, items, rngState: rng };
}

/** The register words of one value: scaled to the integer (or float) the device stores, in the map's word order. */
export function encodeValue(value: number, type: string, scale: number, wordOrder: string): number[] {
  const raw = value / scale;
  const view = new DataView(new ArrayBuffer(8));
  let words: number[];
  switch (type) {
    case "uint16": return [Math.min(0xffff, Math.max(0, Math.round(raw)))];
    case "int16": view.setInt16(0, Math.min(0x7fff, Math.max(-0x8000, Math.round(raw)))); return [view.getUint16(0)];
    case "uint32": view.setUint32(0, Math.min(0xffffffff, Math.max(0, Math.round(raw)))); words = [view.getUint16(0), view.getUint16(2)]; break;
    case "int32": view.setInt32(0, Math.min(0x7fffffff, Math.max(-0x80000000, Math.round(raw)))); words = [view.getUint16(0), view.getUint16(2)]; break;
    case "float32": view.setFloat32(0, raw); words = [view.getUint16(0), view.getUint16(2)]; break;
    case "float64": view.setFloat64(0, raw); words = [0, 1, 2, 3].map((i) => view.getUint16(i * 2)); break;
    default: throw new Error(`cannot encode ${type}`);
  }
  return wordOrder === "little" ? words.reverse() : words;
}

/** The register file the simulation currently presents: `[address, word]` pairs. */
export function simImage(sim: PresetSim): [number, number][] {
  const image: [number, number][] = [];
  for (const it of sim.items) {
    encodeValue(it.value, it.wire.type, it.wire.reg.scale ?? 1, sim.preset.wordOrder).forEach((w, i) => image.push([it.wire.address + i, w]));
  }
  return image;
}
