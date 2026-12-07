// Built-in controlled stations for the simulator. Voltage levels are typical examples, not a
// utility's specification. Each template becomes an OutstationConfig (mt-iec104) plus names.

export type PointValue =
  | { kind: "single"; value: boolean }
  | { kind: "double"; value: "intermediate" | "off" | "on" | "indeterminate" }
  | { kind: "step"; value: number }
  | { kind: "scaled"; value: number }
  | { kind: "float"; value: number }
  | { kind: "counter"; value: number };

export interface TemplatePoint {
  ioa: number;
  name: string;
  unit?: string;
  value: PointValue;
  deadband?: number;
  group?: number;
  /** Random walk for the simulator's animation: largest step per tick, and limits. */
  drift?: { step: number; min: number; max: number };
}

export interface TemplateControl {
  ioa: number;
  name: string;
  /** 45 single, 46 double, 47 regulating step, 48/49/50 set points. */
  typeId: number;
  selectRequired: boolean;
  feedbackIoa?: number;
  operateMs?: number;
}

export interface StationTemplate {
  id: string;
  name: string;
  description: string;
  ca: number;
  points: TemplatePoint[];
  controls: TemplateControl[];
}

export const TEMPLATES: StationTemplate[] = [
  {
    id: "feeder-bay",
    name: "20 kV feeder bay",
    description: "Breaker with select-before-operate, earth switch, P/Q/I/U and energy, protection trip indication",
    ca: 1,
    points: [
      { ioa: 1001, name: "CB position", value: { kind: "double", value: "on" }, group: 1 },
      { ioa: 1002, name: "Earth switch", value: { kind: "double", value: "off" }, group: 1 },
      { ioa: 1003, name: "Protection trip", value: { kind: "single", value: false }, group: 1 },
      { ioa: 1004, name: "Local/remote (1 = remote)", value: { kind: "single", value: true }, group: 1 },
      { ioa: 3001, name: "P", unit: "MW", value: { kind: "float", value: 4.2 }, deadband: 0.05, group: 2, drift: { step: 0.08, min: 2, max: 6 } },
      { ioa: 3002, name: "Q", unit: "Mvar", value: { kind: "float", value: 1.1 }, deadband: 0.05, group: 2, drift: { step: 0.05, min: 0, max: 2 } },
      { ioa: 3003, name: "I L1", unit: "A", value: { kind: "float", value: 125 }, deadband: 2, group: 2, drift: { step: 3, min: 60, max: 190 } },
      { ioa: 3004, name: "U L1-L2", unit: "kV", value: { kind: "float", value: 20.4 }, deadband: 0.1, group: 2, drift: { step: 0.05, min: 19.6, max: 21 } },
      { ioa: 5001, name: "Active energy import", unit: "kWh", value: { kind: "counter", value: 1_250_000 }, group: 1 },
    ],
    controls: [
      { ioa: 2001, name: "CB open/close", typeId: 46, selectRequired: true, feedbackIoa: 1001, operateMs: 400 },
      { ioa: 2002, name: "Protection reset", typeId: 45, selectRequired: false, feedbackIoa: 1003, operateMs: 100 },
    ],
  },
  {
    id: "transformer-bay",
    name: "150/20 kV transformer bay",
    description: "Tap changer position and raise/lower command, oil and winding temperatures, LV breaker",
    ca: 2,
    points: [
      { ioa: 1101, name: "LV CB position", value: { kind: "double", value: "on" }, group: 1 },
      { ioa: 1102, name: "Buchholz alarm", value: { kind: "single", value: false }, group: 1 },
      { ioa: 1201, name: "Tap position", value: { kind: "step", value: 9 }, group: 1 },
      { ioa: 3101, name: "Oil temperature", unit: "°C", value: { kind: "float", value: 58 }, deadband: 0.5, group: 2, drift: { step: 0.3, min: 45, max: 75 } },
      { ioa: 3102, name: "Winding temperature", unit: "°C", value: { kind: "float", value: 71 }, deadband: 0.5, group: 2, drift: { step: 0.4, min: 55, max: 95 } },
      { ioa: 3103, name: "LV voltage", unit: "kV", value: { kind: "float", value: 20.2 }, deadband: 0.1, group: 2, drift: { step: 0.05, min: 19.5, max: 21 } },
    ],
    controls: [
      { ioa: 2101, name: "LV CB open/close", typeId: 46, selectRequired: true, feedbackIoa: 1101, operateMs: 400 },
      { ioa: 2201, name: "Tap raise/lower", typeId: 47, selectRequired: true, feedbackIoa: 1201, operateMs: 1500 },
    ],
  },
  {
    id: "solar-plant",
    name: "Solar plant at the grid connection point",
    description: "Active and reactive power set points, curtailment status, plant output and energy",
    ca: 3,
    points: [
      { ioa: 1301, name: "Grid connection CB", value: { kind: "double", value: "on" }, group: 1 },
      { ioa: 1302, name: "Curtailment active", value: { kind: "single", value: false }, group: 1 },
      { ioa: 3301, name: "P output", unit: "MW", value: { kind: "float", value: 8.6 }, deadband: 0.1, group: 2, drift: { step: 0.2, min: 0, max: 10 } },
      { ioa: 3302, name: "Q output", unit: "Mvar", value: { kind: "float", value: 0.4 }, deadband: 0.05, group: 2, drift: { step: 0.05, min: -2, max: 2 } },
      { ioa: 3303, name: "P limit in effect", unit: "MW", value: { kind: "float", value: 10 }, group: 2 },
      { ioa: 3304, name: "Q set point in effect", unit: "Mvar", value: { kind: "float", value: 0 }, group: 2 },
      { ioa: 5301, name: "Energy exported", unit: "kWh", value: { kind: "counter", value: 845_000 }, group: 1 },
    ],
    controls: [
      { ioa: 2301, name: "P limit", typeId: 50, selectRequired: false, feedbackIoa: 3303, operateMs: 200 },
      { ioa: 2302, name: "Q set point", typeId: 50, selectRequired: false, feedbackIoa: 3304, operateMs: 200 },
      { ioa: 2303, name: "Grid connection CB", typeId: 46, selectRequired: true, feedbackIoa: 1301, operateMs: 400 },
    ],
  },
  {
    id: "factory-incomer",
    name: "Factory incomer",
    description: "Incoming breaker, import energy counters, power factor and demand",
    ca: 4,
    points: [
      { ioa: 1401, name: "Incomer CB", value: { kind: "double", value: "on" }, group: 1 },
      { ioa: 3401, name: "P import", unit: "kW", value: { kind: "float", value: 1850 }, deadband: 10, group: 2, drift: { step: 25, min: 900, max: 2600 } },
      { ioa: 3402, name: "Power factor", value: { kind: "float", value: 0.91 }, deadband: 0.005, group: 2, drift: { step: 0.004, min: 0.8, max: 0.99 } },
      { ioa: 3403, name: "U L1-L2", unit: "kV", value: { kind: "scaled", value: 2010 }, deadband: 2, group: 2 },
      { ioa: 5401, name: "kWh import", unit: "kWh", value: { kind: "counter", value: 3_400_000 }, group: 1 },
      { ioa: 5402, name: "kvarh import", unit: "kvarh", value: { kind: "counter", value: 1_120_000 }, group: 1 },
    ],
    controls: [{ ioa: 2401, name: "Incomer CB", typeId: 46, selectRequired: true, feedbackIoa: 1401, operateMs: 400 }],
  },
];

