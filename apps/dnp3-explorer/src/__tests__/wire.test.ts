import { describe, it, expect } from "vitest";
import { appendCapped, bySourceTime, clockTime, eventPointName, eventValueText, flagsText, type SoeEntry } from "../wire";

const entry = (over: Partial<SoeEntry>): SoeEntry => ({
  group: 30, variation: 7, index: 0, value: 1, flags: [], time: null, receivedMs: 0, ...over,
});

describe("wire helpers", () => {
  it("keeps only the newest items past the limit", () => {
    expect(appendCapped([1, 2, 3], [4, 5], 4)).toEqual([2, 3, 4, 5]);
    const list = [1];
    expect(appendCapped(list, [])).toBe(list);
  });

  it("orders events by the outstation's time stamp, not by arrival", () => {
    const late = entry({ index: 1, time: 1_000, receivedMs: 9_000 });
    const early = entry({ index: 2, time: 500, receivedMs: 9_500 });
    const untimed = entry({ index: 3, time: null, receivedMs: 800 });
    expect(bySourceTime([late, early, untimed]).map((e) => e.index)).toEqual([2, 3, 1]);
  });

  it("names events after the configured point and shows binary states as ON/OFF", () => {
    const points = [{ name: "Breaker", group: 1, variation: 2, index: 4 }];
    expect(eventPointName({ group: 1, index: 4 }, points)).toBe("Breaker");
    expect(eventPointName({ group: 30, index: 4 }, points)).toBe("g30 4");
    expect(eventValueText({ group: 1, value: 1 })).toBe("ON");
    expect(eventValueText({ group: 30, value: 12.25 })).toBe("12.250");
    expect(eventValueText({ group: 20, value: 42 })).toBe("42");
  });

  it("formats times with milliseconds and flags as names", () => {
    expect(clockTime(null)).toBe("–");
    expect(clockTime(new Date(2026, 0, 1, 9, 5, 7, 42).getTime())).toBe("09:05:07.042");
    expect(flagsText({ flags: 1, flagNames: [] })).toBe("OK");
    expect(flagsText({ flags: 4, flagNames: ["OFFLINE", "COMM_LOST"] })).toBe("OFFLINE COMM_LOST");
    expect(flagsText({ flags: null, flagNames: [] })).toBe("");
  });
});
