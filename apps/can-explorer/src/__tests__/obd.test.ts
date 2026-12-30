import { describe, expect, it } from "vitest";
import { defaultItems, foldObd, noCodesText, silence, type ObdCell, type ObdPid, type ObdScan } from "../obd";

const scan = (pids: number[], more: number[] = []): ObdScan => ({
  addressing: "std", vin: null, heard: true,
  ecus: [{ ecu: 0, id: 0x7e8, name: null, pids }, { ecu: 1, id: 0x7e9, name: null, pids: more }],
});

describe("OBD-II values", () => {
  it("keeps the history of each value, and forgets misses after an answer", () => {
    let c = new Map<string, ObdCell>();
    c = foldObd(c, { ecu: 0, pid: 12, ts: 1, misses: 2 });
    expect(c.get("0.12")!.misses).toBe(2);
    c = foldObd(c, { ecu: 0, pid: 12, ts: 2, values: [800] });
    for (let i = 0; i < 1500; i++) c = foldObd(c, { ecu: 0, pid: 12, ts: 3 + i, values: [i] });
    const cell = c.get("0.12")!;
    expect([cell.misses, cell.answers, cell.series[0].length, cell.series[0][1199][1]]).toEqual([0, 1501, 1200, 1499]);
    c = foldObd(c, { ecu: 1, pid: 5, refused: "sub-function not supported" });
    expect(c.get("1.5")).toMatchObject({ refused: "sub-function not supported", answers: 0 });
    expect(foldObd(c, { stopped: true })).toBe(c);
  });
  it("ticks each useful value once, from the first unit that has it", () => {
    const known = new Map([0x0c, 0x05, 0x5b].map((p) => [p, { pid: p } as ObdPid]));
    expect([...defaultItems(scan([0x05, 0x0c], [0x0c, 0x5b]), known)]).toEqual(["0.12", "0.5", "1.91"]);
    expect(defaultItems(scan([0x03]), known).size).toBe(0);
  });
  it("tells a silent car from a silent bus", () => {
    expect(silence(true).checks.join(" ")).toMatch(/electric cars do not answer.*UDS.*Sniffer/);
    expect(silence(true).checks.join(" ")).not.toMatch(/pin 6/);
    expect(silence(false).checks.join(" ")).toMatch(/pin 6.*500 kbit/);
  });
  it("never calls an unanswered question a clean bill of health", () => {
    expect(noCodesText({ codes: [], read: [], notes: [] })).toContain("says nothing about faults");
    expect(noCodesText({ codes: [], read: ["stored"], notes: [] })).toBe("No stored codes. The car did not answer for pending and permanent codes.");
    expect(noCodesText({ codes: [], read: ["stored", "pending", "permanent"], notes: [] })).toBe("No stored, pending, permanent codes.");
  });
});
