// @ts-expect-error The app has no Node types; the tests run under Node.
import { createContext, runInContext } from "node:vm";
import { describe, expect, it, vi } from "vitest";
import { groupParts, trimPart } from "../analyze";
import { cellBytes, durationText, FUZZ_DEFAULTS, nextCell, toPlan } from "../fuzz";
import { loadRules, RULE_DEFAULTS, saveRules, toRule } from "../rules";
import { EXAMPLE, loadScripts, QUEUE_MAX, Runner, saveScripts, WORKER_SOURCE, type FromScript, type Host } from "../script";

/** The worker's source in a bare context, with what it posts. */
function worker() {
  const out: FromScript[] = [];
  const g: Record<string, unknown> = { postMessage: (m: FromScript) => out.push(m), addEventListener: () => {}, setInterval, clearInterval, fetch: () => "internet", importScripts: () => {} };
  g.self = g;
  createContext(g);
  runInContext(WORKER_SOURCE, g);
  return { out, tell: (data: unknown) => (g.onmessage as (e: { data: unknown }) => void)({ data }) };
}

describe("scripts", () => {
  it("runs a SavvyCAN script: setup, filters, ticks and parameters", async () => {
    vi.useFakeTimers();
    try {
      const w = worker();
      w.tell({ start: `var count = 10;
        function setup () { host.log("Example script 1.0"); host.setTickInterval(1000); host.addParameter("count");
          can.sendFrame(0, 0x7E0, 8, [0x0d, 1, 0, 0]); can.setFilter(0x100, 0x700, 0); }
        function gotCANFrame (bus, id, len, data) { host.log("Bus: " + bus + " id: " + id.toString(16) + " " + len + " " + data[1]); }
        function tick() { count++; }` });
      expect(w.out).toEqual([{ log: "Example script 1.0" }, { send: { id: 0x7e0, ext: false, fd: false, brs: false, data: [13, 1, 0, 0, 0, 0, 0, 0] } }, { params: { count: 10 } }]);
      w.out.length = 0;
      w.tell({ frames: [[0x123, [1, 2]], [0x200, [3]], [0x1ff, [4, 5]]] });
      expect(w.out).toEqual([{ log: "Bus: 0 id: 123 2 2" }, { log: "Bus: 0 id: 1ff 2 5" }]);
      vi.advanceTimersByTime(2100);
      expect(w.out[w.out.length - 1]).toEqual({ params: { count: 12 } });
      w.tell({ set: ["count", 50] });
      w.tell({ set: ["host", 1] });
      vi.advanceTimersByTime(300);
      expect(w.out[w.out.length - 1]).toEqual({ params: { count: 50 } });
    } finally { vi.useRealTimers(); }
  });
  it("pads CAN FD frames, and reports mistakes instead of dying", () => {
    const w = worker();
    w.tell({ start: `can.setFilter(0, 0, 0); can.sendFDFrame(0, 0x18FEF100, 9, [1], true); function gotCommFrame(b, id) { if (id === 1) can.sendFrame(1, 5, 1, [0]); if (id === 2) can.sendFrame(0, 5, 9, []); if (id === 3) isotp.setFilter(1, 1, 0); if (id === 4) host.log(typeof fetch + typeof importScripts); }` });
    expect(w.out[0].send).toEqual({ id: 0x18fef100, ext: true, fd: true, brs: true, data: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] });
    w.tell({ frames: [[1, []], [2, []], [3, []], [4, []]] });
    expect(w.out.slice(1).map((m) => m.error ?? m.log)).toEqual([expect.stringContaining("use bus 0"), expect.stringContaining("at most 8"), expect.stringContaining("uds.request"), "undefinedundefined"]);
    w.tell({ start: "function (" });
    expect(w.out[w.out.length - 1].error).toMatch(/SyntaxError/);
  });
  it("waits for UDS answers", async () => {
    const w = worker();
    w.tell({ start: `(async () => { const a = await uds.request(0x7E4, 0x7EC, [0x22, 1, 1]); host.log(a.join()); try { await uds.request(1, 2, [0x22]); } catch (e) { host.log(e.message); } })()` });
    expect(w.out[0].uds).toEqual([1, 0x7e4, 0x7ec, [0x22, 1, 1]]);
    w.tell({ answer: [1, [0x62, 1, 1, 9], null] });
    await new Promise((r) => setTimeout(r, 5));
    w.tell({ answer: [2, [], "no answer"] });
    await new Promise((r) => setTimeout(r, 5));
    expect(w.out.filter((m) => m.log).map((m) => m.log)).toEqual(["98,1,1,9", "no answer"]);
  });
  it("runs the example that new scripts start with", () => {
    const w = worker();
    w.tell({ start: EXAMPLE });
    w.tell({ frames: Array.from({ length: 20 }, (_, i) => [0x410, [i]]) });
    expect(w.out.filter((m) => m.send).map((m) => m.send!.data)).toEqual([[10, 9], [20, 19]]);
  });

  const host = (over: Partial<Host> = {}) => {
    const log: string[] = [];
    const h = { send: async () => {}, uds: async () => [], log: (t: string) => { log.push(t); }, params: () => {}, ended: vi.fn(), ...over };
    const w = { postMessage: vi.fn(), terminate: vi.fn(), onmessage: null as Worker["onmessage"] };
    const r = new Runner(w, h, "code");
    return { r, w, h, log, say: (m: FromScript) => (w.onmessage as unknown as (e: { data: FromScript }) => void)({ data: m }) };
  };
  it("sends in order, and stops a script that floods the bus", async () => {
    const sent: number[] = [];
    const a = host({ send: async (f) => { sent.push(f.id); } });
    for (let id = 0; id < 5; id++) a.say({ send: { id, ext: false, fd: false, brs: false, data: [] } });
    await new Promise((r) => setTimeout(r, 5));
    expect(sent).toEqual([0, 1, 2, 3, 4]);
    const b = host({ send: () => new Promise(() => {}) });
    for (let i = 0; i < QUEUE_MAX + 5; i++) b.say({ send: { id: 1, ext: false, fd: false, brs: false, data: [] } });
    expect(b.w.terminate).toHaveBeenCalledTimes(1);
    expect(b.h.ended).toHaveBeenCalledTimes(1);
    expect(b.log[0]).toMatch(/faster than the bus/);
  });
  it("stops after many errors", () => {
    const a = host();
    for (let i = 0; i < 30; i++) a.say({ error: "x" });
    expect(a.log.length).toBe(21);
    expect(a.w.terminate).toHaveBeenCalledTimes(1);
  });
  it("keeps scripts", () => {
    let v: string | null = null;
    const s = { getItem: () => v, setItem: (_: string, x: string) => { v = x; } };
    expect(loadScripts(s)[0].code).toBe(EXAMPLE);
    saveScripts([], s);
    expect(loadScripts(s)).toEqual([]);
    v = '[{"key":1},{"key":"a","name":"n","code":"c","x":1}]';
    expect(loadScripts(s)).toEqual([{ key: "a", name: "n", code: "c" }]);
  });
});

