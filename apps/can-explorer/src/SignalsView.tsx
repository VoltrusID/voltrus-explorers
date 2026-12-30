import { invoke } from "@tauri-apps/api/core";
import { Badge, Button, Callout, EmptyState, ProBadge } from "@mactools/ui";
import { FileText, Send } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import DbcFiles from "./DbcFiles";
import MessageEditor from "./MessageEditor";
import { toEdit, type MessageEdit } from "./dbcEdit";
import { keyNum } from "./analyze";
import { cansendText, fmtNum, hex, idText } from "./can";
import type { DbcMessageView, DbcView, FrameView } from "./types";
import { Bytes, card, hint, row, th, type AddLog, type RequirePro } from "./ui";
import { encodeValue, exactText } from "./wide";

/**
 * What `dbc_load` may report besides the messages (optional: older backends send neither): `errors` for lines that could
 * not be read, `warnings` for things that were read but look wrong.
 */
type DbcReport = DbcView & { warnings?: unknown; errors?: unknown };

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x.trim() !== "") : []);

/** Errors and warnings to show above the Signals tab; an empty file or a file that is not a DBC gets one as well. */
export function dbcNotes(dbc: DbcView): { level: "error" | "warning"; text: string }[] {
  const r = dbc as DbcReport;
  const notes = [
    ...strings(r.errors).map((text) => ({ level: "error" as const, text })),
    ...strings(r.warnings).map((text) => ({ level: "warning" as const, text })),
  ];
  if (dbc.messages.length === 0 && notes.length === 0) {
    notes.push({ level: "warning", text: `${dbc.name} has no messages (BO_ lines). Is it a DBC file? Nothing will be decoded with it.` });
  }
  return notes;
}

interface Props {
  dbc: DbcView | null;
  /** Latest decoded values per message name. */
  latest: Map<string, FrameView>;
  canSend: boolean;
  connected: boolean;
  requirePro: RequirePro;
  addLog: AddLog;
  setDbc: (v: DbcView | null) => void;
  /** Opens another file next to the loaded ones. */
  onAdd: () => void;
  onLoad: () => void;
  onLoadSim: () => void;
}

