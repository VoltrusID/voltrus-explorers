// The shapes the backend sends (mt-iec104 serialised with serde) and the pure logic that turns
// ASDUs into a point table and a sequence-of-events list.

export interface Cp56 {
  ms: number;
  minute: number;
  invalid: boolean;
  hour: number;
  summer: boolean;
  day: number;
  weekday: number;
  month: number;
  year: number;
}

export interface Cot {
  cause: number;
  negative: boolean;
  test: boolean;
  originator: number;
}

/** An information object: address, `kind` and its fields, and the time tag if the type has one. */
export interface InfoObject {
  ioa: number;
  kind: string;
  time: Cp56 | null;
  [field: string]: unknown;
}

export interface Asdu {
  typeId: number;
  sequence: boolean;
  cot: Cot;
  ca: number;
  objects: InfoObject[];
}

export interface SessionState {
  started: boolean;
  vs: number;
  vr: number;
  ack: number;
  unackedSent: number;
  unackedReceived: number;
  k: number;
  w: number;
  queued: number;
  t1LeftMs: number | null;
  t2LeftMs: number | null;
  t3LeftMs: number;
  pendingU: string | null;
}

export type MasterEvent =
  | { type: "started" }
  | { type: "stopped" }
  | ({ type: "asdu" } & Asdu)
  | { type: "undecodable"; error: string }
  | { type: "warning"; message: string }
  | ({ type: "state" } & SessionState)
  | { type: "closed"; reason: string };

export interface FrameEvent {
  side: "master" | "station";
  atMs: number;
  sent: boolean;
  octets: number[];
  apci: { format: "i"; ns: number; nr: number } | { format: "s"; nr: number } | { format: "u"; function: string } | null;
  summary: string;
  hex: string;
}

const TYPE_NAMES: Record<number, string> = {
  1: "M_SP_NA_1", 3: "M_DP_NA_1", 5: "M_ST_NA_1", 7: "M_BO_NA_1", 9: "M_ME_NA_1", 11: "M_ME_NB_1", 13: "M_ME_NC_1",
  15: "M_IT_NA_1", 20: "M_PS_NA_1", 21: "M_ME_ND_1", 30: "M_SP_TB_1", 31: "M_DP_TB_1", 32: "M_ST_TB_1", 33: "M_BO_TB_1",
  34: "M_ME_TD_1", 35: "M_ME_TE_1", 36: "M_ME_TF_1", 37: "M_IT_TB_1", 38: "M_EP_TD_1", 39: "M_EP_TE_1", 40: "M_EP_TF_1",
  45: "C_SC_NA_1", 46: "C_DC_NA_1", 47: "C_RC_NA_1", 48: "C_SE_NA_1", 49: "C_SE_NB_1", 50: "C_SE_NC_1", 51: "C_BO_NA_1",
  58: "C_SC_TA_1", 59: "C_DC_TA_1", 60: "C_RC_TA_1", 61: "C_SE_TA_1", 62: "C_SE_TB_1", 63: "C_SE_TC_1", 64: "C_BO_TA_1",
  70: "M_EI_NA_1", 100: "C_IC_NA_1", 101: "C_CI_NA_1", 102: "C_RD_NA_1", 103: "C_CS_NA_1", 105: "C_RP_NA_1", 107: "C_TS_TA_1",
  110: "P_ME_NA_1", 111: "P_ME_NB_1", 112: "P_ME_NC_1", 113: "P_AC_NA_1",
};

export function typeName(typeId: number): string {
  return TYPE_NAMES[typeId] ?? `type ${typeId}`;
}

/** Monitor-direction process information (types 1-40). */
export function isMonitorType(typeId: number): boolean {
  return typeId >= 1 && typeId <= 40;
}

export function causeName(cause: number): string {
  const names: Record<number, string> = {
    1: "per/cyc", 2: "back", 3: "spont", 4: "init", 5: "req", 6: "act", 7: "actcon", 8: "deact", 9: "deactcon",
    10: "actterm", 11: "retrem", 12: "retloc", 13: "file", 20: "inrogen", 37: "reqcogen", 44: "unknown type",
    45: "unknown cause", 46: "unknown CA", 47: "unknown IOA",
  };
  if (names[cause]) return names[cause];
  if (cause >= 21 && cause <= 36) return `inro${cause - 20}`;
  if (cause >= 38 && cause <= 41) return `reqco${cause - 37}`;
  return `cause ${cause}`;
}

export function cotText(cot: Cot): string {
  return causeName(cot.cause) + (cot.negative ? " P/N" : "") + (cot.test ? " T" : "");
}

/** Milliseconds since the epoch of a CP56Time2a read in a zone `offsetMinutes` from UTC; null when invalid. */
export function cp56ToMs(t: Cp56 | null | undefined, offsetMinutes = 0): number | null {
  if (!t) return null;
  if (t.month < 1 || t.month > 12 || t.day < 1 || t.hour > 23 || t.minute > 59 || t.ms > 59999) return null;
  return Date.UTC(2000 + t.year, t.month - 1, t.day, t.hour, t.minute, 0, t.ms) - offsetMinutes * 60_000;
}

const QUALITY_BITS: [number, string][] = [[0x80, "IV"], [0x40, "NT"], [0x20, "SB"], [0x10, "BL"]];

