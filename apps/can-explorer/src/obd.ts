import type { Point } from "./analyze";
import { idText } from "./can";

export type Addressing = "std" | "ext";
export interface ObdPid { pid: number; bytes: number; values: { name: string; unit: string }[] }
export interface ObdEcu { ecu: number; id: number; name: string | null; pids: number[] }
export interface ObdScan { addressing: Addressing | null; vin: string | null; ecus: ObdEcu[]; heard: boolean }
export type CodeKind = "stored" | "pending" | "permanent";
export interface TroubleCodes { codes: { ecu: number; kind: CodeKind; code: string }[]; read: CodeKind[]; notes: string[] }

/** `can-obd`: an answer, a refusal or a missing answer; or the end of asking. */
export interface ObdEvent { ecu?: number; pid?: number; ts?: number; values?: number[]; refused?: string; misses?: number; stopped?: boolean; error?: string }

export interface ObdCell { series: Point[][]; refused?: string; misses: number; answers: number }

export const itemKey = (ecu: number, pid: number) => `${ecu}.${pid}`;
const KEEP = 1200;

/** The table after an event, as a new map. */
export function foldObd(cells: Map<string, ObdCell>, e: ObdEvent): Map<string, ObdCell> {
  if (e.ecu === undefined || e.pid === undefined) return cells;
  const key = itemKey(e.ecu, e.pid);
  const old = cells.get(key) ?? { series: [], misses: 0, answers: 0 };
  let next: ObdCell;
  if (e.values) next = { series: e.values.map((v, i) => [...(old.series[i] ?? []).slice(1 - KEEP), [e.ts ?? 0, v] as Point]), misses: 0, answers: old.answers + 1 };
  else if (e.refused) next = { ...old, refused: e.refused };
  else next = { ...old, misses: e.misses ?? old.misses + 1 };
  return new Map(cells).set(key, next);
}

export const ecuText = (e: ObdEcu) => e.name ?? `Control unit ${idText(e.id, e.id > 0x7ff)}`;

/** Values worth seeing first, when the car has them. */
const FIRST = [0x0c, 0x0d, 0x05, 0x11, 0x5b, 0x42, 0x2f];

export function defaultItems(scan: ObdScan, known: Map<number, ObdPid>): Set<string> {
  const out = new Set<string>();
  for (const p of FIRST) {
    const e = scan.ecus.find((x) => x.pids.includes(p));
    if (e && known.has(p) && out.size < 5) out.add(itemKey(e.ecu, p));
  }
  return out;
}

/** Why nothing answered, and what to do about it. */
export function silence(heard: boolean): { title: string; checks: string[] } {
  if (heard) {
    return {
      title: "The bus works, but nothing answers OBD-II",
      checks: [
        "Your adapter, wiring and bit rate are right: frames are coming in.",
        "Switch the ignition fully on (an electric car to Ready) and check again.",
        "Many electric cars do not answer standard OBD-II requests, or only a few. Open UDS above and press Find control units: it asks each unit directly.",
        "You can also find signals in the traffic: use the Sniffer, or Compare in the Analyze tab.",
      ],
    };
  }
  return {
    title: "No answer, and no traffic on the bus",
    checks: [
      "Switch the ignition fully on (an electric car to Ready).",
      "Use the car's OBD-II port: CAN high is pin 6, CAN low is pin 14, ground is pin 4 or 5.",
      "The bit rate is 500 kbit/s on almost every car, 250 kbit/s on some. Disconnect to change it.",
      "Switch off the 120 ohm termination of the adapter: the car has its own.",
      "Some electric cars have no CAN on this port at all, and need a maker-specific cable or connection point.",
    ],
  };
}

export const KIND_LABEL: Record<CodeKind, string> = { stored: "Stored", pending: "Pending", permanent: "Permanent" };

/** What an empty list of trouble codes means: only what was answered counts as clear. */
export function noCodesText(t: TroubleCodes): string {
  if (t.read.length === 0) return "The car did not answer the question, so this says nothing about faults.";
  const missing = (["stored", "pending", "permanent"] as const).filter((k) => !t.read.includes(k));
  return `No ${t.read.join(", ")} codes.${missing.length ? ` The car did not answer for ${missing.join(" and ")} codes.` : ""}`;
}
