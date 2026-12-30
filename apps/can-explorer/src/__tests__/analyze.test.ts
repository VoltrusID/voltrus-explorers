import { describe, expect, it } from "vitest";
import { bitText, changeText, comparisonCsv, dbcSnippet, keyNum, signalAt, signalBits, type Comparison } from "../analyze";
import { clearNotch, foldSniff, notchSeen, type SniffRow } from "../sniff";
import type { DbcView, FrameView } from "../types";

const frame = (ts: number, data: number[], id = 0x165): FrameView => ({ ts, dir: "rx", id, ext: false, rtr: false, fd: false, brs: false, dlc: data.length, data });

describe("sniffer", () => {
  it("lights up what changes, and stays quiet about noise", () => {
    const rows = new Map<string, SniffRow>();
    foldSniff(rows, [frame(1, [0x10, 0]), frame(2, [0x11, 0])]);
    const r = rows.get("s357")!;
    expect([r.dir[0], r.at[0], r.hot[0], r.lastHot]).toEqual([1, 2, 1, 2]);
    expect(notchSeen(rows)).toBe(1);
    expect(r.lastHot).toBe(0);
    foldSniff(rows, [frame(3, [0x10, 0])]);
    expect(r.lastHot).toBe(0);
    foldSniff(rows, [frame(4, [0x30, 0x80])]);
    expect([r.hot[0], r.hot[1], r.lastHot]).toEqual([0x20, 0x80, 4]);
    foldSniff(rows, [frame(5, [0x30, 0])]);
    expect(r.dir[1]).toBe(-1);
    clearNotch(rows);
    foldSniff(rows, [frame(6, [0x31, 0])]);
    expect(r.hot[0]).toBe(1);
  });
  it("takes frames whose length changes", () => {
    const rows = new Map<string, SniffRow>();
    foldSniff(rows, [frame(1, []), frame(2, [1, 2, 3]), frame(3, [1]), frame(4, [2])]);
    expect(rows.get("s357")!.data).toEqual([2]);
    expect(rows.get("s357")!.dir[0]).toBe(1);
  });
});

describe("analysis texts", () => {
  it("describes bits from both sides", () => {
    expect(bitText(21)).toBe("byte 2, bit 5");
    expect(changeText({ bit: 0, change: "flips", onA: 1, onB: 0 })).toBe("always 1 in A, always 0 in B");
    expect(changeText({ bit: 0, change: "movesInA", onA: 0.1, onB: 0 })).toBe("always 0 in B, but 1 in 10% of A");
    expect(changeText({ bit: 0, change: "movesInA", onA: 0.998, onB: 1 })).toBe("always 1 in B, but 0 in <1% of A");
    expect(changeText({ bit: 0, change: "movesInB", onA: 1, onB: 0.25 })).toBe("always 1 in A, but 0 in 75% of B");
    expect(changeText({ bit: 0, change: "leans", onA: 0.95, onB: 0.001 })).toBe("1 in 95% of A and <1% of B");
  });
  it("numbers signal bits as DBC files do", () => {
    expect(signalBits({ startBit: 8, length: 4, byteOrder: "intel" })).toEqual([8, 9, 10, 11]);
    expect(signalBits({ startBit: 1, length: 4, byteOrder: "motorola" })).toEqual([1, 0, 15, 14]);
    const dbc = { messages: [{ id: 1, ext: false, signals: [{ name: "Speed", startBit: 7, length: 16, byteOrder: "motorola" }] }] } as unknown as DbcView;
    expect([signalAt(dbc, 1, false, 15), signalAt(dbc, 1, false, 16), signalAt(dbc, 1, true, 7), signalAt(null, 1, false, 7)]).toEqual(["Speed", null, null, null]);
  });
  it("writes DBC lines with 29-bit identifiers marked", () => {
    expect(keyNum(0x18fef100, true)).toBe(0x98fef100);
    expect(dbcSnippet(0x18fef100, true, 8, { startBit: 7, length: 16, motorola: true, signed: true })).toBe(
      `BO_ 2566844672 MSG_18FEF100: 8 Vector__XXX\n SG_ Signal_7 : 7|16@0- (1,0) [0|0] "" Vector__XXX\n`);
  });
  it("saves a comparison as CSV", () => {
    const c: Comparison = {
      framesA: 1, framesB: 1, idsA: 2, idsB: 1, same: 0, onlyA: [{ id: 2, ext: false, count: 5 }], onlyB: [],
      changed: [{ id: 0x165, ext: false, countA: 1, countB: 1, score: 1, bytes: [], bits: [{ bit: 4, change: "flips", onA: 1, onB: 0 }] }],
    };
    expect(comparisonCsv(c).split("\n").slice(1, 3)).toEqual(["002,only in A,,5 frames,", '165,both,4,"always 1 in A, always 0 in B",1.00']);
  });
});

describe("identifier list of the save dialog", () => {
  it("reads 11-bit and 29-bit identifiers", async () => {
    (globalThis as { window?: unknown }).window ??= globalThis;
    const { parseKeys } = await import("../AnalyzeView");
    expect(parseKeys("7E8, 18FEF100 0x00000123")).toEqual([0x7e8, 0x98fef100, 0x80000123]);
    expect(parseKeys("")).toEqual([]);
    expect(parseKeys("7E8, brake")).toBe("Not an identifier: brake");
  });
});
