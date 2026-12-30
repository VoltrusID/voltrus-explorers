import type { Point } from "./analyze";
import { idText, parseData, parseId } from "./can";

export interface Route { tx: number; rx: number; ext: boolean }
export interface DataValue { did: number; name: string | null; data: number[]; text: string | null; refused: string | null }
export interface Fault { code: string; active: boolean; pending: boolean; confirmed: boolean }
export interface UdsReply { data: number[] | null; refused: string | null }

/** A value the user described, as they typed it. */
export interface CustomForm {
  key: string; name: string; unit: string;
  tx: string; rx: string; request: string;
  byte: string; length: string; order: "big" | "little"; signed: boolean; scale: string; offset: string;
}
/** As the backend takes it. */
export interface Custom { key: string; route: Route; request: number[]; byte: number; length: number; littleEndian: boolean; signed: boolean; scale: number; offset: number }

/** `can-uds` */
export interface UdsEvent { key?: string; ts?: number; value?: number; problem?: string; stopped?: boolean; error?: string }
export interface UdsCell { points: Point[]; problem?: string }

export const routeText = (r: Route) => `${idText(r.tx, r.ext)} → ${idText(r.rx, r.ext)}`;
export const sameRoute = (a: Route | null, b: Route) => a !== null && a.tx === b.tx && a.rx === b.rx && a.ext === b.ext;

/** The two identifiers of a unit from text; an empty answer identifier is the usual one for the request identifier. */
export function parseRoute(tx: string, rx: string): Route | string {
  const t = parseId(tx);
  if (typeof t === "string") return `Request ID: ${t}`;
  if (rx.trim() === "") {
    if (!t.ext) return { tx: t.id, rx: t.id + 8, ext: false };
    if ((t.id & 0x1fff00ff) === 0x18da00f1) return { tx: t.id, rx: 0x18daf100 | ((t.id >> 8) & 0xff), ext: true };
    return "Enter the answer ID too: it only follows from the request ID for 11-bit IDs and 18DAxxF1.";
  }
  const r = parseId(rx);
  if (typeof r === "string") return `Answer ID: ${r}`;
  if (r.ext !== t.ext) return "Both IDs must be 11-bit, or both 29-bit.";
  return { tx: t.id, rx: r.id, ext: t.ext };
}

const num = (s: string, what: string): number | string => {
  const v = Number(s.trim().replace(",", "."));
  return s.trim() === "" || !Number.isFinite(v) ? `${what} must be a number.` : v;
};

export function toCustom(f: CustomForm): Custom | string {
  if (f.name.trim() === "") return "Give the value a name.";
  const route = parseRoute(f.tx, f.rx);
  if (typeof route === "string") return route;
  const request = parseData(f.request);
  if (typeof request === "string") return request;
  if (request.length === 0) return "Enter the request, for example 22 01 01.";
  const [byte, length, scale, offset] = [num(f.byte, "First byte"), num(f.length, "Bytes"), num(f.scale, "Scale"), num(f.offset, "Offset")];
  for (const v of [byte, length, scale, offset]) if (typeof v === "string") return v;
  if (!Number.isInteger(byte) || (byte as number) < 0) return "First byte is a whole number from 0.";
  if (![1, 2, 3, 4].includes(length as number)) return "A value has 1 to 4 bytes.";
  return {
    key: f.key, route, request, byte: byte as number, length: length as number, littleEndian: f.order === "little", signed: f.signed, scale: scale as number, offset: offset as number,
  };
}

export const EMPTY_CUSTOM: CustomForm = {
  key: "", name: "", unit: "", tx: "", rx: "", request: "", byte: "0", length: "1", order: "big", signed: false, scale: "1", offset: "0",
};

export function foldUds(cells: Map<string, UdsCell>, e: UdsEvent): Map<string, UdsCell> {
  if (e.key === undefined) return cells;
  const old = cells.get(e.key) ?? { points: [] };
  const next = e.value !== undefined ? { points: [...old.points.slice(-1199), [e.ts ?? 0, e.value] as Point] } : { ...old, problem: e.problem ?? "no answer" };
  return new Map(cells).set(e.key, next);
}

const KEY = "can-explorer-uds-values";

export function loadCustom(storage: Pick<Storage, "getItem"> = localStorage): CustomForm[] {
  try {
    const raw: unknown = JSON.parse(storage.getItem(KEY) ?? "[]");
    if (!Array.isArray(raw)) return [];
    return raw
      .filter((x): x is Record<string, unknown> => typeof x === "object" && x !== null && typeof (x as { key?: unknown }).key === "string")
      .map((x) => {
        const out = { ...EMPTY_CUSTOM } as Record<string, unknown>;
        for (const [k, v] of Object.entries(EMPTY_CUSTOM)) if (typeof x[k] === typeof v) out[k] = x[k];
        return { ...out, order: out.order === "little" ? "little" : "big" } as CustomForm;
      })
      .filter((f) => typeof toCustom(f) !== "string");
  } catch { return []; }
}

export function saveCustom(list: CustomForm[], storage: Pick<Storage, "setItem"> = localStorage) {
  try { storage.setItem(KEY, JSON.stringify(list)); } catch { /* private mode */ }
}

/** Services that only read; the backend holds the same list and refuses the rest without a confirmation. */
export const READ_SERVICES = [0x01, 0x02, 0x03, 0x06, 0x07, 0x09, 0x0a, 0x19, 0x1a, 0x21, 0x22, 0x23, 0x24, 0x2a, 0x3e];
export function onlyReads(request: number[]): boolean {
  if (request[0] === 0x10) return [1, 3].includes((request[1] ?? 0) & 0x7f);
  return READ_SERVICES.includes(request[0]);
}

const SERVICES: Record<number, string> = {
  0x04: "clears the trouble codes", 0x08: "operates a part of the car", 0x10: "switches the session, which can stop normal work", 0x11: "resets the control unit",
  0x14: "clears the trouble codes", 0x27: "asks for security access, and a unit can lock itself after wrong tries", 0x28: "switches the unit's messages on or off", 0x2e: "writes data into the unit",
  0x2f: "operates an input or output of the car", 0x31: "starts a routine in the unit", 0x34: "starts writing the unit's software", 0x36: "writes the unit's software", 0x3d: "writes the unit's memory",
  0x85: "switches trouble code storage on or off",
};
export const riskText = (request: number[]) => SERVICES[request[0]] ?? "may change the control unit";
