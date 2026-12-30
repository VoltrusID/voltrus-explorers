import { parseId } from "./can";

/** A bit of the data: always 0, always 1, or changed by the fuzzer. */
export type Cell = 0 | 1 | "f";
export type BitsMode = "count" | "sweep" | "random";

export interface FuzzForm { from: string; to: string; ids: string; useList: boolean; randomIds: boolean; length: number; cells: Cell[]; bits: BitsMode; delayMs: string; burst: string; count: string }

export const FUZZ_DEFAULTS: FuzzForm = {
  from: "100", to: "1FF", ids: "", useList: false, randomIds: false, length: 8, cells: Array<Cell>(64).fill("f"), bits: "random", delayMs: "10", burst: "1", count: "",
};

export interface FuzzPlan { from: number; to: number; ext: boolean; ids: number[]; randomIds: boolean; data: number[]; mask: number[]; bits: BitsMode; seed: number }

export const nextCell = (c: Cell): Cell => (c === "f" ? 0 : c === 0 ? 1 : "f");

/** Data and mask bytes of the cells; cell `i * 8 + n` is bit `n` of byte `i`. */
export function cellBytes(cells: Cell[], length: number): { data: number[]; mask: number[] } {
  const pack = (want: Cell) => Array.from({ length }, (_, i) => cells.slice(i * 8, i * 8 + 8).reduce<number>((b, c, n) => (c === want ? b | (1 << n) : b), 0));
  return { data: pack(1), mask: pack("f") };
}

export function toPlan(f: FuzzForm, seed: number): FuzzPlan | string {
  const list = f.useList ? f.ids.split(/[\s,]+/).filter(Boolean) : [f.from, f.to];
  if (list.length === 0) return "Enter at least one identifier.";
  const ids = list.map(parseId);
  for (const i of ids) if (typeof i === "string") return i;
  const good = ids as { id: number; ext: boolean }[];
  // An 11-bit first ID with a 29-bit last one is one 29-bit range.
  const ext = good.some((i) => i.ext);
  if (f.useList && good.some((i) => i.ext !== ext)) return "Use only 11-bit or only 29-bit identifiers in one list.";
  const { data, mask } = cellBytes(f.cells, f.length);
  return { from: good[0].id, to: good[good.length - 1].id, ext, ids: f.useList ? good.map((i) => i.id) : [], randomIds: f.randomIds, data, mask, bits: f.bits, seed };
}

export function durationText(frames: number, perSecond: number): string {
  const s = frames / perSecond;
  if (s < 90) return `about ${Math.max(1, Math.round(s))} s`;
  if (s < 5400) return `about ${Math.round(s / 60)} min`;
  if (s < 48 * 3600) return `about ${Math.round(s / 3600)} h`;
  return s > 365 * 86400 * 100 ? "practically forever" : `about ${Math.round(s / 86400).toLocaleString("en-US")} days`;
}
