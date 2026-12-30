import { keyOf } from "./can";
import type { FrameView } from "./types";

/** One identifier of the Sniffer: its bytes, which way they last moved, and the bits set aside as noise. */
export interface SniffRow {
  key: string;
  id: number;
  ext: boolean;
  data: number[];
  /** Per byte, the last change that was not noise: +1 up, -1 down, 0 none yet. */
  dir: number[];
  /** Per byte, when that was (µs). */
  at: number[];
  /** Per byte, the bits that last changed (noise left out). */
  hot: number[];
  /** Per byte, every bit that changed since the last notch. */
  seen: number[];
  /** Per byte, the bits set aside. */
  notch: number[];
  lastTs: number;
  /** Last change that was not noise (µs), 0 when there was none. */
  lastHot: number;
}

const grow = (a: number[], n: number, v = 0) => { while (a.length < n) a.push(v); };

/** Adds frames to the rows, in place: it runs for every batch, also while the tab is closed. */
export function foldSniff(rows: Map<string, SniffRow>, frames: FrameView[]) {
  for (const f of frames) {
    if (f.rtr) continue;
    const key = keyOf(f.id, f.ext);
    let r = rows.get(key);
    if (!r) {
      r = { key, id: f.id, ext: f.ext, data: f.data, dir: [], at: [], hot: [], seen: [], notch: [], lastTs: f.ts, lastHot: 0 };
      for (const a of [r.dir, r.at, r.hot, r.seen, r.notch]) grow(a, f.data.length);
      rows.set(key, r);
      continue;
    }
    for (const a of [r.dir, r.at, r.hot, r.seen, r.notch]) grow(a, f.data.length);
    f.data.forEach((b, i) => {
      const old = r.data[i];
      if (old === undefined || old === b) return;
      const diff = old ^ b;
      r.seen[i] |= diff;
      const fresh = diff & ~r.notch[i];
      if (!fresh) return;
      r.hot[i] = fresh;
      r.dir[i] = b > old ? 1 : -1;
      r.at[i] = f.ts;
      r.lastHot = f.ts;
    });
    r.data = f.data;
    r.lastTs = f.ts;
  }
}

/** Sets aside every bit that changed so far; returns how many bits are set aside now. */
export function notchSeen(rows: Map<string, SniffRow>): number {
  let bits = 0;
  for (const r of rows.values()) {
    r.seen.forEach((s, i) => { r.notch[i] |= s; r.seen[i] = 0; r.hot[i] &= ~r.notch[i]; });
    if (r.hot.every((h) => h === 0)) r.lastHot = 0;
    for (const n of r.notch) for (let b = n; b; b &= b - 1) bits++;
  }
  return bits;
}

export function clearNotch(rows: Map<string, SniffRow>) {
  for (const r of rows.values()) { r.notch.fill(0); r.seen.fill(0); }
}
