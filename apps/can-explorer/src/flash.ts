import { parseData } from "./can";
import type { Route } from "./uds";

export interface FlashFile { kind: string; parts: { address: number; size: number; crc: number }[] }
/** `can-flash` */
export type FlashEvent = { step: string } | { progress: { done: number; total: number } } | { seed: number[] };

/** How to program a unit, as typed. */
export interface PlanForm {
  address: string; session: number; security: string; addressBytes: string; sizeBytes: string; firstBlock: number; blockSize: string; dataFormat: string;
  first: string; before: string; after: string; reset: boolean;
}
export interface Plan {
  route: Route; first: string[]; session: number; security: number; before: string[]; dataFormat: number; addressBytes: number; sizeBytes: number;
  firstBlock: number; blockSize: number; after: string[]; reset: boolean;
}

export const EMPTY_PLAN: PlanForm = {
  address: "00000000", session: 2, security: "", addressBytes: "4", sizeBytes: "4", firstBlock: 1, blockSize: "", dataFormat: "00", first: "", before: "", after: "", reset: true,
};

const byte = (s: string) => (/^\s*(0x)?[0-9a-f]{1,2}\s*$/i.test(s) ? parseInt(s.trim().replace(/^0x/i, ""), 16) : null);

/** The plan for the backend, or what is wrong with it. */
export function toPlan(f: PlanForm, route: Route): Plan | string {
  const security = f.security.trim() === "" ? 0 : byte(f.security);
  if (security === null || (security !== 0 && (security % 2 === 0 || security > 0x7d))) return "The security level is an odd hex number, such as 01 or 11, or empty for none.";
  const dataFormat = byte(f.dataFormat);
  if (dataFormat === null) return "The data format is one hex byte; 00 is plain data.";
  const [addressBytes, sizeBytes] = [Number(f.addressBytes), Number(f.sizeBytes)];
  if (![1, 2, 3, 4].includes(addressBytes) || ![1, 2, 3, 4].includes(sizeBytes)) return "Address and length have 1 to 4 bytes.";
  const blockSize = f.blockSize.trim() === "" ? 0 : Number(f.blockSize);
  if (!Number.isInteger(blockSize) || blockSize < 0) return "The block size is a number of bytes, or empty for what the unit allows.";
  const lists: string[][] = [];
  for (const t of [f.first, f.before, f.after]) {
    const l = t.split("\n").map((x) => x.trim()).filter(Boolean);
    for (const q of l) {
      const plain = parseData(q.replace(/\b(ADDR|SIZE|CRC)\b/gi, "00"));
      if (typeof plain === "string" || plain.length === 0) return `"${q}" is not a request in hex.`;
    }
    lists.push(l);
  }
  return { route, first: lists[0], session: f.session, security, before: lists[1], dataFormat, addressBytes, sizeBytes, firstBlock: f.firstBlock, blockSize, after: lists[2], reset: f.reset };
}

const KEY = "can-explorer-flash";

export function loadPlan(storage: Pick<Storage, "getItem"> = localStorage): PlanForm {
  const out = { ...EMPTY_PLAN } as Record<string, unknown>;
  try {
    const raw = JSON.parse(storage.getItem(KEY) ?? "{}") as Record<string, unknown> | null;
    for (const [k, v] of Object.entries(EMPTY_PLAN)) if (raw && typeof raw[k] === typeof v) out[k] = raw[k];
  } catch { /* start fresh */ }
  return out as unknown as PlanForm;
}
export function savePlan(f: PlanForm, storage: Pick<Storage, "setItem"> = localStorage) {
  try { storage.setItem(KEY, JSON.stringify(f)); } catch { /* full or private */ }
}
