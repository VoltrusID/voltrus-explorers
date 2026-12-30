import { frameInOf } from "./can";
import type { FrameIn } from "./types";

/** A frame sent by triggers, as typed. */
export interface RuleForm { key: string; on: boolean; name: string; id: string; data: string; fd: boolean; triggers: string; changes: string }
export interface RuleIn { key: string; frame: FrameIn; triggers: string; changes: string }

export function toRule(r: RuleForm): RuleIn | string {
  const frame = frameInOf({ id: r.id, data: r.data, fd: r.fd, brs: false, rtr: false });
  return typeof frame === "string" ? frame : { key: r.key, frame, triggers: r.triggers, changes: r.changes };
}

const KEY = "can-explorer-rules";
export const RULE_DEFAULTS: RuleForm[] = [
  { key: "example", on: false, name: "Counter every 100 ms", id: "123", data: "00 00 00 00 00 00 00 00", fd: false, triggers: "100ms", changes: "D0=D0+1" },
];

export function loadRules(storage: Pick<Storage, "getItem"> = localStorage): RuleForm[] {
  try {
    const raw: unknown = JSON.parse(storage.getItem(KEY) ?? "null");
    if (!Array.isArray(raw)) return RULE_DEFAULTS;
    const text = (v: unknown) => (typeof v === "string" ? v : "");
    return raw.filter((r) => r && typeof r === "object" && typeof r.key === "string")
      .map((r) => ({ key: r.key, on: r.on === true, name: text(r.name), id: text(r.id), data: text(r.data), fd: r.fd === true, triggers: text(r.triggers), changes: text(r.changes) }));
  } catch { return RULE_DEFAULTS; }
}
export function saveRules(l: RuleForm[], storage: Pick<Storage, "setItem"> = localStorage) {
  try { storage.setItem(KEY, JSON.stringify(l)); } catch { /* full or private */ }
}
