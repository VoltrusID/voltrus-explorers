import { describe, expect, it } from "vitest";
import { EMPTY_CUSTOM, foldUds, loadCustom, onlyReads, parseRoute, saveCustom, toCustom, type CustomForm, type UdsCell } from "../uds";

const soc: CustomForm = { ...EMPTY_CUSTOM, key: "a", name: "Charge", unit: "%", tx: "7E4", rx: "7EC", request: "22 01 01", scale: "0,5" };

describe("control unit addresses", () => {
  it("knows the usual answer identifier", () => {
    expect(parseRoute("7E4", "")).toEqual({ tx: 0x7e4, rx: 0x7ec, ext: false });
    expect(parseRoute("18DA10F1", "")).toEqual({ tx: 0x18da10f1, rx: 0x18daf110, ext: true });
    expect(parseRoute("79B", "7BB")).toEqual({ tx: 0x79b, rx: 0x7bb, ext: false });
    expect(parseRoute("18FF0001", "")).toMatch(/answer ID too/);
    expect(parseRoute("7E4", "18DAF110")).toMatch(/11-bit, or both/);
    expect(parseRoute("xyz", "")).toMatch(/^Request ID/);
  });
});

describe("custom values", () => {
  it("reads the form", () => {
    expect(toCustom(soc)).toEqual({ key: "a", route: { tx: 0x7e4, rx: 0x7ec, ext: false }, request: [0x22, 1, 1], byte: 0, length: 1, littleEndian: false, signed: false, scale: 0.5, offset: 0 });
    for (const bad of [{ name: " " }, { request: "" }, { request: "2" }, { byte: "-1" }, { byte: "1.5" }, { length: "5" }, { scale: "" }, { offset: "x" }]) {
      expect(typeof toCustom({ ...soc, ...bad }), JSON.stringify(bad)).toBe("string");
    }
  });
  it("saves and loads, and drops what is broken", () => {
    let store = "";
    const s = { getItem: () => store, setItem: (_: string, v: string) => { store = v; } };
    saveCustom([soc, { ...soc, key: "b", request: "" }], s);
    expect(loadCustom(s)).toEqual([soc]);
    for (const junk of ["{", "null", "[1,null,{}]", '[{"key":"x","tx":5}]']) { store = junk; expect(loadCustom(s)).toEqual([]); }
  });
  it("shows a problem until the next value", () => {
    let c = new Map<string, UdsCell>();
    c = foldUds(c, { key: "a", problem: "no answer" });
    expect(c.get("a")!.problem).toBe("no answer");
    c = foldUds(c, { key: "a", ts: 5, value: 0 });
    expect(c.get("a")).toEqual({ points: [[5, 0]] });
  });
});

describe("requests that can change a unit", () => {
  it("lets only reading services through", () => {
    for (const r of [[0x22, 1, 1], [0x19, 2], [0x10, 3], [0x3e, 0], [0x21, 1]]) expect(onlyReads(r)).toBe(true);
    for (const r of [[0x10, 2], [0x10], [0x11, 1], [0x14], [0x27, 1], [0x2e], [0x31], [0x34], [0xba], [0x04]]) expect(onlyReads(r)).toBe(false);
  });
});