describe("fuzzing", () => {
  it("turns the grid into data and mask", () => {
    const cells = [...FUZZ_DEFAULTS.cells];
    cells.splice(0, 8, 1, 0, 0, 0, 0, 0, 0, "f");
    expect(cellBytes(cells, 2)).toEqual({ data: [0x01, 0], mask: [0x80, 0xff] });
    expect([nextCell("f"), nextCell(0), nextCell(1)]).toEqual([0, 1, "f"]);
  });
  it("makes plans", () => {
    expect(toPlan({ ...FUZZ_DEFAULTS, length: 1 }, 5)).toEqual({ from: 0x100, to: 0x1ff, ext: false, ids: [], randomIds: false, data: [0], mask: [255], bits: "random", seed: 5 });
    expect(toPlan({ ...FUZZ_DEFAULTS, useList: true, ids: "165, 200" }, 5)).toMatchObject({ ids: [0x165, 0x200] });
    expect(toPlan({ ...FUZZ_DEFAULTS, useList: true, ids: "165 18FEF100" }, 5)).toMatch(/only 11-bit/);
    expect(toPlan({ ...FUZZ_DEFAULTS, useList: true, ids: " " }, 5)).toMatch(/at least one/);
    expect(toPlan({ ...FUZZ_DEFAULTS, from: "zz" }, 5)).toMatch(/hex/);
    expect([durationText(100, 100), durationText(60000, 100), durationText(2 ** 60, 100)]).toEqual(["about 1 s", "about 10 min", "practically forever"]);
  });
});

describe("rules", () => {
  it("reads and keeps them", () => {
    expect(toRule(RULE_DEFAULTS[0])).toMatchObject({ key: "example", triggers: "100ms", frame: { id: 0x123, ext: false } });
    expect(typeof toRule({ ...RULE_DEFAULTS[0], data: "0" })).toBe("string");
    let v: string | null = null;
    const s = { getItem: () => v, setItem: (_: string, x: string) => { v = x; } };
    expect(loadRules(s)).toEqual(RULE_DEFAULTS);
    saveRules([{ ...RULE_DEFAULTS[0], on: true }], s);
    expect(loadRules(s)[0].on).toBe(true);
    v = '[null,{"key":"k"}]';
    expect(loadRules(s)).toEqual([{ key: "k", on: false, name: "", id: "", data: "", fd: false, triggers: "", changes: "" }]);
  });
});

describe("parts between markers", () => {
  it("groups by name, and trims only long ones", () => {
    const p = (text: string, a: number, b: number) => ({ text, fromTs: a * 1e6, toTs: b * 1e6, frames: 10 });
    const g = groupParts([p("", 0, 5), p("on", 5, 10), p("off", 10, 15), p("on", 15, 16)]);
    expect(g.map((x) => [x.text, x.parts.length, x.seconds, x.frames])).toEqual([["", 1, 5, 10], ["on", 2, 6, 20], ["off", 1, 5, 10]]);
    expect(trimPart(p("on", 5, 10), 0.5)).toMatchObject({ fromTs: 5.5e6, toTs: 9.5e6 });
    expect(trimPart(p("on", 15, 16), 0.5)).toMatchObject({ fromTs: 15e6, toTs: 16e6 });
  });
});
