import type { FieldSpec } from "./analyze";
import { idText, parseId } from "./can";
import type { DbcMessageView, DbcSignalView } from "./types";

/** A signal as the backend writes it. */
export interface SignalEdit {
  was: string | null; name: string; startBit: number; length: number; motorola: boolean; valueType: DbcSignalView["valueType"];
  factor: number; offset: number; min: number; max: number; unit: string; multiplex: string | null; comment: string; values: [number, string][];
}
export interface MessageEdit { id: number; ext: boolean; name: string; size: number; transmitter: string; comment: string; signals: SignalEdit[] }

export function toEdit(m: DbcMessageView): MessageEdit {
  return {
    id: m.id, ext: m.ext, name: m.name, size: m.size, transmitter: m.transmitter, comment: m.comment,
    signals: m.signals.map((s) => ({
      was: s.name, name: s.name, startBit: s.startBit, length: s.length, motorola: s.byteOrder === "motorola", valueType: s.valueType, factor: s.factor, offset: s.offset,
      min: s.min, max: s.max, unit: s.unit, multiplex: s.mux ?? null, comment: s.comment, values: s.values,
    })),
  };
}

const freeName = (m: MessageEdit, base: string) => {
  for (let n = 1; ; n++) { const name = n === 1 ? base : `${base}${n}`; if (!m.signals.some((s) => s.name === name)) return name; }
};

export const newSignal = (m: MessageEdit, f: FieldSpec = { startBit: 0, length: 8, motorola: false, signed: false }): SignalEdit => ({
  was: null, name: freeName(m, "NewSignal"), startBit: f.startBit, length: f.length, motorola: f.motorola, valueType: f.signed ? "signed" : "unsigned",
  factor: 1, offset: 0, min: 0, max: 0, unit: "", multiplex: null, comment: "", values: [],
});

/** The message with a found field as a new signal at the end. */
export const withField = (m: MessageEdit, f: FieldSpec): MessageEdit => ({ ...m, signals: [...m.signals, newSignal(m, f)] });

/** The signals as typed: numbers stay text until they are saved. */
export interface SignalForm { was: string | null; name: string; startBit: string; length: string; motorola: boolean; valueType: DbcSignalView["valueType"]; factor: string; offset: string; min: string; max: string; unit: string; multiplex: string; comment: string; values: string }
export interface MessageForm { id: string; name: string; size: string; transmitter: string; comment: string; signals: SignalForm[] }

export const toForm = (m: MessageEdit): MessageForm => ({
  id: idText(m.id, m.ext), name: m.name, size: String(m.size), transmitter: m.transmitter === "Vector__XXX" ? "" : m.transmitter, comment: m.comment,
  signals: m.signals.map((s) => ({
    was: s.was, name: s.name, startBit: String(s.startBit), length: String(s.length), motorola: s.motorola, valueType: s.valueType, factor: String(s.factor), offset: String(s.offset),
    min: String(s.min), max: String(s.max), unit: s.unit, multiplex: s.multiplex ?? "", comment: s.comment, values: s.values.map(([n, t]) => `${n}=${t}`).join("; "),
  })),
});

/** `0=Off; 1=On` */
export function parseValues(text: string): [number, string][] | string {
  const out: [number, string][] = [];
  for (const part of text.split(";").map((p) => p.trim()).filter(Boolean)) {
    const m = /^(-?\d+)\s*=\s*(.+)$/.exec(part);
    if (!m) return `"${part}" is not a value name. Write them as 0=Off; 1=On.`;
    out.push([Number(m[1]), m[2]]);
  }
  return out;
}

export function fromForm(f: MessageForm): MessageEdit | string {
  const id = parseId(f.id);
  if (typeof id === "string") return id;
  const num = (s: string) => (s.trim() === "" ? NaN : Number(s.trim().replace(",", ".")));
  const whole = (s: string) => /^\d+$/.test(s.trim());
  if (!whole(f.size)) return "The length is a whole number of bytes.";
  const signals: SignalEdit[] = [];
  for (const s of f.signals) {
    if (!whole(s.startBit) || !whole(s.length)) return `${s.name}: start bit and length are whole numbers.`;
    const [factor, offset, min, max] = [s.factor, s.offset, s.min, s.max].map(num);
    if ([factor, offset, min, max].some(Number.isNaN)) return `${s.name}: scale, offset, minimum and maximum are numbers.`;
    const values = parseValues(s.values);
    if (typeof values === "string") return `${s.name}: ${values}`;
    signals.push({ was: s.was, name: s.name.trim(), startBit: Number(s.startBit), length: Number(s.length), motorola: s.motorola, valueType: s.valueType, factor, offset, min, max, unit: s.unit, multiplex: s.multiplex.trim() || null, comment: s.comment, values });
  }
  return { id: id.id, ext: id.ext, name: f.name.trim(), size: Number(f.size), transmitter: f.transmitter.trim(), comment: f.comment, signals };
}

export interface DbcDiff { id: number; ext: boolean; name: string; changes: string[] }

/** What differs between the messages of two files, in the order of identifiers. */
export function diffDbc(a: DbcMessageView[], b: DbcMessageView[], nameA: string, nameB: string): DbcDiff[] {
  const key = (m: DbcMessageView) => `${m.ext ? "x" : "s"}${m.id}`;
  const inB = new Map(b.map((m) => [key(m), m]));
  const inA = new Set(a.map(key));
  const out: DbcDiff[] = [];
  const describe = (s: DbcSignalView) => ({
    place: `${s.startBit}|${s.length}, ${s.byteOrder === "motorola" ? "Motorola" : "Intel"}, ${s.valueType}`, scale: `×${s.factor} ${s.offset < 0 ? "-" : "+"} ${Math.abs(s.offset)}`,
    range: `${s.min} to ${s.max}`, unit: s.unit || "none", multiplexing: s.multiplex ?? "none", "value names": s.values.map(([n, t]) => `${n}=${t}`).join("; ") || "none",
  });
  for (const m of a) {
    const o = inB.get(key(m));
    if (!o) { out.push({ id: m.id, ext: m.ext, name: m.name, changes: [`only in ${nameA}`] }); continue; }
    const changes: string[] = [];
    const say = (what: string, x: string | number, y: string | number) => { if (x !== y) changes.push(`${what}: ${x} → ${y}`); };
    say("name", m.name, o.name);
    say("bytes", m.size, o.size);
    say("sender", m.transmitter, o.transmitter);
    const theirs = new Map(o.signals.map((s) => [s.name, s]));
    for (const s of m.signals) {
      const t = theirs.get(s.name);
      if (!t) { changes.push(`signal ${s.name} only in ${nameA}`); continue; }
      theirs.delete(s.name);
      const [x, y] = [describe(s), describe(t)];
      for (const k of Object.keys(x) as (keyof typeof x)[]) say(`${s.name} ${k}`, x[k], y[k]);
    }
    for (const s of theirs.keys()) changes.push(`signal ${s} only in ${nameB}`);
    if (changes.length) out.push({ id: m.id, ext: m.ext, name: m.name, changes });
  }
  for (const m of b) if (!inA.has(key(m))) out.push({ id: m.id, ext: m.ext, name: m.name, changes: [`only in ${nameB}`] });
  return out.sort((x, y) => Number(x.ext) - Number(y.ext) || x.id - y.id);
}
