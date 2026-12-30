import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Badge, Button, Callout, Field, ProBadge, SheetSelect, pickOpenPath } from "@mactools/ui";
import { FileUp, Square, Upload } from "lucide-react";
import { useEffect, useState } from "react";
import { hex } from "./can";
import { EMPTY_PLAN, loadPlan, savePlan, toPlan, type FlashEvent, type FlashFile, type PlanForm } from "./flash";
import type { Route } from "./uds";
import { card, hint, row, type AddLog, type RequirePro } from "./ui";

interface Props { route: Route; busy: boolean; onBusy: (on: boolean) => void; requirePro: RequirePro; addLog: AddLog }

const hex8 = (n: number) => n.toString(16).toUpperCase().padStart(8, "0");
const line: React.CSSProperties = { display: "flex", gap: 8, flexWrap: "wrap", alignItems: "flex-end" };

/** Writes a firmware file into a control unit. */
export default function FlashView({ route, busy, onBusy, requirePro, addLog }: Props) {
  const [f, setFormState] = useState<PlanForm>(loadPlan);
  const set = (p: Partial<PlanForm>) => setFormState((o) => { const n = { ...o, ...p }; savePlan(n); return n; });
  const [path, setPath] = useState<string | null>(null);
  const [file, setFile] = useState<FlashFile | null>(null);
  const [sure, setSure] = useState(false);
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState(0);
  const [seed, setSeed] = useState<number[] | null>(null);
  const [key, setKey] = useState("");
  const [steps, setSteps] = useState<string[]>([]);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    const sub = listen<FlashEvent>("can-flash", ({ payload: e }) => {
      if ("step" in e) { setSteps((l) => [...l.slice(-199), e.step]); setSeed(null); }
      else if ("seed" in e) { setSeed(e.seed); setKey(""); }
      else setProgress(e.progress.done / Math.max(1, e.progress.total));
    });
    return () => { void sub.then((un) => un()); };
  }, []);
  // A confirmation is for the unit and the file it was given for.
  useEffect(() => { setSure(false); }, [route, path, f]);

  const read = async (p: string, address: string) => {
    try {
      setFile(await invoke<FlashFile>("flash_file", { path: p, address }));
      setPath(p);
      setResult(null);
    } catch (e) { setFile(null); setResult({ ok: false, text: String(e) }); }
  };
  const pick = async () => {
    const p = await pickOpenPath({ name: "Firmware", extensions: ["hex", "ihex", "s19", "s28", "s37", "srec", "mot", "bin", "*"] });
    if (p) await read(p, f.address);
  };
  const start = async () => {
    if (!path || !requirePro("Writing software into a control unit")) return;
    const plan = toPlan(f, route);
    if (typeof plan === "string") { setResult({ ok: false, text: plan }); return; }
    setResult(null); setSteps([]); setProgress(0); setSeed(null); setRunning(true); onBusy(true);
    try {
      await invoke("flash_start", { path, address: f.address, plan, confirmed: sure });
      setResult({ ok: true, text: "The software is written, and the unit accepted every block." });
      addLog("info", "Software written into the control unit");
    } catch (e) {
      setResult({ ok: false, text: String(e) });
      addLog("error", `Upload: ${String(e)}`);
    } finally { setRunning(false); setSeed(null); setSure(false); onBusy(false); }
  };
  const sendKey = async () => {
    try { await invoke("flash_key", { key }); } catch (e) { setResult({ ok: false, text: String(e) }); }
  };

  const text = (label: string, k: "security" | "addressBytes" | "sizeBytes" | "blockSize" | "dataFormat", width: number, placeholder = "") => (
    <Field label={label}><input className="vt-input vt-input--mono" style={{ width }} value={f[k]} placeholder={placeholder} disabled={running} onChange={(e) => set({ [k]: e.target.value })} /></Field>
  );
  const requests = (label: string, k: "first" | "before" | "after", placeholder: string) => (
    <div style={{ flex: 1, minWidth: 180 }}>
      <Field label={label}><textarea className="vt-input vt-input--mono" rows={3} style={{ width: "100%", height: "auto", resize: "vertical" }} spellCheck={false} value={f[k]} placeholder={placeholder} disabled={running} onChange={(e) => set({ [k]: e.target.value })} /></Field>
    </div>
  );
  return (
    <div style={{ ...card, flex: 1, minHeight: 0, overflow: "auto", display: "flex", flexDirection: "column", gap: 10 }}>
      <Callout tone="warn">A wrong file, a wrong step or a lost connection can leave a control unit dead. Use this on units you own or may work on, on the bench or parked with a battery charger, and keep the original software.</Callout>
      <div style={line}>
        <Button icon={<FileUp size={14} strokeWidth={1.75} />} disabled={running} onClick={() => void pick()}>Choose file</Button>
        <Field label="Address of a binary file (hex)"><input className="vt-input vt-input--mono" style={{ width: 120 }} value={f.address} disabled={running} onChange={(e) => set({ address: e.target.value })} onBlur={() => { if (path) void read(path, f.address); }} /></Field>
        {path && <span className="mono" style={{ fontSize: "var(--fs-sm)" }}>{path.split(/[\\/]/).pop()}</span>}
        {file && <Badge>{file.kind}</Badge>}
      </div>
      {file && (
        <table className="vt-table">
          <thead><tr><th style={{ textAlign: "left" }}>Address</th><th className="is-num">Bytes</th><th style={{ textAlign: "left" }}>CRC-32</th></tr></thead>
          <tbody>{file.parts.slice(0, 20).map((p) => <tr key={p.address}><td className="is-mono">{hex8(p.address)}</td><td className="is-num">{p.size.toLocaleString()}</td><td className="is-mono">{hex8(p.crc)}</td></tr>)}</tbody>
        </table>
      )}
      {file && file.parts.length > 20 && <span style={hint}>and {file.parts.length - 20} more parts</span>}
      <div style={line}>
        <Field label="Session"><SheetSelect aria-label="Session" sheetTitle="Session" value={f.session} disabled={running} onChange={(v) => set({ session: v })} options={[{ value: 2, label: "Programming (02)" }, { value: 3, label: "Extended (03)" }, { value: 0, label: "Stay in the current one" }]} /></Field>
        {text("Security level (hex)", "security", 80, "none")}
        {text("Address bytes", "addressBytes", 60)}
        {text("Length bytes", "sizeBytes", 60)}
        <Field label="First block"><SheetSelect aria-label="First block" sheetTitle="First block" value={f.firstBlock} disabled={running} onChange={(v) => set({ firstBlock: v })} options={[{ value: 1, label: "1 (standard)" }, { value: 0, label: "0" }]} /></Field>
        {text("Block size", "blockSize", 80, "auto")}
        {text("Data format (hex)", "dataFormat", 60)}
      </div>
      <div style={{ ...line, alignItems: "stretch" }}>
        {requests("Requests at the start", "first", "10 03")}
        {requests("Before the download", "before", "31 01 FF 00 44 ADDR SIZE")}
        {requests("After the download", "after", "31 01 02 02 CRC")}
      </div>
      <span style={hint}>
        One request in hex per line. ADDR, SIZE and CRC stand for the address, length and CRC-32 of each part of the file. What a unit needs differs from maker to maker: erasing is often
        31 01 FF 00. To try it out, the simulator's unit 7E4 takes any file: security level 1, before the download 31 01 FF 00.
      </span>
      <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}><input type="checkbox" checked={f.reset} disabled={running} onChange={(e) => set({ reset: e.target.checked })} /> Restart the unit at the end</label>
      <label style={{ display: "flex", gap: 8, alignItems: "flex-start", fontSize: "var(--fs-sm)" }}>
        <input type="checkbox" checked={sure} disabled={running || !file} onChange={(e) => setSure(e.target.checked)} />
        <span>This file is meant for this unit, I may change it, and its power will stay on until the end.</span>
      </label>
      <div style={row}>
        {running ? <Button variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => void invoke("flash_stop")}>Stop</Button>
          : <Button variant="danger" icon={<Upload size={14} strokeWidth={1.75} />} disabled={!file || !sure || busy} onClick={() => void start()}>Write into the unit <ProBadge /></Button>}
        {running && <div role="progressbar" aria-label="Upload" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.floor(progress * 100)} style={{ flex: 1, height: 8, borderRadius: 4, background: "var(--border)", overflow: "hidden" }}><div style={{ width: `${progress * 100}%`, height: "100%", background: "var(--accent)" }} /></div>}
        {running && <span className="mono" style={{ fontSize: "var(--fs-sm)" }}>{Math.floor(progress * 100)}%</span>}
        {!running && <Button variant="ghost" size="sm" onClick={() => set(EMPTY_PLAN)}>Reset settings</Button>}
      </div>
      {seed && (
        <Callout tone="warn">
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <span>The unit asks for a key. Its seed is <strong className="mono">{hex(seed)}</strong>. How the key follows from it is the maker's secret; you have five minutes to enter it. For the simulator's unit it is the seed plus one.</span>
            <div style={row}>
              <input className="vt-input vt-input--mono" aria-label="Key" style={{ width: 220 }} value={key} autoFocus onChange={(e) => setKey(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && key.trim()) void sendKey(); }} />
              <Button variant="primary" disabled={!key.trim()} onClick={() => void sendKey()}>Send key</Button>
            </div>
          </div>
        </Callout>
      )}
      {result && <Callout tone={result.ok ? "success" : "danger"}>{result.text}</Callout>}
      {steps.length > 0 && <div className="mono" style={{ fontSize: "var(--fs-xs)", color: "var(--text-dim)" }}>{steps.map((s, i) => <div key={i}>{s}</div>)}</div>}
    </div>
  );
}
