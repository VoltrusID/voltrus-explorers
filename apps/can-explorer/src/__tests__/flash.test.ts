import { describe, expect, it } from "vitest";
import { cansendText, configOf, IFACE_DEFAULTS, ifaceProblem, loadProfiles, saveProfiles } from "../can";
import { EMPTY_PLAN, loadPlan, savePlan, toPlan } from "../flash";

const route = { tx: 0x7e4, rx: 0x7ec, ext: false };

describe("upload plans", () => {
  it("reads what was typed", () => {
    const p = toPlan({ ...EMPTY_PLAN, security: "11", before: "31 01 FF 00 44 ADDR SIZE\n\n 2E F1 5A 01 ", blockSize: "256" }, route);
    expect(p).toMatchObject({ session: 2, security: 0x11, before: ["31 01 FF 00 44 ADDR SIZE", "2E F1 5A 01"], after: [], blockSize: 256, addressBytes: 4 });
  });
  it("says what is wrong", () => {
    for (const bad of [{ security: "02" }, { security: "xx" }, { addressBytes: "5" }, { blockSize: "-1" }, { dataFormat: "" }, { after: "31 0" }, { first: "ERASE" }]) {
      expect(typeof toPlan({ ...EMPTY_PLAN, ...bad }, route)).toBe("string");
    }
  });
  it("keeps the settings", () => {
    let v: string | null = null;
    const s = { getItem: () => v, setItem: (_: string, x: string) => { v = x; } };
    savePlan({ ...EMPTY_PLAN, session: 3, first: "10 03" }, s);
    expect(loadPlan(s)).toEqual({ ...EMPTY_PLAN, session: 3, first: "10 03" });
    v = '{"session":"x","reset":false}';
    expect(loadPlan(s)).toEqual({ ...EMPTY_PLAN, reset: false });
    v = "null";
    expect(loadPlan(s)).toEqual(EMPTY_PLAN);
  });
});

describe("MQTT and FlexRay connections", () => {
  it("never saves a password", () => {
    let v = "[]";
    const s = { getItem: () => v, setItem: (_: string, x: string) => { v = x; } };
    const f = { ...IFACE_DEFAULTS, kind: "mqtt" as const, address: "broker", topic: "car", user: "me", password: "secret", tls: true };
    expect(configOf(f)).toEqual({ kind: "mqtt", address: "broker", tls: true, topic: "car", user: "me", password: "secret" });
    saveProfiles([{ ...f, name: "x" }], s);
    expect(v).not.toContain("secret");
    expect(loadProfiles(s)[0]).toMatchObject({ kind: "mqtt", topic: "car", user: "me", password: "", tls: true });
    expect(ifaceProblem({ ...f, topic: "car/#" })).toMatch(/topic/);
    expect(ifaceProblem(f)).toBeNull();
  });
  it("writes FlexRay frames as the backend reads them", () => {
    expect(cansendText({ id: 0x48, ext: false, rtr: false, fd: false, brs: false, data: [1, 0xab], flexray: { cycle: 10, null: true, crcError: false } })).toBe("048#FR10A01AB");
    expect(configOf({ ...IFACE_DEFAULTS, kind: "flexray", channel: 2 })).toEqual({ kind: "flexray", device: null, channel: 1 });
  });
});
