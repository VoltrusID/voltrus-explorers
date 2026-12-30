import { invoke } from "@tauri-apps/api/core";
import { Button, Callout, Dialog, Field, IconButton } from "@mactools/ui";
import { ChevronDown, ChevronRight, Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { fromForm, newSignal, toForm, type MessageEdit, type MessageForm, type SignalForm } from "./dbcEdit";
import type { DbcView } from "./types";
import { hint } from "./ui";

/** Edits a message of a DBC file, or writes a new one (`old` null). The file on disk changes only when it is saved. */
export default function MessageEditor({ file, old, message, onClose, onDone }: { file: number; old: number | null; message: MessageEdit; onClose: () => void; onDone: (v: DbcView) => void }) {
  const [f, setF] = useState<MessageForm>(() => toForm(message));
  // A signal that was just added is open.
  const [open, setOpen] = useState<number | null>(() => { const i = message.signals.findIndex((s) => s.was === null); return i < 0 ? null : i; });
  const [problem, setProblem] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const save = async (m: MessageEdit | null | string) => {
    if (typeof m === "string") { setProblem(m); return; }
    try { onDone(await invoke<DbcView>("dbc_change", { file, old, message: m })); } catch (e) { setProblem(String(e)); }
  };
  const edit = (i: number, patch: Partial<SignalForm>) => setF({ ...f, signals: f.signals.map((s, k) => (k === i ? { ...s, ...patch } : s)) });
  const text = (i: number, k: "name" | "startBit" | "length" | "factor" | "offset" | "min" | "max" | "unit" | "multiplex" | "comment" | "values", label: string, placeholder = "") => (
    <div style={{ flex: 1, minWidth: 0 }}><Field label={label}><input className="vt-input" value={f.signals[i][k]} placeholder={placeholder} spellCheck={false} onChange={(e) => edit(i, { [k]: e.target.value })} /></Field></div>
  );
  const line: React.CSSProperties = { display: "flex", gap: 8 };
  return (
    <Dialog open onClose={onClose} title={old === null ? "New message" : `Edit ${message.name}`} width={620} footer={(
      <>
        {old !== null && (removing ? <Button variant="danger" onClick={() => void save(null)}>Remove the message</Button> : <Button variant="ghost" onClick={() => setRemoving(true)}>Remove</Button>)}
        <span style={{ flex: 1 }} />
        <Button variant="ghost" onClick={onClose}>Cancel</Button>
        <Button variant="primary" onClick={() => void save(fromForm(f))}>Apply</Button>
      </>
    )}>
      <div style={{ display: "flex", flexDirection: "column", gap: 10, maxHeight: "60vh", overflow: "auto", padding: 2 }}>
        {problem && <Callout tone="danger">{problem}</Callout>}
        <div style={line}>
          <div style={{ flex: 2 }}><Field label="Name"><input className="vt-input" value={f.name} spellCheck={false} onChange={(e) => setF({ ...f, name: e.target.value })} /></Field></div>
          <div style={{ flex: 1 }}><Field label="ID (hex)"><input className="vt-input vt-input--mono" value={f.id} onChange={(e) => setF({ ...f, id: e.target.value })} /></Field></div>
          <div style={{ flex: 1 }}><Field label="Bytes"><input className="vt-input" value={f.size} onChange={(e) => setF({ ...f, size: e.target.value })} /></Field></div>
          <div style={{ flex: 1 }}><Field label="Sender"><input className="vt-input" value={f.transmitter} onChange={(e) => setF({ ...f, transmitter: e.target.value })} /></Field></div>
        </div>
        <Field label="Comment"><input className="vt-input" value={f.comment} onChange={(e) => setF({ ...f, comment: e.target.value })} /></Field>
        {f.signals.map((s, i) => (
          <div key={i} style={{ border: "1px solid var(--border)", borderRadius: "var(--radius-lg)", padding: 8, display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
              <button type="button" aria-expanded={open === i} onClick={() => setOpen(open === i ? null : i)} style={{ all: "unset", cursor: "pointer", display: "flex", gap: 6, alignItems: "center", flex: 1 }}>
                {open === i ? <ChevronDown size={14} /> : <ChevronRight size={14} />}<strong style={{ fontSize: "var(--fs-sm)" }}>{s.name}</strong>
                <span className="mono" style={hint}>{s.startBit}|{s.length} {s.motorola ? "Motorola" : "Intel"} ×{s.factor} {s.unit}</span>
              </button>
              <IconButton label={`Remove ${s.name}`} onClick={() => { setF({ ...f, signals: f.signals.filter((_, k) => k !== i) }); setOpen(null); }}><Trash2 size={14} strokeWidth={1.75} /></IconButton>
            </div>
            {open === i && (
              <>
                <div style={line}>{text(i, "name", "Name")}{text(i, "unit", "Unit")}{text(i, "multiplex", "Multiplexing", "M or m3")}</div>
                <div style={line}>
                  {text(i, "startBit", "Start bit")}{text(i, "length", "Bits")}
                  <div style={{ flex: 1 }}><Field label="Byte order"><select className="vt-input" value={s.motorola ? "m" : "i"} onChange={(e) => edit(i, { motorola: e.target.value === "m" })}><option value="i">Intel (low byte first)</option><option value="m">Motorola (high byte first)</option></select></Field></div>
                  <div style={{ flex: 1 }}><Field label="Type"><select className="vt-input" value={s.valueType} onChange={(e) => edit(i, { valueType: e.target.value as SignalForm["valueType"] })}>{["unsigned", "signed", "float", "double"].map((t) => <option key={t}>{t}</option>)}</select></Field></div>
                </div>
                <div style={line}>{text(i, "factor", "Scale")}{text(i, "offset", "Offset")}{text(i, "min", "Minimum")}{text(i, "max", "Maximum")}</div>
                {text(i, "values", "Value names", "0=Off; 1=On")}
                {text(i, "comment", "Comment")}
              </>
            )}
          </div>
        ))}
        <div><Button size="sm" icon={<Plus size={14} strokeWidth={1.75} />} onClick={() => { const m = { ...message, signals: f.signals.map((s) => ({ name: s.name })) } as unknown as MessageEdit; setF({ ...f, signals: [...f.signals, toForm({ ...message, signals: [newSignal(m)] }).signals[0]] }); setOpen(f.signals.length); }}>Add signal</Button></div>
        <span style={hint}>Start bits count as in DBC files: for Intel the lowest bit, for Motorola the highest. With minimum and maximum both 0 there is no range.</span>
      </div>
    </Dialog>
  );
}