/** Quality names of an object (IV NT SB BL, OV for measured values, EI for protection events). */
export function qualityNames(obj: InfoObject): string[] {
  const out: string[] = [];
  let q: number | null = null;
  if (typeof obj.quality === "number") q = obj.quality;
  if (obj.kind === "counter") {
    const r = obj.reading as { invalid: boolean; carry: boolean; adjusted: boolean };
    if (r.invalid) out.push("IV");
    if (r.carry) out.push("CY");
    if (r.adjusted) out.push("CA");
    return out;
  }
  if (q == null) return out;
  for (const [bit, name] of QUALITY_BITS) if (q & bit) out.push(name);
  if (obj.kind.startsWith("protection") && q & 0x08) out.push("EI");
  if (["step", "bitstring", "normalized", "scaled", "float"].includes(obj.kind) && q & 0x01) out.push("OV");
  return out;
}

const DPI: Record<string, string> = { intermediate: "INTERMEDIATE", off: "OFF", on: "ON", indeterminate: "FAULTY" };

/** The value of an object as text: ON/OFF, OPEN-like double point states, numbers, counters. */
export function valueText(obj: InfoObject): string {
  switch (obj.kind) {
    case "single": return obj.value ? "ON" : "OFF";
    case "double": return DPI[obj.value as string] ?? String(obj.value);
    case "step": return `${obj.value}${obj.transient ? " (transient)" : ""}`;
    case "bitstring": return `0x${(obj.value as number >>> 0).toString(16).padStart(8, "0")}`;
    case "normalized": return ((obj.value as number) / 32768).toFixed(5);
    case "scaled": return String(obj.value);
    case "float": return formatFloat(obj.value as number);
    case "counter": return String((obj.reading as { value: number }).value);
    case "packedSingle": return `0x${(obj.status as number).toString(16)}`;
    case "protectionEvent": return `${DPI[obj.state as string] ?? obj.state} after ${obj.elapsedMs} ms`;
    case "protectionStart": return `start 0x${(obj.events as number).toString(16)} (${obj.durationMs} ms)`;
    case "protectionOutput": return `output 0x${(obj.circuits as number).toString(16)} (${obj.operatingMs} ms)`;
    case "endOfInit": return `COI ${obj.coi}`;
    default: return obj.kind;
  }
}

function formatFloat(v: number): string {
  if (!Number.isFinite(v)) return String(v);
  const abs = Math.abs(v);
  return abs !== 0 && (abs < 0.001 || abs >= 1e7) ? v.toExponential(4) : String(Math.round(v * 10000) / 10000);
}

/** A point as the table shows it: the last update of one CA/IOA. */
export interface PointRow {
  key: string;
  ca: number;
  ioa: number;
  typeId: number;
  value: string;
  quality: string[];
  /** Time the station stamped it (time-tagged types only). */
  sourceMs: number | null;
  timeInvalid: boolean;
  receivedMs: number;
  cot: string;
  updates: number;
}

export interface SoeEntry {
  ca: number;
  ioa: number;
  typeId: number;
  value: string;
  quality: string[];
  sourceMs: number | null;
  timeInvalid: boolean;
  receivedMs: number;
  cot: string;
}

export const pointKey = (ca: number, ioa: number) => `${ca}:${ioa}`;

/** Fold one monitor-direction ASDU into the point table and return its time-tagged objects as SOE entries. */
export function applyAsdu(
  table: Map<string, PointRow>,
  asdu: Asdu,
  receivedMs: number,
  offsetMinutes = 0,
): SoeEntry[] {
  if (!isMonitorType(asdu.typeId)) return [];
  const soe: SoeEntry[] = [];
  for (const obj of asdu.objects) {
    const key = pointKey(asdu.ca, obj.ioa);
    const prev = table.get(key);
    const sourceMs = cp56ToMs(obj.time, offsetMinutes);
    const row: PointRow = {
      key,
      ca: asdu.ca,
      ioa: obj.ioa,
      typeId: asdu.typeId,
      value: valueText(obj),
      quality: qualityNames(obj),
      sourceMs,
      timeInvalid: !!obj.time?.invalid,
      receivedMs,
      cot: cotText(asdu.cot),
      updates: (prev?.updates ?? 0) + 1,
    };
    table.set(key, row);
    if (obj.time) {
      soe.push({ ca: row.ca, ioa: row.ioa, typeId: row.typeId, value: row.value, quality: row.quality, sourceMs, timeInvalid: row.timeInvalid, receivedMs, cot: row.cot });
    }
  }
  return soe;
}

/** Events in the order they happened at the station; those without a usable time by arrival. */
export function bySourceTime(entries: SoeEntry[]): SoeEntry[] {
  return entries
    .map((e, i) => ({ e, i }))
    .sort((a, b) => (a.e.sourceMs ?? a.e.receivedMs) - (b.e.sourceMs ?? b.e.receivedMs) || a.i - b.i)
    .map(({ e }) => e);
}

/** `HH:MM:SS.mmm` local time, or "–". */
export function clockTime(ms: number | null | undefined): string {
  if (ms == null) return "–";
  const d = new Date(ms);
  const p = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}

/** Append, keeping the newest `limit`. */
export function appendCapped<T>(list: T[], items: T[], limit: number): T[] {
  if (items.length === 0) return list;
  const next = list.concat(items);
  return next.length > limit ? next.slice(next.length - limit) : next;
}
