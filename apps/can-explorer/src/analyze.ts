import { idText } from "./can";
import type { DbcSignalView, DbcView } from "./types";

export type Source = "trace" | "live" | "a" | "b";
export type Side = "a" | "b";

export interface SideInfo { names: string[]; frames: number; capturing: boolean }

export type BitChange = "flips" | "movesInA" | "movesInB" | "leans";
export interface BitDiff { bit: number; change: BitChange; onA: number; onB: number }
export interface ByteDiff { byte: number; onlyA: number[]; onlyB: number[] }
export interface IdDiff { id: number; ext: boolean; countA: number; countB: number; score: number; bits: BitDiff[]; bytes: ByteDiff[] }
export interface IdCount { id: number; ext: boolean; count: number }
export interface Comparison {
  framesA: number; framesB: number; idsA: number; idsB: number;
  onlyA: IdCount[]; onlyB: IdCount[]; changed: IdDiff[]; same: number;
}

/** `[time in µs, value]` */
export type Point = [number, number];

export interface FieldSpec { startBit: number; length: number; motorola: boolean; signed: boolean }
export interface SmoothSignal extends FieldSpec { id: number; ext: boolean; min: number; max: number; distinct: number; score: number }
export interface ToggleBit { id: number; ext: boolean; bit: number; idle: boolean; times: number; changes: number[]; score: number }

export type ByteKind = "steady" | "counter" | "scrambled" | "changing";
export interface ByteStats { kind: ByteKind; min: number; max: number; distinct: number; top: [number, number][]; series: Point[] }
export interface IdDetails {
  id: number; ext: boolean; count: number; firstTs: number; lastTs: number; lengths: number[];
  minMs: number | null; meanMs: number | null; maxMs: number | null;
  /** `[up to this many ms (0: longer than the longest class), frames]` */
  intervals: [number, number][];
  bytes: ByteStats[]; flips: number[]; on: number[];
}
export interface Activity { firstTs: number; lastTs: number; rows: { id: number; ext: boolean; count: number; bins: number[] }[] }

/** The identifier as the backend keys it: bit 31 set for 29-bit ones. */
export const keyNum = (id: number, ext: boolean) => (ext ? (id | 0x80000000) >>> 0 : id);

export const hex2 = (b: number) => b.toString(16).toUpperCase().padStart(2, "0");

/** "byte 2, bit 5": bytes count from 0 as in the data columns, bit 0 is the lowest. */
export const bitText = (bit: number) => `byte ${bit >> 3}, bit ${bit & 7}`;

export const fieldText = (f: FieldSpec) =>
  `bit ${f.startBit}, ${f.length} long, ${f.motorola ? "Motorola" : "Intel"}${f.signed ? ", signed" : ""}`;

const pct = (v: number) => `${v > 0 && v < 0.01 ? "<1" : v < 1 && v > 0.99 ? ">99" : Math.round(v * 100)}%`;

export function changeText(b: BitDiff): string {
  switch (b.change) {
    case "flips": return `always ${b.onA} in A, always ${b.onB} in B`;
    case "movesInA": return `always ${b.onB} in B, but ${b.onB ? 0 : 1} in ${pct(b.onB ? 1 - b.onA : b.onA)} of A`;
    case "movesInB": return `always ${b.onA} in A, but ${b.onA ? 0 : 1} in ${pct(b.onA ? 1 - b.onB : b.onB)} of B`;
    case "leans": return `1 in ${pct(b.onA)} of A and ${pct(b.onB)} of B`;
  }
}

/** Bits of a DBC signal, in DBC numbering. */
export function signalBits(s: Pick<DbcSignalView, "startBit" | "length" | "byteOrder">): number[] {
  if (s.byteOrder === "intel") return Array.from({ length: s.length }, (_, i) => s.startBit + i);
  const out: number[] = [];
  for (let p = s.startBit, i = 0; i < s.length; i++) {
    out.push(p);
    p = p % 8 === 0 ? p + 15 : p - 1;
  }
  return out;
}

/** The DBC's name for a bit of a message, if it has one. */
export function signalAt(dbc: DbcView | null, id: number, ext: boolean, bit: number): string | null {
  const m = dbc?.messages.find((x) => x.id === id && x.ext === ext);
  return m?.signals.find((s) => signalBits(s).includes(bit))?.name ?? null;
}

export const messageName = (dbc: DbcView | null, id: number, ext: boolean) => dbc?.messages.find((m) => m.id === id && m.ext === ext)?.name ?? null;

/** A field as DBC text, ready to paste into a file. */
export function dbcSnippet(id: number, ext: boolean, bytes: number, f: FieldSpec): string {
  const name = idText(id, ext);
  return `BO_ ${keyNum(id, ext)} MSG_${name}: ${bytes} Vector__XXX\n SG_ Signal_${f.startBit} : ${f.startBit}|${f.length}@${f.motorola ? 0 : 1}${f.signed ? "-" : "+"} (1,0) [0|0] "" Vector__XXX\n`;
}

export function comparisonCsv(c: Comparison): string {
  const lines = ["id,where,bit,finding,score"];
  for (const i of c.onlyA) lines.push(`${idText(i.id, i.ext)},only in A,,${i.count} frames,`);
  for (const i of c.onlyB) lines.push(`${idText(i.id, i.ext)},only in B,,${i.count} frames,`);
  for (const d of c.changed) for (const b of d.bits) lines.push(`${idText(d.id, d.ext)},both,${b.bit},"${changeText(b)}",${d.score.toFixed(2)}`);
  return lines.join("\n") + "\n";
}

/** What a byte seems to hold, in words. */
export const KIND_TEXT: Record<ByteKind, { text: string; title: string }> = {
  steady: { text: "steady", title: "The same value in every frame" },
  counter: { text: "counter", title: "Counts up frame by frame; receivers use it to notice missing frames" },
  scrambled: { text: "checksum?", title: "Jumps to unrelated values nearly every frame, as checksums do" },
  changing: { text: "changing", title: "Holds something that changes" },
};

/** A stretch of a recording between two markers; `text` is empty before the first one. */
export interface Part { text: string; fromTs: number; toTs: number; frames: number }

/** Parts with the same name, in order of appearance. */
export function groupParts(parts: Part[]): { text: string; parts: Part[]; frames: number; seconds: number }[] {
  const out = new Map<string, Part[]>();
  for (const p of parts) out.set(p.text, [...(out.get(p.text) ?? []), p]);
  return [...out].map(([text, l]) => ({ text, parts: l, frames: l.reduce((n, p) => n + p.frames, 0), seconds: l.reduce((n, p) => n + (p.toTs - p.fromTs) / 1e6, 0) }));
}

/** The part without its first and last `s` seconds (a hand is never exact), or whole when it is too short for that. */
export function trimPart(p: Part, s: number): Part {
  const cut = s * 1e6;
  return p.toTs - p.fromTs > cut * 3 ? { ...p, fromTs: p.fromTs + cut, toTs: p.toTs - cut } : p;
}
