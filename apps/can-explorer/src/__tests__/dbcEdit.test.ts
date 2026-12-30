import { describe, expect, it } from "vitest";
import { configOf, IFACE_DEFAULTS, ifaceProblem, normalizeProfile, quietChecks } from "../can";
import { diffDbc, fromForm, newSignal, parseValues, toEdit, toForm, withField } from "../dbcEdit";
import type { DbcMessageView, DbcSignalView } from "../types";

const sig = (p: Partial<DbcSignalView> = {}): DbcSignalView => ({
  name: "Rpm", startBit: 7, length: 16, byteOrder: "motorola", valueType: "unsigned", factor: 0.25, offset: 0, min: 0, max: 16000, unit: "rpm", multiplex: "m0,2-3", mux: "m0", comment: "", values: [[0, "Off"]], ...p,
});
const msg = (p: Partial<DbcMessageView> = {}): DbcMessageView => ({ id: 0x100, ext: false, name: "Engine", size: 8, transmitter: "ECU", cycleMs: null, fd: false, brs: false, comment: "", signals: [sig()], ...p });

describe("editing a message", () => {
  it("goes through the form unchanged", () => {
    const m = toEdit(msg());
    expect(m.signals[0]).toMatchObject({ was: "Rpm", motorola: true, multiplex: "m0", values: [[0, "Off"]] });
    expect(fromForm(toForm(m))).toEqual(m);
  });
  it("says what is wrong", () => {
    const f = toForm(toEdit(msg()));
    const s = (p: object) => fromForm({ ...f, signals: [{ ...f.signals[0], ...p }] });
    expect(fromForm({ ...f, id: "x" })).toMatch(/hex/);
    expect(s({ startBit: "1.5" })).toMatch(/whole numbers/);
    expect(s({ factor: "" })).toMatch(/are numbers/);
    expect(s({ values: "Off" })).toMatch(/0=Off/);
    expect(s({ factor: "0,5", values: "-1=Low; 2=a = b;" })).toMatchObject({ signals: [{ factor: 0.5, values: [[-1, "Low"], [2, "a = b"]] }] });
    expect(parseValues("")).toEqual([]);
  });
  it("adds a found field under a free name", () => {
    const f = { startBit: 13, length: 1, motorola: false, signed: true };
    const m = withField(withField(toEdit(msg()), f), f);
    expect(m.signals.map((s) => [s.name, s.was])).toEqual([["Rpm", "Rpm"], ["NewSignal", null], ["NewSignal2", null]]);
    expect(newSignal(m, f)).toMatchObject({ startBit: 13, length: 1, valueType: "signed" });
  });
});

describe("comparing two files", () => {
  it("lists differences only", () => {
    const a = [msg(), msg({ id: 0x18fef100, ext: true, name: "T" }), msg({ id: 1, name: "Gone" })];
    const b = [msg({ size: 6, signals: [sig({ factor: 0.5 }), sig({ name: "New" })] }), msg({ id: 0x18fef100, ext: true, name: "T" }), msg({ id: 0x100, ext: true, name: "Same id, 29-bit" })];
    const d = diffDbc(a, b, "a.dbc", "b.dbc");
    expect(d.map((x) => [x.id, x.ext])).toEqual([[1, false], [0x100, false], [0x100, true]]);
    expect(d[0].changes).toEqual(["only in a.dbc"]);
    expect(d[1].changes).toEqual(["bytes: 8 → 6", "Rpm scale: ×0.25 + 0 → ×0.5 + 0", "signal New only in b.dbc"]);
    expect(diffDbc(a, a, "a", "a")).toEqual([]);
  });
});

describe("network interfaces", () => {
  it("makes their configurations", () => {
    const g = { ...IFACE_DEFAULTS, kind: "gvret" as const, tcp: true, address: " 192.168.4.1 ", gvretBus: 1 };
    expect(configOf(g)).toEqual({ kind: "gvret", port: "192.168.4.1", tcp: true, bus: 1, bitrate: 500000, listenOnly: false });
    expect(configOf({ ...g, tcp: false, port: "/dev/cu.x", keepRate: true })).toMatchObject({ port: "/dev/cu.x", bitrate: 0 });
    expect(configOf({ ...IFACE_DEFAULTS, kind: "socketcand", address: "pi", ifname: "can1" })).toEqual({ kind: "socketcand", address: "pi", bus: "can1" });
    expect(ifaceProblem(g)).toBeNull();
    expect(ifaceProblem({ ...g, address: " " })).toMatch(/address/);
    expect(ifaceProblem({ ...g, tcp: false })).toMatch(/serial port/);
    expect(ifaceProblem({ ...g, gvretBus: 2 })).toMatch(/first two buses/);
    expect(ifaceProblem({ ...g, gvretBus: 2, keepRate: true })).toBeNull();
    expect(quietChecks({ ...g, keepRate: true })[0]).toMatch(/device is set to/);
  });
  it("keeps them in profiles, and reads profiles of older versions", () => {
    const p = { ...IFACE_DEFAULTS, name: "Wi-Fi", kind: "gvret" as const, tcp: true, address: "10.0.0.2", gvretBus: 1, keepRate: true };
    expect(normalizeProfile(JSON.parse(JSON.stringify(p)))).toEqual(p);
    expect(normalizeProfile({ name: "old", kind: "slcan", port: "COM3" })).toEqual({ ...IFACE_DEFAULTS, name: "old", port: "COM3" });
  });
});