export default function SignalsView({ dbc, latest, canSend, connected, requirePro, addLog, setDbc, onAdd, onLoad, onLoadSim }: Props) {
  const [editing, setEditing] = useState<{ file: number; old: number | null; message: MessageEdit } | null>(null);
  const [query, setQuery] = useState("");
  const [sel, setSel] = useState<string | null>(null);
  const messages = useMemo(() => {
    const q = query.trim().toLowerCase();
    const all = dbc?.messages ?? [];
    return q ? all.filter((m) => m.name.toLowerCase().includes(q) || idText(m.id, m.ext).toLowerCase().includes(q) || m.signals.some((s) => s.name.toLowerCase().includes(q))) : all;
  }, [dbc, query]);
  const current = dbc?.messages.find((m) => m.name === sel) ?? messages[0] ?? null;

  if (!dbc) {
    return (
      <EmptyState
        icon={<FileText size={20} strokeWidth={1.75} />}
        title="No DBC file loaded"
        description="A DBC file names the messages and signals on a bus. Load one to decode every frame, or load the simulator's to try it."
        action={
          <div style={{ display: "flex", gap: 8 }}>
            <Button variant="primary" onClick={onLoad}>Open DBC file</Button>
            <Button onClick={onLoadSim}>Use the simulator's DBC</Button>
            <Button onClick={() => { invoke<DbcView>("dbc_new").then(setDbc, (e) => addLog("error", String(e))); }}>New file</Button>
          </div>
        }
      />
    );
  }

  const notes = dbcNotes(dbc);

  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 8 }}>
    {notes.length > 0 && (
      <Callout tone={notes.some((n) => n.level === "error") ? "danger" : "warn"}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2, maxHeight: 120, overflow: "auto", fontSize: "var(--fs-sm)" }}>
          {notes.map((n, i) => <span key={i}>{n.text}</span>)}
        </div>
      </Callout>
    )}
    <DbcFiles dbc={dbc} setDbc={setDbc} onAdd={onAdd} addLog={addLog} onNewMessage={(file) => setEditing({ file, old: null, message: { id: 0x100, ext: false, name: "NewMessage", size: 8, transmitter: "", comment: "", signals: [] } })} />
    {editing && <MessageEditor {...editing} onClose={() => setEditing(null)} onDone={(v) => { setDbc(v); setEditing(null); }} />}
    <div style={{ display: "flex", flex: 1, minHeight: 0, gap: 8 }}>
      <div style={{ ...card, width: 270, flexShrink: 0, display: "flex", flexDirection: "column", gap: 6, padding: 8 }}>
        <input className="vt-input" placeholder="Find message or signal" aria-label="Find message or signal" value={query} onChange={(e) => setQuery(e.target.value)} />
        <span style={hint}>{dbc.name}: {dbc.messages.length} messages{dbc.version ? `, version ${dbc.version}` : ""}</span>
        <div style={{ overflow: "auto", flex: 1 }}>
          {messages.map((m) => {
            const live = latest.has(m.name);
            return (
              <button
                key={m.name}
                type="button"
                onClick={() => setSel(m.name)}
                className="vt-btn vt-btn--ghost vt-btn--sm"
                style={{ width: "100%", justifyContent: "flex-start", gap: 6, background: current?.name === m.name ? "var(--hover, rgba(127,127,127,.15))" : undefined }}
              >
                <span className="mono" style={{ color: "var(--text-muted)", width: 70, textAlign: "left" }}>{idText(m.id, m.ext)}</span>
                <span style={{ flex: 1, textAlign: "left", overflow: "hidden", textOverflow: "ellipsis" }}>{m.name}</span>
                {live && <span className="vt-dot vt-dot--success" aria-label="Seen on the bus" />}
              </button>
            );
          })}
        </div>
      </div>
      {current && <MessageDetail key={current.name} m={current} onEdit={() => setEditing({ file: current.file ?? 0, old: keyNum(current.id, current.ext), message: toEdit(current) })} frame={latest.get(current.name) ?? null} canSend={canSend && connected} requirePro={requirePro} addLog={addLog} />}
    </div>
    </div>
  );
}

