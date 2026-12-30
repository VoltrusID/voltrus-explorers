import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Badge, Button, Callout, Field, ProBadge, Segmented } from "@mactools/ui";
import { Play, Square } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { hex, idText } from "./can";
import { FUZZ_DEFAULTS, durationText, nextCell, toPlan, type Cell, type FuzzForm } from "./fuzz";
import type { SendProps } from "./SendTools";
import { card, hint, row } from "./ui";

interface Sent { n: number; id: number; ext: boolean; data: number[] }

export default function FuzzView({ visible, connected, canSend, requirePro }: SendProps) {
  const [f, setF] = useState<FuzzForm>(FUZZ_DEFAULTS);
  const set = (p: Partial<FuzzForm>) => { setF((x) => ({ ...x, ...p })); };
  const [sure, setSure] = useState(false);
  const [running, setRunning] = useState(false);
  const [status, setStatus] = useState<{ sent: number; total: number | null; seed: number } | null>(null);
  const [last, setLast] = useState<Sent[]>([]);
  const [error, setError] = useState<string | null>(null);

  const stop = useCallback(() => { void invoke("fuzz_stop").catch(() => undefined); setRunning(false); }, []);
  useEffect(() => {
    const sub = listen<{ sent: number; last: Sent[]; stopped: boolean; error: string | null }>("can-fuzz", ({ payload: p }) => {
      setStatus((s) => (s ? { ...s, sent: p.sent } : s));
      setLast(p.last);
      if (p.stopped) setRunning(false);
      if (p.error) setError(p.error);
    });
    return () => { void sub.then((un) => un()); };
  }, []);
  useEffect(() => { setRunning(false); setSure(false); }, [connected]);
  // Escape stops it from any tab.
  useEffect(() => {
    if (!running) return;
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") stop(); };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [running, stop]);

  if (!visible) return null;
  const start = async () => {
    if (!requirePro("Fuzzing")) return;
    const seed = Math.floor(Math.random() * 1e9);
    const plan = toPlan(f, seed);
    if (typeof plan === "string") { setError(plan); return; }
    const count = f.count.trim() === "" ? null : Number(f.count);
    if (count !== null && (!Number.isInteger(count) || count < 1)) { setError("Stop after is a whole number of frames, or empty."); return; }
    setError(null);
    try {
      const total = await invoke<number | null>("fuzz_start", { request: { plan, delayMs: Number(f.delayMs), burst: Number(f.burst), count, confirmed: sure } });
      setLast([]);
      setStatus({ sent: 0, total, seed });
      setRunning(true);
    } catch (e) { setError(String(e)); }
  };
  const again = async (s: Sent) => {
    setError(null);
    try { await invoke("can_send", { frame: { id: s.id, ext: s.ext, rtr: false, fd: false, brs: false, data: hex(s.data), rtrLen: 0 } }); } catch (e) { setError(String(e)); }
  };
  const rate = (Number(f.burst) * 1000) / Number(f.delayMs);
  const fill = (c: Cell) => set({ cells: Array<Cell>(64).fill(c) });
  const input = (k: "from" | "to" | "ids" | "delayMs" | "burst" | "count", label: string, width: number, placeholder = "") => (
    <Field label={label}><input className="vt-input vt-input--mono" style={{ width }} disabled={running} value={f[k]} placeholder={placeholder} onChange={(e) => set({ [k]: e.target.value })} /></Field>
  );
  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 8, overflow: "auto" }}>
      <Callout tone="danger">
        <label style={{ display: "flex", gap: 8, alignItems: "flex-start" }}>
          <input type="checkbox" checked={sure} disabled={running} onChange={(e) => setSure(e.target.checked)} />
          <span>Fuzzing sends commands nobody planned: a vehicle can move, steer, brake or release an airbag, a machine can start, and a control unit can be damaged. This is a bench setup, or
            the wheels are off the ground, nobody is in or near it, and I can cut the power.</span>
        </label>
      </Callout>
      {error && <Callout tone="danger">{error}</Callout>}
      <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
        <div style={{ ...card, flex: "1 1 340px", display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ ...row, alignItems: "flex-end" }}>
            <Segmented label="Identifiers" size="sm" value={f.useList ? "list" : "range"} onChange={(v) => set({ useList: v === "list" })} options={[{ value: "range", label: "ID range" }, { value: "list", label: "ID list" }]} />
            {f.useList ? input("ids", "IDs (hex)", 200, "165, 200, 410") : <>{input("from", "First (hex)", 90)}{input("to", "Last (hex)", 90)}</>}
          </div>
          <div style={row}><span style={{ ...hint, width: 70 }}>IDs</span><Segmented label="ID order" size="sm" value={f.randomIds ? "r" : "s"} onChange={(v) => set({ randomIds: v === "r" })} options={[{ value: "s", label: "In order" }, { value: "r", label: "Random" }]} /></div>
          <div style={row}><span style={{ ...hint, width: 70 }}>Bits</span><Segmented label="Bit order" size="sm" value={f.bits} onChange={(v) => set({ bits: v })} options={[{ value: "random", label: "Random" }, { value: "sweep", label: "One at a time" }, { value: "count", label: "All combinations" }]} /></div>
          <div style={{ ...row, alignItems: "flex-end" }}>{input("delayMs", "Every (ms)", 80)}{input("burst", "Frames each", 80)}{input("count", "Stop after", 100, "all")}</div>
          <div style={row}>
            {running ? <Button variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={stop}>Stop (Esc)</Button>
              : <Button variant="danger" disabled={!connected || !canSend || !sure} icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void start()}>Start fuzzing <ProBadge /></Button>}
            {status && <Badge tone={running ? "warn" : "neutral"}>{status.sent.toLocaleString()} sent{status.total !== null ? ` of ${status.total.toLocaleString()}` : ""}</Badge>}
            {running && status?.total != null && rate > 0 && <span style={hint}>{durationText(status.total - status.sent, rate)} left</span>}
          </div>
        </div>
        <div style={{ ...card, flex: "0 0 auto", display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={row}>
            <Field label="Bytes"><select className="vt-input" value={f.length} disabled={running} onChange={(e) => set({ length: Number(e.target.value) })}>{[1, 2, 3, 4, 5, 6, 7, 8].map((n) => <option key={n}>{n}</option>)}</select></Field>
            <Button size="sm" disabled={running} onClick={() => fill("f")}>Change all</Button><Button size="sm" disabled={running} onClick={() => fill(0)}>All 0</Button>
          </div>
          {Array.from({ length: f.length }, (_, i) => (
            <div key={i} style={{ display: "flex", gap: 2, alignItems: "center" }}>
              <span style={{ ...hint, width: 42 }}>Byte {i}</span>
              {[7, 6, 5, 4, 3, 2, 1, 0].map((n) => {
                const c = f.cells[i * 8 + n];
                return (
                  <button key={n} type="button" disabled={running} aria-label={`Byte ${i} bit ${n}: ${c === "f" ? "changes" : `always ${c}`}`} className="mono"
                    onClick={() => set({ cells: f.cells.map((x, k) => (k === i * 8 + n ? nextCell(x) : x)) })}
                    style={{ width: 24, height: 20, fontSize: 11, cursor: "pointer", borderRadius: 3, border: "1px solid var(--border)", color: c === "f" ? "var(--accent-text)" : "var(--text)", background: c === "f" ? "var(--accent-soft)" : c === 1 ? "var(--hover-overlay)" : "transparent" }}>{c === "f" ? "?" : c}</button>
                );
              })}
            </div>
          ))}
          <span style={hint}>? changes, 0 and 1 stay. Click to switch.</span>
        </div>
      </div>
      {last.length > 0 && (
        <div style={{ ...card, display: "flex", flexDirection: "column", gap: 4 }}>
          <div style={row}><strong style={{ fontSize: "var(--fs-sm)" }}>Latest frames</strong><span style={hint}>Something happened? Stop, then send these one by one, newest first, to find the one that did it.</span></div>
          <div style={{ maxHeight: 220, overflow: "auto" }}>
            {[...last].reverse().map((s) => (
              <div key={s.n} className="mono" style={{ display: "flex", gap: 12, alignItems: "center", fontSize: "var(--fs-sm)" }}>
                <span style={{ width: 80, color: "var(--text-muted)" }}>#{s.n}</span><span style={{ width: 80 }}>{idText(s.id, s.ext)}</span><span style={{ flex: 1 }}>{hex(s.data)}</span>
                <Button size="sm" disabled={running || !canSend || !sure} onClick={() => void again(s)}>Send again</Button>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
