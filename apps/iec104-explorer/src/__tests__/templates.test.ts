import { describe, it, expect } from "vitest";
import { TEMPLATES, driftStep, templateConfig, templateProblems } from "../templates";

describe("station templates", () => {
  it("are consistent: unique addresses, feedback to real points, command types", () => {
    for (const t of TEMPLATES) expect(templateProblems(t), t.id).toEqual([]);
    expect(new Set(TEMPLATES.map((t) => t.ca)).size).toBe(TEMPLATES.length);
  });

  it("become a simulator configuration in mt-iec104's field names", () => {
    const cfg = templateConfig(TEMPLATES[0], 2404);
    expect(cfg.port).toBe(2404);
    expect(cfg.points[0]).toMatchObject({ ca: 1, ioa: 1001, value: { kind: "double", value: "on" }, timeTagged: true });
    expect(cfg.controls[0]).toMatchObject({ ioa: 2001, typeId: 46, selectRequired: true, feedbackIoa: 1001 });
  });

  it("drift stays inside its limits", () => {
    const d = { step: 1, min: 0, max: 2 };
    expect(driftStep(2, d, 1)).toBe(2);
    expect(driftStep(0, d, 0)).toBe(0);
    expect(driftStep(1, d, 0.75)).toBe(1.5);
  });
});
