import { describe, it, expect } from "vitest";
import { parseTagsCsv, tagsToCsv, type Tag } from "../tags";

const TAGS: Tag[] = [
  { name: "CB, feeder 1", ca: 1, ioa: 1001, type: 31, unit: "", description: 'says "closed"', group: 1 },
  { name: "P", ca: 1, ioa: 3001, type: 36, unit: "MW", description: "", group: 2 },
];

describe("tag list CSV", () => {
  it("round-trips with quoting", () => {
    expect(parseTagsCsv(tagsToCsv(TAGS))).toEqual({ tags: TAGS, errors: [] });
  });

  it("finds columns by header and fills the optional ones", () => {
    const { tags, errors } = parseTagsCsv("﻿IOA,Name,CA\r\n3001,P,1\r\n");
    expect(errors).toEqual([]);
    expect(tags).toEqual([{ name: "P", ca: 1, ioa: 3001, type: 0, unit: "", description: "", group: 0 }]);
  });

  it("reports bad and duplicate lines and keeps the good ones", () => {
    const { tags, errors } = parseTagsCsv("name,ca,ioa\nA,1,10\nB,1,10\nC,70000,1\n,1,2\nD,1,16777216\n");
    expect(tags.map((t) => t.name)).toEqual(["A"]);
    expect(errors).toHaveLength(4);
    expect(parseTagsCsv("name,ioa\nA,1\n").errors[0]).toContain('Missing column "ca"');
  });
});
