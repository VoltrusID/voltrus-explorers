import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: vi.fn(), LogicalSize: class {} }));

import { demoBlocks } from "../demo";
import { PM5560, templateBlocks } from "../templates";

describe("demo blocks", () => {
  it("poll the template the way the simulator lays it out, each value named with its unit", () => {
    const blocks = demoBlocks(PM5560);
    const plain = templateBlocks(PM5560);
    expect(blocks.map(({ meta: _meta, ...b }) => b)).toEqual(plain);
    const meta = blocks.flatMap((b) => b.meta ?? []);
    expect(meta.map((m) => m.name)).toEqual(PM5560.registers.map((r) => r.name));
    expect(meta[0]).toEqual({ name: "Voltage_L1N", unit: "V" });
    blocks.forEach((b) => expect(b.meta).toHaveLength(b.quantity));
  });
});
