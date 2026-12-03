import { describe, it, expect } from "vitest";
import {
  PRESETS, findPreset, presetToBlocks, wireRegister, formatScaled, encodeValue, createPresetSim, stepPresetSim, simImage,
  type DevicePreset,
} from "../presets";
import { buildReadPlan, validateBlock, valueName } from "../helpers";
import { buildTableRows } from "../utils/rows";

const preset = (over: Partial<DevicePreset> = {}): DevicePreset => ({
  id: "t/x", vendor: "T", model: "X", category: "meter", protocol: "Modbus RTU", summary: "", wordOrder: "big",
  addressing: { printed: "zero-based" }, source: { title: "t" }, confidence: "documented", confidenceNote: "", featured: [],
  registers: [], ...over,
});

describe("generated presets", () => {
  it("ships DSE7320 MKII, Solis and PM5560 from the landing maps", () => {
    expect(PRESETS.map((p) => p.id)).toEqual([
      "deep-sea-electronics/dse7320-mkii", "solis/inverter-modbus-protocol", "schneider-electric/pm5560",
    ]);
  });
  it("keeps the DSE7320 MKII marked as inferred, with the caveat text", () => {
    const dse = findPreset("deep-sea-electronics/dse7320-mkii")!;
    expect(dse.confidence).toBe("inferred");
    expect(dse.confidenceNote).toMatch(/not a confirmed DSE7320 MKII table/);
    expect(dse.summary).toMatch(/inference/);
  });
  it("produces only valid blocks for every preset, whole and key values", () => {
    for (const p of PRESETS) for (const featuredOnly of [false, true]) {
      const { blocks } = presetToBlocks(p, { featuredOnly });
      expect(blocks.length).toBeGreaterThan(0);
      for (const b of blocks) {
        expect(validateBlock(b)).toBeNull();
        expect(b.meta).toHaveLength(b.quantity);
      }
    }
  });
  it("key values cover every featured register", () => {
    for (const p of PRESETS) {
      const names = new Set(presetToBlocks(p, { featuredOnly: true }).blocks.flatMap((b) => b.meta!.map((m) => m.name)));
      for (const f of p.featured) expect(names.has(f)).toBe(true);
    }
  });
});

describe("addressing", () => {
  const reg = { address: 3000, name: "A", type: "float32" };
  it("uses zero-based numbers as is", () => {
    expect(wireRegister(preset(), reg)).toMatchObject({ address: 3000, area: "holding" });
  });
  it("subtracts one for one-based maps (PM5560)", () => {
    expect(wireRegister(preset({ addressing: { printed: "one-based" } }), reg)).toMatchObject({ address: 2999 });
    const pm = presetToBlocks(findPreset("schneider-electric/pm5560")!, { featuredOnly: true }).blocks;
    expect(pm.find((b) => b.meta!.some((m) => m.name === "Current_A"))!.address).toBe(2999);
  });
  it("strips the Modicon prefix and picks the table", () => {
    const p = preset({ addressing: { printed: "modicon" } });
    expect(wireRegister(p, { address: 40011, name: "H", type: "uint16" })).toMatchObject({ address: 10, area: "holding" });
    expect(wireRegister(p, { address: 30011, name: "I", type: "uint16" })).toMatchObject({ address: 10, area: "input" });
    expect(typeof wireRegister(p, { address: 12, name: "Z", type: "uint16" })).toBe("string");
  });
  it("honours an explicit area (Solis input registers)", () => {
    expect(wireRegister(preset(), { address: 3004, name: "P", type: "int32", area: "input" })).toMatchObject({ area: "input" });
  });
  it("rejects types the poller can not read and reports them", () => {
    expect(typeof wireRegister(preset(), { address: 1, name: "S", type: "string", words: 20 })).toBe("string");
    const load = presetToBlocks(preset({ registers: [{ address: 1, name: "S", type: "string", words: 20 }, { address: 5, name: "E", type: "int64" }, { address: 9, name: "U", type: "uint16" }] }));
    expect(load.skipped.map((s) => s.name)).toEqual(["S", "E"]);
    expect(load.blocks).toHaveLength(1);
  });
});

describe("blocks and metadata", () => {
  const p = preset({
    registers: [
      { address: 10, name: "V1", type: "uint16", scale: 0.1, unit: "V" },
      { address: 11, name: "V2", type: "uint16", scale: 0.1, unit: "V" },
      { address: 12, name: "P", type: "int32", unit: "W" },
      { address: 20, name: "F", type: "uint16", scale: 0.01, unit: "Hz" },
      { address: 21, name: "F", type: "uint16" },
    ],
  });
  it("merges neighbouring registers of one type and splits on gaps and type changes", () => {
    const { blocks } = presetToBlocks(p);
    expect(blocks.map((b) => [b.address, b.quantity, b.type])).toEqual([[10, 2, "uint16"], [12, 1, "int32"], [20, 2, "uint16"]]);
  });
  it("carries name, unit and scale per value, and makes duplicate names unique", () => {
    const { blocks } = presetToBlocks(p);
    expect(blocks[0].meta).toEqual([{ name: "V1", unit: "V", scale: 0.1 }, { name: "V2", unit: "V", scale: 0.1 }]);
    expect(valueName(blocks[0], 1)).toBe("V2");
    expect(blocks[2].meta!.map((m) => m.name)).toEqual(["F", "F_holding_21"]);
  });
  it("reports the word order only when the map states one", () => {
    expect(presetToBlocks(p).endianness).toBe("big");
    expect(presetToBlocks(preset({ wordOrder: "little" })).endianness).toBe("little");
    expect(presetToBlocks(preset({ wordOrder: "unspecified" })).endianness).toBeNull();
  });
  it("names the polled tags after the registers", () => {
    const plan = buildReadPlan(presetToBlocks(p).blocks);
    expect(plan.tags.map((t) => [t.name, t.address, t.type])).toEqual([
      ["V1", 10, "uint16"], ["V2", 11, "uint16"], ["P", 12, "int32"], ["F", 20, "uint16"], ["F_holding_21", 21, "uint16"],
    ]);
  });
});

