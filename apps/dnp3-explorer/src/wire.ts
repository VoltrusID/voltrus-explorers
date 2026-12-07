// What the master and the simulated outstation put on the wire, and what polls report beyond
// values: the frame log, the sequence of events and the internal indications.

import type { Dnp3Point } from "./points";

/** One application fragment or link frame (`dnp3-frame` event from the backend). */
export interface FrameEvent {
  /** "master" or "outstation": which side of the app saw it. */
  side: "master" | "outstation";
  atMs: number;
  /** Sent by that side. */
  sent: boolean;
  /** Octets on the wire, link headers and CRCs included. */
  octets: number;
  /** Application fragment in hex; empty for link-layer service frames. */
  hex: string;
  summary: string;
}

/** One event a poll carried (`dnp3-poll` event from the backend). */
export interface SoeEntry {
  group: number;
  variation: number;
  index: number;
  value: number;
  flags: string[];
  /** Time stamp the outstation gave the event (ms since the Unix epoch), if any. */
  time: number | null;
  /** When the master received it. */
  receivedMs: number;
}

export interface PollEvent {
  iin: string[];
  events: SoeEntry[];
  issues: string[];
}

/** A configured point as the poll reported it (`read_tags` result). */
export interface PointReading {
  point: Dnp3Point & { scale?: number };
  value: number | null;
  variation: number | null;
  flags: number | null;
  flagNames: string[];
  eventTime: number | null;
}

/** Most frames and events kept in memory. */
export const WIRE_LIMIT = 2000;

/** Append `items` to `list`, keeping the newest `limit`. */
export function appendCapped<T>(list: T[], items: T[], limit = WIRE_LIMIT): T[] {
  if (items.length === 0) return list;
  const next = list.concat(items);
  return next.length > limit ? next.slice(next.length - limit) : next;
}

/** `HH:MM:SS.mmm` in local time, or "–" when unknown. */
export function clockTime(ms: number | null | undefined): string {
  if (ms == null) return "–";
  const d = new Date(ms);
  const pad = (n: number, w = 2) => String(n).padStart(w, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(d.getMilliseconds(), 3)}`;
}

/** Name of the configured point an event belongs to, else `g<group> <index>`. */
export function eventPointName(entry: Pick<SoeEntry, "group" | "index">, points: Dnp3Point[]): string {
  const match = points.find((p) => p.group === entry.group && p.index === entry.index);
  return match ? match.name : `g${entry.group} ${entry.index}`;
}

/** Binary groups show their state as text; others as a number. */
export function eventValueText(entry: Pick<SoeEntry, "group" | "value">): string {
  if (entry.group === 1 || entry.group === 10) return entry.value >= 0.5 ? "ON" : "OFF";
  if (entry.group === 3) return entry.value >= 0.5 ? "ON" : "OFF/intermediate";
  return Number.isInteger(entry.value) ? String(entry.value) : entry.value.toFixed(3);
}

/** Events in the order they happened at the outstation; those without a time stamp by arrival. */
export function bySourceTime(entries: SoeEntry[]): SoeEntry[] {
  return entries
    .map((e, i) => ({ e, i }))
    .sort((a, b) => (a.e.time ?? a.e.receivedMs) - (b.e.time ?? b.e.receivedMs) || a.i - b.i)
    .map(({ e }) => e);
}

/** Text of a reading's flags column: the flag names, or "OK" for a plainly online point. */
export function flagsText(reading: Pick<PointReading, "flags" | "flagNames"> | undefined): string {
  if (!reading || reading.flags == null) return "";
  return reading.flagNames.length > 0 ? reading.flagNames.join(" ") : "OK";
}

/** Flags octet bits the simulated outstation can set from the app. */
export const FLAG = { ONLINE: 0x01, RESTART: 0x02, COMM_LOST: 0x04, LOCAL_FORCED: 0x10 } as const;