/** The value as mt-iec104's `PointValue` serialises it (`{kind, value}` with capitalised kinds in Rust's camelCase). */
function rustValue(v: PointValue): { kind: string; value: unknown } {
  return { kind: v.kind, value: v.value };
}

/** The simulator configuration for a template: points, controls and the port. */
export function templateConfig(t: StationTemplate, port: number) {
  return {
    bindAddr: "0.0.0.0",
    port,
    points: t.points.map((p) => ({
      ca: t.ca,
      ioa: p.ioa,
      name: p.name,
      value: rustValue(p.value),
      quality: 0,
      timeTagged: true,
      deadband: p.deadband ?? 0,
      group: p.group ?? 0,
      cyclic: false,
    })),
    controls: t.controls.map((c) => ({
      ca: t.ca,
      ioa: c.ioa,
      name: c.name,
      typeId: c.typeId,
      selectRequired: c.selectRequired,
      feedbackIoa: c.feedbackIoa ?? null,
      refuse: false,
      operateMs: c.operateMs ?? 500,
    })),
  };
}

/** Problems with a template: duplicate addresses, feedback to missing points. */
export function templateProblems(t: StationTemplate): string[] {
  const out: string[] = [];
  const ioas = new Set<number>();
  for (const a of [...t.points.map((p) => p.ioa), ...t.controls.map((c) => c.ioa)]) {
    if (ioas.has(a)) out.push(`IOA ${a} used twice`);
    ioas.add(a);
  }
  const points = new Set(t.points.map((p) => p.ioa));
  for (const c of t.controls) {
    if (c.feedbackIoa != null && !points.has(c.feedbackIoa)) out.push(`${c.name}: feedback IOA ${c.feedbackIoa} is not a point`);
    if (![45, 46, 47, 48, 49, 50, 51].includes(c.typeId)) out.push(`${c.name}: type ${c.typeId} is not a command`);
  }
  return out;
}

/** One random-walk step for a drifting point, kept within its limits. */
export function driftStep(current: number, drift: { step: number; min: number; max: number }, rand: number): number {
  const next = current + (rand * 2 - 1) * drift.step;
  return Math.min(drift.max, Math.max(drift.min, next));
}
