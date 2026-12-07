import { describe, it, expect } from "vitest";
import { applyAsdu, bySourceTime, cotText, cp56ToMs, qualityNames, valueText, type Asdu, type PointRow, type SoeEntry } from "../model";

const cp56 = { ms: 30250, minute: 15, invalid: false, hour: 10, summer: false, day: 7, weekday: 1, month: 12, year: 26 };

describe("ASDUs to the point table and the event list", () => {
  it("reads a CP56Time2a as UTC or in the station's zone", () => {
    expect(cp56ToMs(cp56)).toBe(Date.UTC(2026, 11, 7, 10, 15, 30, 250));
    expect(cp56ToMs(cp56, 7 * 60)).toBe(Date.UTC(2026, 11, 7, 3, 15, 30, 250));
    expect(cp56ToMs({ ...cp56, month: 13 })).toBeNull();
    expect(cp56ToMs(null)).toBeNull();
  });

  it("names values and quality per information element", () => {
    expect(valueText({ ioa: 1, kind: "double", value: "intermediate", quality: 0, time: null })).toBe("INTERMEDIATE");
    expect(valueText({ ioa: 1, kind: "normalized", value: -16384, quality: 0, time: null })).toBe("-0.50000");
    expect(valueText({ ioa: 1, kind: "float", value: 20.399999618530273, quality: 0, time: null })).toBe("20.4");
    expect(qualityNames({ ioa: 1, kind: "float", value: 1, quality: 0x81, time: null })).toEqual(["IV", "OV"]);
    expect(qualityNames({ ioa: 1, kind: "single", value: true, quality: 0x20, time: null })).toEqual(["SB"]);
    expect(qualityNames({ ioa: 1, kind: "counter", reading: { value: 1, sequence: 0, carry: true, adjusted: false, invalid: false }, time: null })).toEqual(["CY"]);
    expect(cotText({ cause: 7, negative: true, test: false, originator: 0 })).toBe("actcon P/N");
    expect(cotText({ cause: 22, negative: false, test: true, originator: 0 })).toBe("inro2 T");
  });

  it("keeps the last value per address and returns time-tagged objects as events", () => {
    const table = new Map<string, PointRow>();
    const gi: Asdu = { typeId: 3, sequence: false, cot: { cause: 20, negative: false, test: false, originator: 0 }, ca: 1, objects: [{ ioa: 1001, kind: "double", value: "off", quality: 0, time: null }] };
    expect(applyAsdu(table, gi, 1000)).toEqual([]);
    const spont: Asdu = { ...gi, typeId: 31, cot: { ...gi.cot, cause: 3 }, objects: [{ ioa: 1001, kind: "double", value: "on", quality: 0, time: cp56 }] };
    const soe = applyAsdu(table, spont, 2000);
    expect(soe).toHaveLength(1);
    expect(soe[0].sourceMs).toBe(Date.UTC(2026, 11, 7, 10, 15, 30, 250));
    const row = table.get("1:1001")!;
    expect([row.value, row.cot, row.updates]).toEqual(["ON", "spont", 2]);
    // Commands and system information do not touch the table.
    expect(applyAsdu(table, { ...gi, typeId: 100 }, 3000)).toEqual([]);
    expect(table.size).toBe(1);
  });

  it("orders events by the station's time, untimed ones by arrival", () => {
    const e = (ioa: number, sourceMs: number | null, receivedMs: number): SoeEntry => ({ ca: 1, ioa, typeId: 31, value: "ON", quality: [], sourceMs, timeInvalid: false, receivedMs, cot: "spont" });
    expect(bySourceTime([e(1, 5000, 9000), e(2, 1000, 9100), e(3, null, 3000)]).map((x) => x.ioa)).toEqual([2, 3, 1]);
  });
});