function MessageDetail({ m, onEdit, frame, canSend, requirePro, addLog }: { m: DbcMessageView; onEdit: () => void; frame: FrameView | null; canSend: boolean; requirePro: RequirePro; addLog: AddLog }) {
  const values = new Map((frame?.sigs ?? []).map(([n, v, u, l]) => [n, { v, u, l }]));
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [preview, setPreview] = useState<FrameView | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Start the editor from the live values (or the signal minimum).
  useEffect(() => {
    setDraft(Object.fromEntries(m.signals.map((s) => {
      const live = values.get(s.name);
      return [s.name, exactText(s, live?.l) ?? fmtNum(live?.v ?? Math.max(s.min, Math.min(s.max, 0)))];
    })));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [m.name]);

  const encode = async (): Promise<FrameView | null> => {
    setError(null);
    // Wide (over 53-bit) integer signals go as text so every digit is encoded.
    const vals: Record<string, number | string> = {};
    for (const [k, v] of Object.entries(draft)) {
      const sig = m.signals.find((s) => s.name === k);
      const n = sig ? encodeValue(sig, v) : Number.isFinite(Number(v)) ? Number(v) : null;
      if (n === null) { setError(`${k}: "${v}" is not a number`); return null; }
      vals[k] = n;
    }
    try {
      const f = await invoke<FrameView>("dbc_encode", { message: m.name, values: vals });
      setPreview(f);
      return f;
    } catch (e) {
      setError(String(e));
      return null;
    }
  };

  const send = async () => {
    if (!requirePro("Sending by signal values")) return;
    const f = await encode();
    if (!f) return;
    try {
      await invoke("can_send", { frame: { id: f.id, ext: f.ext, rtr: false, fd: f.fd, brs: f.brs, data: hex(f.data), rtrLen: 0 } });
      addLog("tx", `${m.name}: ${hex(f.data)}`);
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 8, overflow: "auto" }}>
      <div style={{ ...card, display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={row}>
          <strong>{m.name}</strong>
          <Badge mono>{idText(m.id, m.ext)}</Badge>
          <Badge>{m.ext ? "29-bit" : "11-bit"}</Badge>
          <Badge>{m.size} bytes</Badge>
          {m.fd && <Badge tone="info">CAN FD{m.brs ? " · BRS" : ""}</Badge>}
          {m.cycleMs != null && <Badge>every {m.cycleMs} ms</Badge>}
          {m.transmitter && <span style={hint}>from {m.transmitter}</span>}
          <span style={{ flex: 1 }} />
          {frame ? (
            frame.data.length > 8 ? <Badge tone="success">on the bus</Badge> : <Badge tone="success" mono>{hex(frame.data)}</Badge>
          ) : <Badge tone="neutral">not seen on the bus</Badge>}
          <Button size="sm" onClick={onEdit}>Edit</Button>
        </div>
        {/* CAN FD payloads: 16 bytes a line under the header instead of one long badge. */}
        {frame && frame.data.length > 8 && (
          <div style={{ fontSize: "var(--fs-xs)", color: "var(--accent-text)", lineHeight: 1.6 }}><Bytes data={frame.data} /></div>
        )}
        {m.comment && <span style={hint}>{m.comment}</span>}
      </div>
      <div style={{ ...card, padding: 0, overflow: "auto" }}>
        <table className="vt-table" style={{ width: "100%" }}>
          <thead>
            <tr>
              <th style={th}>Signal</th>
              <th style={{ ...th, textAlign: "right" }}>Value</th>
              <th style={th}>Bits</th>
              <th style={th}>Scale</th>
              <th style={th}>Range</th>
              <th style={{ ...th, width: 150 }}>Send value <ProBadge /></th>
            </tr>
          </thead>
          <tbody>
            {m.signals.map((s) => {
              const v = values.get(s.name);
              return (
                <tr key={s.name} title={s.comment || undefined}>
                  <td>
                    {s.name} {s.multiplex && <Badge tone="neutral">{s.multiplex}</Badge>}
                    {s.comment && <div style={hint}>{s.comment}</div>}
                  </td>
                  <td className="mono" style={{ textAlign: "right" }}>{v ? `${v.l ?? fmtNum(v.v)}${s.unit ? ` ${s.unit}` : ""}` : ""}</td>
                  <td className="mono" style={{ fontSize: "var(--fs-xs)" }}>
                    {s.startBit}|{s.length} {s.byteOrder === "intel" ? "LE" : "BE"} {s.valueType === "unsigned" ? "u" : s.valueType === "signed" ? "s" : s.valueType}
                  </td>
                  <td className="mono" style={{ fontSize: "var(--fs-xs)" }}>×{fmtNum(s.factor)} {s.offset ? `${s.offset > 0 ? "+" : ""}${fmtNum(s.offset)}` : ""}</td>
                  <td className="mono" style={{ fontSize: "var(--fs-xs)" }}>{s.min !== s.max ? `${fmtNum(s.min)} to ${fmtNum(s.max)}` : ""}</td>
                  <td>
                    {s.values.length > 0 ? (
                      <select className="vt-input" aria-label={`${s.name} value`} value={draft[s.name] ?? ""} onChange={(e) => setDraft({ ...draft, [s.name]: e.target.value })}>
                        {s.values.map(([raw, label]) => <option key={raw} value={String(raw * s.factor + s.offset)}>{label}</option>)}
                      </select>
                    ) : (
                      <input className="vt-input vt-input--mono" aria-label={`${s.name} value`} value={draft[s.name] ?? ""} onChange={(e) => setDraft({ ...draft, [s.name]: e.target.value })} />
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <div style={row}>
        <Button onClick={() => void encode()}>Preview frame</Button>
        <Button variant="primary" icon={<Send size={14} strokeWidth={1.75} />} disabled={!canSend} onClick={() => void send()}>Send {m.name} <ProBadge /></Button>
        {preview && <span className="mono" style={{ fontSize: "var(--fs-xs)", wordBreak: "break-all" }}>{cansendText(preview)}</span>}
      </div>
      {error && <Callout tone="danger">{error}</Callout>}
      <span style={hint}>Values are physical (after factor and offset), rounded and clamped to what each signal can hold. For a multiplexed message, only the signals of the selected multiplexor value are written.</span>
    </div>
  );
}