describe("scaled display", () => {
  it("shows raw x scale with the unit at the scale's precision", () => {
    expect(formatScaled(2304, "uint16", { name: "V", unit: "V", scale: 0.1 })).toBe("230.4 V");
    expect(formatScaled(5001, "uint16", { name: "f", unit: "Hz", scale: 0.01 })).toBe("50.01 Hz");
    expect(formatScaled(3, "uint16", { name: "n" })).toBe("3");
    expect(formatScaled(-905, "int16", { name: "pf", scale: 0.001 })).toBe("-0.905");
    expect(formatScaled(95.25, "float32", { name: "kW", unit: "kW" })).toBe("95.250 kW");
  });
  it("builds named, scaled table rows from polled raw values", () => {
    const { blocks } = presetToBlocks(preset({ registers: [{ address: 10, name: "Gen_V", type: "uint16", scale: 0.1, unit: "V" }] }));
    const plan = buildReadPlan(blocks);
    const rows = buildTableRows(blocks, plan, [2304], { useOneBased: false, displayFormat: "dec" });
    expect(rows[0]).toMatchObject({ name: "Gen_V", value: "230.4 V", rawValue: 2304 });
    // other formats still show the register bits
    expect(buildTableRows(blocks, plan, [2304], { useOneBased: false, displayFormat: "hex" })[0].value).toBe("0x0900");
  });
});

describe("word order and encoding", () => {
  it("writes the high word first for big, last for little", () => {
    expect(encodeValue(0x12345, "uint32", 1, "big")).toEqual([0x0001, 0x2345]);
    expect(encodeValue(0x12345, "uint32", 1, "little")).toEqual([0x2345, 0x0001]);
  });
  it("applies the scale before storing", () => {
    expect(encodeValue(230.4, "uint16", 0.1, "big")).toEqual([2304]);
    expect(encodeValue(81500, "int32", 1, "big")).toEqual([1, 0x3e5c]);
    expect(encodeValue(-1.5, "int16", 0.1, "big")).toEqual([0xfff1]);
  });
  it("encodes float32 as IEEE 754 words", () => {
    expect(encodeValue(1, "float32", 1, "big")).toEqual([0x3f80, 0]);
    expect(encodeValue(1, "float32", 1, "little")).toEqual([0, 0x3f80]);
  });
  it("clamps instead of wrapping", () => {
    expect(encodeValue(-5, "uint16", 1, "big")).toEqual([0]);
    expect(encodeValue(1e9, "uint16", 1, "big")).toEqual([0xffff]);
  });
});

describe("simulated device", () => {
  const dse = findPreset("deep-sea-electronics/dse7320-mkii")!;
  it("answers the preset's addresses with scaled words", () => {
    const sim = createPresetSim(dse)!;
    const image = new Map(simImage(sim));
    // Gen_Voltage_L1_N: uint32 at 1032, 0.1 V steps, high word first
    expect(image.get(1032)).toBe(0);
    expect(image.get(1033)).toBe(2304);
    // Gen_Frequency: uint16 at 1031, 0.1 Hz
    expect(image.get(1031)).toBe(500);
    // Gen_Total_Watts: int32 at 1536
    expect(((image.get(1536)! << 16) | image.get(1537)!)).toBe(81500);
  });
  it("is readable back through the same blocks the preset loads", () => {
    const sim = createPresetSim(dse)!;
    const image = new Map(simImage(sim));
    const { blocks } = presetToBlocks(dse, { featuredOnly: true });
    const volts = blocks.find((b) => b.meta!.some((m) => m.name === "Gen_Voltage_L1_N"))!;
    const i = volts.meta!.findIndex((m) => m.name === "Gen_Voltage_L1_N");
    const at = volts.address + i * 2;
    const raw = ((image.get(at)! << 16) | image.get(at + 1)!) >>> 0;
    expect(formatScaled(raw, volts.type, volts.meta![i])).toBe("230.4 V");
  });
  it("walks deterministically, within limits, and counters keep counting", () => {
    const a = stepPresetSim(createPresetSim(dse, 7)!, 1);
    const b = stepPresetSim(createPresetSim(dse, 7)!, 1);
    expect(simImage(a)).toEqual(simImage(b));
    let s = createPresetSim(dse)!;
    for (let i = 0; i < 500; i++) s = stepPresetSim(s, 1);
    const speed = s.items.find((it) => it.wire.reg.name === "Engine_Speed")!;
    expect(speed.value).toBeGreaterThanOrEqual(1488);
    expect(speed.value).toBeLessThanOrEqual(1512);
    const run = s.items.find((it) => it.wire.reg.name === "Engine_Run_Time")!;
    expect(run.value).toBe(3 * 3600 + 1260 + 500);
  });
  it("only simulates read-only registers and sizes the slave for the highest word", () => {
    for (const p of PRESETS) {
      const sim = createPresetSim(p)!;
      expect(sim).not.toBeNull();
      for (const it of sim.items) expect(it.wire.reg.access ?? "R").toContain("R");
      for (const [addr] of simImage(sim)) expect(addr).toBeLessThan(sim.registerCount);
    }
  });
});
