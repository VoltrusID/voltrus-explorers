import { invoke } from "@tauri-apps/api/core";
import { Badge, Button, Callout, Dialog, EmptyState, Field, ProBadge, Segmented, SheetSelect, pickOpenPath, pickSavePath, saveTextFile } from "@mactools/ui";
import { Circle, FileDown, FileUp, Search, Square, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  KIND_TEXT, bitText, changeText, comparisonCsv, dbcSnippet, fieldText, groupParts, hex2, keyNum, messageName, signalAt, trimPart,
  type Activity, type Comparison, type FieldSpec, type IdDetails, type IdDiff, type Part, type Point, type Side, type SideInfo, type SmoothSignal, type Source, type ToggleBit,
} from "./analyze";
import { fmtNum, idText, periodText } from "./can";
import { ActivityChart, ValueChart, type Mark } from "./charts";
import { toEdit, withField, type MessageEdit } from "./dbcEdit";
import MessageEditor from "./MessageEditor";
import { TRACE_FILE_FILTER } from "./replay";
import type { DbcView, TraceInfo } from "./types";
import { card, hint, row, th, type AddLog, type RequirePro } from "./ui";

interface Props {
  connected: boolean;
  /** The opened trace file, if any. */
  file: TraceInfo | null;
  dbc: DbcView | null;
  setDbc: (v: DbcView | null) => void;
  requirePro: RequirePro;
  addLog: AddLog;
  onOpenFile: () => void;
}

type Tool = "compare" | "toggles" | "smooth" | "message" | "activity";
const scrollCard: React.CSSProperties = { ...card, overflow: "auto", minHeight: 0 };
const col: React.CSSProperties = { display: "flex", flexDirection: "column", gap: 8, minHeight: 0 };
const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;

export default function AnalyzeView(p: Props) {
  const { connected, file, dbc, setDbc, requirePro, addLog, onOpenFile } = p;
  const [tool, setTool] = useState<Tool>("compare");
  const [source, setSource] = useState<Source>(file ? "trace" : "live");
  useEffect(() => { setSource(file ? "trace" : "live"); }, [file]);
  const [parts, setParts] = useState<Part[]>([]);
  // A marker can come at any moment on a live bus.
  useEffect(() => {
    let on = true;
    const from = source === "trace" || source === "live" ? source : file ? "trace" : "live";
    const read = () => { invoke<Part[]>("analyze_parts", { source: from }).then((x) => on && setParts(x ?? []), () => on && setParts([])); };
    read();
    const t = from === "live" && connected ? setInterval(read, 2000) : undefined;
    return () => { on = false; clearInterval(t); };
  }, [source, file, connected]);
  const marks = useMemo<Mark[]>(() => parts.filter((x) => x.text !== "").map((x) => ({ ts: x.fromTs, text: x.text })), [parts]);
  const [message, setMessage] = useState<{ id: number; ext: boolean } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => setError(null), [tool, source]);
  const openMessage = useCallback((id: number, ext: boolean, from?: Source) => {
    if (from) setSource(from);
    setMessage({ id, ext });
    setTool("message");
  }, []);
  const fail = useCallback((e: unknown) => setError(String(e)), []);
  const [adding, setAdding] = useState<{ file: number; old: number | null; message: MessageEdit } | null>(null);
  /** Opens the editor with a found field as a new signal, in the message it belongs to if the DBC has it. */
  const toDbc = useCallback(async (id: number, ext: boolean, field: FieldSpec, bytes: number) => {
    const known = dbc?.messages.find((m) => m.id === id && m.ext === ext);
    if (known) { setAdding({ file: known.file ?? 0, old: keyNum(id, ext), message: withField(toEdit(known), field) }); return; }
    try {
      const v = dbc ?? (await invoke<DbcView>("dbc_new"));
      if (!dbc) setDbc(v);
      setAdding({ file: (v.files?.length ?? 1) - 1, old: null, message: withField({ id, ext, name: `MSG_${idText(id, ext)}`, size: bytes, transmitter: "", comment: "", signals: [] }, field) });
    } catch (e) { fail(e); }
  }, [dbc, setDbc, fail]);
  const shared = { toDbc, marks, source, dbc, fail, openMessage, requirePro };
  const noSource = (source === "live" && !connected) || (source === "trace" && !file);

  return (
    <div style={{ ...col, flex: 1 }}>
      <div style={row}>
        <Segmented label="Analysis" value={tool} onChange={setTool} options={[
          { value: "compare", label: "Compare" }, { value: "toggles", label: "On/off finder" }, { value: "smooth", label: "Value finder" },
          { value: "message", label: "Message" }, { value: "activity", label: "Activity" },
        ]} />
        <span style={{ flex: 1 }} />
        {tool !== "compare" && (
          <>
            <Segmented label="Frames from" size="sm" value={source} onChange={setSource} options={[
              { value: "trace", label: file ? `File: ${baseName(file.name)}` : "File" }, { value: "live", label: "Live bus" },
              ...(source === "a" || source === "b" ? [{ value: source, label: `Side ${source.toUpperCase()}` }] : []),
            ]} />
            <Button size="sm" icon={<FileUp size={14} strokeWidth={1.75} />} onClick={onOpenFile}>Open log</Button>
            <Button size="sm" icon={<FileDown size={14} strokeWidth={1.75} />} disabled={noSource} onClick={() => setSaving(true)}>Save part <ProBadge /></Button>
          </>
        )}
      </div>
      {error && <Callout tone="danger">{error}</Callout>}
      {tool === "compare" ? <Compare fileKey={file ? `${file.name}:${file.firstTs}` : ""} parts={parts} partsFrom={file ? "trace" : "live"} connected={connected} dbc={dbc} requirePro={requirePro} addLog={addLog} fail={fail} setError={setError} openMessage={openMessage} />
        : noSource ? (
          <EmptyState title={source === "live" ? "Not connected" : "No file open"} description="Open a log file, or connect to a bus to analyze its live frames."
            action={<Button variant="primary" onClick={onOpenFile}>Open log</Button>} />
        ) : tool === "toggles" ? <Toggles {...shared} t0={source === "trace" ? file?.firstTs : undefined} />
          : tool === "smooth" ? <Smooth {...shared} />
            : tool === "message" ? <Message {...shared} message={message} />
              : <ActivityMap {...shared} />}
      {adding && <MessageEditor {...adding} onClose={() => setAdding(null)} onDone={(v) => { setDbc(v); setAdding(null); addLog("info", "Added to the DBC. Save the file in the Signals tab."); }} />}
      <SaveDialog open={saving} onClose={() => setSaving(false)} source={source} requirePro={requirePro} addLog={addLog} />
    </div>
  );
}

// ── Compare ──

const SIDES: { side: Side; title: string; what: string }[] = [
  { side: "a", title: "A: while it happens", what: "The brake is pressed, the light is on, the pump runs." },
  { side: "b", title: "B: without it", what: "Everything else the same. More and longer recordings make better background." },
];

function Compare({ fileKey, parts, partsFrom, connected, dbc, requirePro, addLog, fail, setError, openMessage }: {
  fileKey: string; parts: Part[]; partsFrom: Source; connected: boolean; dbc: DbcView | null; requirePro: RequirePro; addLog: AddLog; fail: (e: unknown) => void; setError: (e: string | null) => void;
  openMessage: (id: number, ext: boolean, from?: Source) => void;
}) {
  const [sides, setSides] = useState<SideInfo[] | null>(null);
  const [result, setResult] = useState<Comparison | null>(null);
  const [sel, setSel] = useState<IdDiff | null>(null);
  const [cleanOnly, setCleanOnly] = useState(false);
  const [busy, setBusy] = useState(false);
  const refresh = useCallback(async () => { try { setSides(await invoke<SideInfo[]>("compare_sides")); } catch (e) { fail(e); } }, [fail]);
  const capturing = sides?.some((s) => s.capturing) ?? false;
  useEffect(() => { void refresh(); }, [refresh, connected]);
  useEffect(() => {
    if (!capturing) return;
    const t = setInterval(() => void refresh(), 500);
    return () => clearInterval(t);
  }, [capturing, refresh]);
  const act = async (f: () => Promise<unknown>) => {
    setError(null);
    try { await f(); } catch (e) { fail(e); }
    await refresh();
  };
  const addFile = (side: Side) => act(async () => {
    const path = await pickOpenPath(TRACE_FILE_FILTER);
    if (!path) return;
    for (const n of await invoke<string[]>("compare_add_file", { side, path })) addLog("info", `${baseName(path)}: ${n}`);
    setResult(null);
  });
  const run = () => act(async () => {
    if (!requirePro("Comparing recordings")) return;
    setBusy(true);
    try {
      if (capturing) await invoke("compare_capture", { side: "a", on: false });
      const c = await invoke<Comparison>("compare_run");
      setResult(c);
      setSel(c.changed[0] ?? null);
    } finally { setBusy(false); }
  });
  const shown = useMemo(() => (result?.changed ?? []).filter((d) => !cleanOnly || d.bits.some((b) => b.change === "flips")), [result, cleanOnly]);
  // A result belongs to the recordings before; a newly opened one starts with its own markers.
  useEffect(() => { setResult(null); setSel(null); }, [fileKey]);
  const ready = sides !== null && sides.every((s) => s.frames > 0);

  return (
    <div style={{ ...col, flex: 1 }}>
      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr auto", gap: 8, alignItems: "stretch" }}>
        {SIDES.map(({ side, title, what }, i) => {
          const s = sides?.[i];
          return (
            <div key={side} style={{ ...card, display: "flex", flexDirection: "column", gap: 6 }}>
              <div style={row}>
                <strong style={{ fontSize: "var(--fs-sm)" }}>{title}</strong>
                <span style={{ flex: 1 }} />
                {s && s.frames > 0 && <Badge tone={s.capturing ? "success" : "neutral"}>{s.frames.toLocaleString()} frames</Badge>}
              </div>
              <span style={hint} title={s?.names.join("\n")}>{s && s.names.length > 0 ? s.names.map(baseName).join(", ") : what}</span>
              <div style={row}>
                <Button size="sm" icon={<FileUp size={14} strokeWidth={1.75} />} onClick={() => void addFile(side)}>Add file</Button>
                {s?.capturing ? (
                  <Button size="sm" variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => void act(() => invoke("compare_capture", { side, on: false }))}>Stop</Button>
                ) : (
                  <Button size="sm" disabled={!connected} title={connected ? undefined : "Connect to a bus to capture from it"} icon={<Circle size={14} strokeWidth={1.75} />}
                    onClick={() => void act(async () => { await invoke("compare_capture", { side, on: true }); setResult(null); })}>Capture from the bus</Button>
                )}
                {s && s.frames > 0 && !s.capturing && (
                  <Button size="sm" variant="ghost" icon={<X size={14} strokeWidth={1.75} />} onClick={() => void act(async () => { await invoke("compare_clear", { side }); setResult(null); })}>Clear</Button>
                )}
              </div>
            </div>
          );
        })}
        <div style={{ display: "flex", alignItems: "center" }}>
          <Button variant="primary" disabled={!ready || busy} onClick={() => void run()}>Compare <ProBadge /></Button>
        </div>
      </div>
      {!result && parts.length > 1 && (
        <MarkedParts parts={parts} onUse={(choice) => void act(async () => {
          for (const side of ["a", "b"] as const) await invoke("compare_clear", { side });
          for (const g of groupParts(parts)) {
            const side = choice.get(g.text);
            if (!side) continue;
            for (const x of g.parts) {
              const { fromTs, toTs } = trimPart(x, 0.5);
              await invoke("compare_add_part", { side, source: partsFrom, name: g.text || "Before the first marker", fromTs, toTs });
            }
          }
        })} />
      )}
      {!result ? (
        <span style={hint}>
          Record the bus twice: once while the thing you look for happens, once without it. The comparison lists the identifiers and bits that tell the two apart, best
          candidates first. Captured by hand, start each side a moment after the change and stop a moment before the next one.
          Or record once and press Mark at every change: the parts between the markers can then be put on the two sides here.
        </span>
      ) : (
        <>
          <div style={row}>
            <Badge tone={result.changed.length ? "success" : "neutral"}>{result.changed.length} IDs differ</Badge>
            <Badge>{result.same} the same</Badge>
            {result.onlyA.length > 0 && <Badge tone="accent">{result.onlyA.length} only in A</Badge>}
            {result.onlyB.length > 0 && <Badge>{result.onlyB.length} only in B</Badge>}
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={cleanOnly} onChange={(e) => setCleanOnly(e.target.checked)} /> Only bits that flip cleanly
            </label>
            <span style={{ flex: 1 }} />
            <Button size="sm" icon={<FileDown size={14} strokeWidth={1.75} />} onClick={() => void act(async () => {
              const path = await saveTextFile("can-comparison.csv", comparisonCsv(result));
              if (path) addLog("info", `Comparison saved to ${path}`);
            })}>Save list</Button>
          </div>
          <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 1fr) minmax(0, 1fr)", gap: 8, flex: 1, minHeight: 0 }}>
            <div style={scrollCard}>
              {([["Only in A", result.onlyA, "a"], ["Only in B", result.onlyB, "b"]] as const).map(([t, ids, from]) => ids.length > 0 && !cleanOnly && (
                <div key={t} style={{ marginBottom: 8, fontSize: "var(--fs-sm)" }}>
                  <strong>{t}: </strong>
                  {ids.map((i) => (
                    <button key={keyNum(i.id, i.ext)} type="button" className="mono vt-btn vt-btn--sm vt-btn--ghost" title={`${i.count.toLocaleString()} frames. Open this message`} onClick={() => openMessage(i.id, i.ext, from)}>
                      {idText(i.id, i.ext)}
                    </button>
                  ))}
                </div>
              ))}
              {shown.length === 0 ? <span style={hint}>{cleanOnly ? "No bit is steady on both sides with different values." : "No identifier on both sides differs."}</span> : (
                <table className="vt-table">
                  <thead><tr><th style={th}>ID</th><th style={th}>Best sign</th><th style={th} className="is-num">Bits</th><th style={th} className="is-num">Match</th></tr></thead>
                  <tbody>
                    {shown.map((d) => (
                      <tr key={keyNum(d.id, d.ext)} aria-selected={sel === d} onClick={() => setSel(d)} style={{ cursor: "pointer" }}>
                        <td className="is-mono">{idText(d.id, d.ext)}{messageName(dbc, d.id, d.ext) && <div style={hint}>{messageName(dbc, d.id, d.ext)}</div>}</td>
                        <td>{bestSign(d)}</td>
                        <td className="is-num">{d.bits.length}</td>
                        <td className="is-num">{Math.round(d.score * 100)}%</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
            <div style={scrollCard}>
              {sel && (
                <div style={col}>
                  <div style={row}>
                    <strong className="mono">{idText(sel.id, sel.ext)}</strong>
                    <span style={hint}>{sel.countA.toLocaleString()} frames in A, {sel.countB.toLocaleString()} in B</span>
                    <span style={{ flex: 1 }} />
                    <Button size="sm" onClick={() => openMessage(sel.id, sel.ext, "a")}>Open message</Button>
                  </div>
                  <table className="vt-table">
                    <thead><tr><th style={th}>Bit</th><th style={th}>Finding</th></tr></thead>
                    <tbody>
                      {sel.bits.map((b) => {
                        const name = signalAt(dbc, sel.id, sel.ext, b.bit);
                        return <tr key={b.bit}><td style={{ whiteSpace: "nowrap" }}>{bitText(b.bit)}{name && <div style={hint}>{name}</div>}</td><td>{b.change === "flips" && <Badge tone="success">clean</Badge>} {changeText(b)}</td></tr>;
                      })}
                    </tbody>
                  </table>
                  {sel.bytes.map((b) => (
                    <div key={b.byte} style={{ fontSize: "var(--fs-xs)" }}>
                      <strong>Byte {b.byte}</strong>
                      {([["only in A", b.onlyA], ["only in B", b.onlyB]] as const).map(([t, v]) => v.length > 0 && (
                        <div key={t}><span style={{ color: "var(--text-dim)" }}>{t}: </span><span className="mono">{v.slice(0, 32).map(hex2).join(" ")}{v.length > 32 ? ` and ${v.length - 32} more` : ""}</span></div>
                      ))}
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        </>
      )}
    </div>
  );
}

/** Puts the parts between the markers of one recording on the two sides. */
function MarkedParts({ parts, onUse }: { parts: Part[]; onUse: (choice: Map<string, Side>) => void }) {
  const groups = useMemo(() => groupParts(parts), [parts]);
  const [choice, setChoice] = useState<Map<string, Side>>(new Map());
  const both = [...choice.values()].includes("a") && [...choice.values()].includes("b");
  return (
    <div style={{ ...card, display: "flex", flexDirection: "column", gap: 6 }}>
      <strong style={{ fontSize: "var(--fs-sm)" }}>This recording has markers: put its parts on the two sides</strong>
      {groups.map((g) => (
        <div key={g.text} style={row}>
          <Segmented label={`Side for ${g.text || "the start"}`} size="sm" value={choice.get(g.text) ?? "skip"}
            onChange={(v) => setChoice((c) => { const n = new Map(c); if (v === "skip") n.delete(g.text); else n.set(g.text, v as Side); return n; })}
            options={[{ value: "a", label: "A" }, { value: "b", label: "B" }, { value: "skip", label: "Leave out" }]} />
          <span style={{ fontSize: "var(--fs-sm)" }}>{g.text || "Before the first marker"}</span>
          <span style={hint}>{g.parts.length > 1 ? `${g.parts.length} times, ` : ""}{g.seconds.toFixed(1)} s, {g.frames.toLocaleString()} frames</span>
        </div>
      ))}
      <div style={row}><Button size="sm" variant="primary" disabled={!both} onClick={() => onUse(choice)}>Use these parts</Button><span style={hint}>Half a second is cut off around each marker, and what is on the sides now is replaced.</span></div>
    </div>
  );
}

function bestSign(d: IdDiff): string {
  const order = { flips: 0, movesInA: 1, leans: 2, movesInB: 3 };
  const b = [...d.bits].sort((x, y) => order[x.change] - order[y.change] || Math.abs(y.onA - y.onB) - Math.abs(x.onA - x.onB))[0];
  return b ? `${bitText(b.bit)}: ${changeText(b)}` : "Only some byte values differ";
}

// ── Finders ──

type ToDbc = (id: number, ext: boolean, field: FieldSpec, bytes: number) => void;
interface ToolProps { toDbc: ToDbc; marks: Mark[]; source: Source; dbc: DbcView | null; fail: (e: unknown) => void; openMessage: (id: number, ext: boolean, from?: Source) => void; requirePro: RequirePro }

/** Runs a command and keeps its answer; an answer that comes after a newer question is dropped. */
function useAnswer<T>(fail: (e: unknown) => void, source: Source) {
  const [data, setData] = useState<T | null>(null);
  const [busy, setBusy] = useState(false);
  const last = useRef(0);
  useEffect(() => { last.current++; setData(null); setBusy(false); }, [source]);
  const ask = useCallback(async (cmd: string, args: Record<string, unknown>) => {
    const n = ++last.current;
    setBusy(true);
    try {
      const r = await invoke<T>(cmd, args);
      if (n === last.current) setData(r);
    } catch (e) {
      if (n === last.current) { setData(null); fail(e); }
    } finally {
      if (n === last.current) setBusy(false);
    }
  }, [fail]);
  return { data, busy, ask };
}

/** The chart of one field, with what to do next. */
function FieldChart({ source, id, ext, field, marks, toDbc, fail, openMessage }: { toDbc: ToDbc; marks: Mark[]; source: Source; id: number; ext: boolean; field: FieldSpec; fail: (e: unknown) => void; openMessage: ToolProps["openMessage"] }) {
  const { data, ask } = useAnswer<Point[]>(fail, source);
  const [copied, setCopied] = useState(false);
  const { startBit, length, motorola, signed } = field;
  useEffect(() => {
    setCopied(false);
    void ask("analyze_series", { source, key: keyNum(id, ext), field: { startBit, length, motorola, signed } });
  }, [ask, source, id, ext, startBit, length, motorola, signed]);
  const bytes = Math.max(8, Math.ceil((startBit + length) / 8));
  return (
    <div style={{ ...card, flexShrink: 0 }}>
      <div style={{ ...row, marginBottom: 4 }}>
        <strong className="mono">{idText(id, ext)}</strong><span style={hint}>{fieldText(field)}</span>
        <span style={{ flex: 1 }} />
        <Button size="sm" onClick={() => { void navigator.clipboard.writeText(dbcSnippet(id, ext, bytes, field)).then(() => setCopied(true), fail); }}>{copied ? "Copied" : "Copy as DBC"}</Button>
        <Button size="sm" onClick={() => toDbc(id, ext, field, bytes)}>Add to DBC</Button>
        <Button size="sm" onClick={() => openMessage(id, ext)}>Open message</Button>
      </div>
      {data && data.length > 0 ? <ValueChart marks={marks} points={data} t0={data[0][0]} label={`${idText(id, ext)} ${fieldText(field)}`} /> : <div style={{ height: 140 }} />}
    </div>
  );
}

/** Live analyses start from a moment the user picks. */
function LiveBar({ source, fail }: { source: Source; fail: (e: unknown) => void }) {
  const [n, setN] = useState(0);
  useEffect(() => {
    if (source !== "live") return;
    const read = () => invoke<number>("live_len").then(setN, () => {});
    void read();
    const t = setInterval(read, 500);
    return () => clearInterval(t);
  }, [source]);
  if (source !== "live") return null;
  return (
    <>
      <Button size="sm" onClick={() => { invoke("live_clear").then(() => setN(0), fail); }} title="Forget the frames so far and start from now">Start over</Button>
      <Badge>{n.toLocaleString()} live frames</Badge>
    </>
  );
}

function Toggles({ toDbc, marks, source, dbc, fail, openMessage, requirePro, t0 }: ToolProps & { t0?: number }) {
  const [times, setTimes] = useState("3");
  const { data, busy, ask } = useAnswer<ToggleBit[]>(fail, source);
  const [sel, setSel] = useState<ToggleBit | null>(null);
  useEffect(() => setSel(data?.[0] ?? null), [data]);
  const n = Number(times);
  const ok = Number.isInteger(n) && n >= 1 && n <= 100;
  return (
    <div style={{ ...col, flex: 1 }}>
      <div style={{ ...row, alignItems: "flex-end" }}>
        <Field label="How many times did you do it?">
          <input className="vt-input" type="number" min={1} max={100} value={times} onChange={(e) => setTimes(e.target.value)} style={{ width: 90 }} />
        </Field>
        <Button variant="primary" disabled={!ok || busy} icon={<Search size={14} strokeWidth={1.75} />}
          onClick={() => { if (requirePro("The on/off finder")) void ask("analyze_toggles", { source, times: n }); }}>Find <ProBadge /></Button>
        <LiveBar source={source} fail={fail} />
      </div>
      {!data ? (
        <span style={hint}>
          For a switch, button, door or lamp. {source === "live" ? "Press Start over, " : "Record while you "}{source === "live" ? "do the thing a few times with a pause in between," : "do the thing a few times with a pause in between,"} then
          enter how often you did it. Bits that went on and off exactly that many times come first.
        </span>
      ) : data.length === 0 ? <EmptyState title="No bit changed that often" description="Check the count, or try the value finder: some switches send a number instead of a bit." /> : (
        <>
          <div style={{ ...scrollCard, flex: 1 }}>
            <table className="vt-table">
              <thead><tr><th style={th}>ID</th><th style={th}>Where</th><th style={th}>At rest</th><th style={th} className="is-num">Times</th><th style={th}>Changes at (s)</th></tr></thead>
              <tbody>
                {data.map((t) => {
                  const name = signalAt(dbc, t.id, t.ext, t.bit) ?? messageName(dbc, t.id, t.ext);
                  return (
                    <tr key={`${keyNum(t.id, t.ext)}.${t.bit}`} aria-selected={sel === t} onClick={() => setSel(t)} style={{ cursor: "pointer" }}>
                      <td className="is-mono">{idText(t.id, t.ext)}</td>
                      <td>{bitText(t.bit)}{name && <div style={hint}>{name}</div>}</td>
                      <td className="is-mono">{t.idle ? 1 : 0}</td>
                      <td className="is-num">{t.times === n ? <Badge tone="success">{t.times}</Badge> : t.times}</td>
                      <td className="is-mono" style={{ fontSize: "var(--fs-xs)" }}>{t.changes.slice(0, 12).map((c) => ((c - (t0 ?? data[0].changes[0])) / 1e6).toFixed(1)).join("  ")}{t.changes.length > 12 ? " …" : ""}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          {sel && <FieldChart toDbc={toDbc} marks={marks} source={source} id={sel.id} ext={sel.ext} field={{ startBit: sel.bit, length: 1, motorola: false, signed: false }} fail={fail} openMessage={openMessage} />}
        </>
      )}
    </div>
  );
}

function Smooth({ toDbc, marks, source, dbc, fail, openMessage, requirePro }: ToolProps) {
  const [minBits, setMinBits] = useState(8);
  const [maxBits, setMaxBits] = useState(16);
  const [step, setStep] = useState(8);
  const [strictness, setStrictness] = useState(0.5);
  const { data, busy, ask } = useAnswer<SmoothSignal[]>(fail, source);
  const [sel, setSel] = useState<SmoothSignal | null>(null);
  useEffect(() => setSel(data?.[0] ?? null), [data]);
  const pick = (label: string, value: number, set: (n: number) => void, options: [number, string][]) => (
    <Field label={label}>
      <select className="vt-input" value={value} onChange={(e) => set(Number(e.target.value))}>{options.map(([v, l]) => <option key={v} value={v}>{l}</option>)}</select>
    </Field>
  );
  const sizes = [4, 6, 8, 10, 12, 14, 16, 20, 24, 32];
  return (
    <div style={{ ...col, flex: 1 }}>
      <div style={{ ...row, alignItems: "flex-end" }}>
        {pick("Shortest", minBits, (v) => { setMinBits(v); setMaxBits(Math.max(v, maxBits)); }, sizes.map((v) => [v, `${v} bits`]))}
        {pick("Longest", maxBits, (v) => { setMaxBits(v); setMinBits(Math.min(v, minBits)); }, sizes.map((v) => [v, `${v} bits`]))}
        {pick("Starts at", step, setStep, [[8, "whole bytes"], [4, "half bytes"], [1, "any bit (slow)"]])}
        {pick("How smooth", strictness, setStrictness, [[0, "loose"], [0.5, "normal"], [0.8, "strict"]])}
        <Button variant="primary" disabled={busy} icon={<Search size={14} strokeWidth={1.75} />}
          onClick={() => { if (requirePro("The value finder")) void ask("analyze_smooth", { source, search: { minBits, maxBits, step, strictness } }); }}>{busy ? "Searching" : <>Find <ProBadge /></>}</Button>
        <LiveBar source={source} fail={fail} />
      </div>
      {!data ? (
        <span style={hint}>
          For speed, pedal position, steering angle, temperature: values that move in small steps. Record while the value sweeps slowly over its range. Checksums and
          counters are left out. Then look at the charts for the shape you know.
        </span>
      ) : data.length === 0 ? <EmptyState title="Nothing moves smoothly" description="Try loose, start at half bytes, or record a longer, slower sweep of the value." /> : (
        <>
          <div style={{ ...scrollCard, flex: 1 }}>
            <table className="vt-table">
              <thead><tr><th style={th}>ID</th><th style={th}>Field</th><th style={th} className="is-num">Lowest</th><th style={th} className="is-num">Highest</th><th style={th} className="is-num">Values</th><th style={th} className="is-num">Smooth</th></tr></thead>
              <tbody>
                {data.map((s) => {
                  const name = signalAt(dbc, s.id, s.ext, s.startBit) ?? messageName(dbc, s.id, s.ext);
                  return (
                    <tr key={`${keyNum(s.id, s.ext)}.${s.startBit}.${s.length}.${s.motorola}`} aria-selected={sel === s} onClick={() => setSel(s)} style={{ cursor: "pointer" }}>
                      <td className="is-mono">{idText(s.id, s.ext)}</td>
                      <td>{fieldText(s)}{name && <div style={hint}>{name}</div>}</td>
                      <td className="is-num">{fmtNum(s.min)}</td><td className="is-num">{fmtNum(s.max)}</td><td className="is-num">{s.distinct}</td><td className="is-num">{Math.round(s.score * 100)}%</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          {sel && <FieldChart toDbc={toDbc} marks={marks} source={source} id={sel.id} ext={sel.ext} field={sel} fail={fail} openMessage={openMessage} />}
        </>
      )}
    </div>
  );
}

// ── One message ──

function Message({ marks, source, dbc, fail, message }: ToolProps & { message: { id: number; ext: boolean } | null }) {
  const [ids, setIds] = useState<Activity["rows"]>([]);
  const [sel, setSel] = useState<number | null>(message ? keyNum(message.id, message.ext) : null);
  const { data, ask } = useAnswer<IdDetails>(fail, source);
  useEffect(() => {
    let on = true;
    invoke<Activity>("analyze_activity", { source, bins: 1 }).then((a) => {
      if (!on) return;
      setIds(a.rows);
      setSel((s) => (s !== null && a.rows.some((r) => keyNum(r.id, r.ext) === s) ? s : a.rows[0] ? keyNum(a.rows[0].id, a.rows[0].ext) : null));
    }, fail);
    return () => { on = false; };
  }, [source, fail]);
  useEffect(() => { if (message) setSel(keyNum(message.id, message.ext)); }, [message]);
  const load = useCallback(() => { if (sel !== null) void ask("analyze_details", { source, key: sel }); }, [ask, source, sel]);
  useEffect(load, [load]);
  const d = data;
  return (
    <div style={{ ...col, flex: 1 }}>
      <div style={row}>
        <SheetSelect aria-label="Message" sheetTitle="Message" value={sel === null ? "" : String(sel)} onChange={(v) => setSel(Number(v))}
          options={ids.map((r) => { const name = messageName(dbc, r.id, r.ext); return { value: String(keyNum(r.id, r.ext)), label: `${idText(r.id, r.ext)}${name ? ` ${name}` : ""} · ${r.count.toLocaleString()} frames` }; })} />
        {source === "live" && <Button size="sm" onClick={load}>Refresh</Button>}
        {d && <span style={hint}>{d.count.toLocaleString()} frames, {d.lengths.join(" or ")} bytes{d.meanMs !== null && `, every ${periodText(d.meanMs)} on average (${periodText(d.minMs)} to ${periodText(d.maxMs)})`}</span>}
      </div>
      {d && (
        <div style={{ ...scrollCard, flex: 1, display: "flex", flexDirection: "column", gap: 12 }}>
          {d.intervals.length > 1 && (
            <div style={{ ...row, fontSize: "var(--fs-xs)", color: "var(--text-dim)" }}>
              <span>Time between frames:</span>
              {d.intervals.map(([ms, n]) => <Badge key={ms}>{ms === 0 ? "over 10 s" : `up to ${periodText(ms)}`}: {n.toLocaleString()}</Badge>)}
            </div>
          )}
          {d.bytes.map((b, i) => (
            <div key={i} style={{ display: "grid", gridTemplateColumns: "230px minmax(0, 1fr)", gap: 12, alignItems: "center", borderBottom: "1px solid var(--border)", paddingBottom: 8 }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: "var(--fs-xs)" }}>
                <div style={row}><strong style={{ fontSize: "var(--fs-sm)" }}>Byte {i}</strong><Badge title={KIND_TEXT[b.kind].title}>{KIND_TEXT[b.kind].text}</Badge></div>
                <BitHeat flips={d.flips.slice(i * 8, i * 8 + 8)} on={d.on.slice(i * 8, i * 8 + 8)} names={Array.from({ length: 8 }, (_, n) => signalAt(dbc, d.id, d.ext, i * 8 + n))} />
                <span className="mono" title={b.top.map(([v, n]) => `${hex2(v)}: ${n.toLocaleString()}`).join("\n")}>
                  {b.distinct === 1 ? hex2(b.min) : `${hex2(b.min)} to ${hex2(b.max)}, ${b.distinct} values`}
                </span>
              </div>
              {b.kind === "steady" ? <span style={hint}>Always {hex2(b.min)}</span> : <ValueChart marks={marks} points={b.series} t0={d.firstTs} height={72} range={[0, 255]} axis={i === d.bytes.length - 1} label={`Byte ${i}`} />}
            </div>
          ))}
          <span style={hint}>The squares are bits 7 to 0: the stronger the green, the more often the bit changes. Hover one for numbers. Charts of long recordings keep the peaks.</span>
        </div>
      )}
    </div>
  );
}

function BitHeat({ flips, on, names }: { flips: number[]; on: number[]; names: (string | null)[] }) {
  return (
    <div style={{ display: "flex", gap: 2 }}>
      {[7, 6, 5, 4, 3, 2, 1, 0].map((n) => (
        <span key={n} title={`Bit ${n}${names[n] ? ` (${names[n]})` : ""}: changes in ${(flips[n] * 100).toFixed(1)}% of frames, 1 in ${(on[n] * 100).toFixed(1)}%`}
          style={{
            width: 22, height: 18, borderRadius: 3, border: "1px solid var(--border)", textAlign: "center", lineHeight: "17px", fontSize: 10, color: "var(--text)",
            // The square root keeps rare changes visible beside a counter's lowest bit.
            background: flips[n] > 0 ? `color-mix(in srgb, var(--accent) ${Math.round(12 + 48 * Math.sqrt(flips[n]))}%, transparent)` : undefined,
          }}>{n}</span>
      ))}
    </div>
  );
}

function ActivityMap({ marks, source, dbc, fail, openMessage }: ToolProps) {
  const { data, ask } = useAnswer<Activity>(fail, source);
  const load = useCallback(() => void ask("analyze_activity", { source, bins: 300 }), [ask, source]);
  useEffect(load, [load]);
  const rows = useMemo(() => (data?.rows ?? []).map((r) => ({ label: idText(r.id, r.ext), bins: r.bins })), [data]);
  if (!data) return null;
  const seconds = (data.lastTs - data.firstTs) / 1e6;
  return (
    <div style={{ ...col, flex: 1 }}>
      <div style={row}>
        <Badge>{data.rows.length} IDs</Badge><Badge>{seconds.toFixed(1)} s</Badge>
        {source === "live" && <Button size="sm" onClick={load}>Refresh</Button>}
        <span style={hint}>Each row is one identifier over time; stronger green means more frames, against its own busiest moment. Gaps and bursts are messages sent on an event. Click a row to open it.</span>
      </div>
      <div style={{ ...scrollCard, flex: 1 }}>
        <ActivityChart rows={rows} seconds={seconds} marks={marks.map((m) => ({ at: (m.ts - data.firstTs) / 1e6, text: m.text })).filter((m) => m.at >= 0 && m.at <= seconds)} onPick={(i) => { const r = data.rows[i]; if (r) openMessage(r.id, r.ext); }} />
      </div>
      {dbc === null ? null : <span style={hint}>Names from {dbc.name} show in the Message view.</span>}
    </div>
  );
}

// ── Save part of a recording ──

const FORMATS = [
  { value: "candump", label: "candump", ext: "log" }, { value: "gvret", label: "GVRET CSV (SavvyCAN)", ext: "csv" }, { value: "asc", label: "Vector ASC", ext: "asc" },
  { value: "trc", label: "PCAN TRC", ext: "trc" }, { value: "csv", label: "CSV (this app)", ext: "csv" },
];

/** "7E8, 18FEF100" to backend keys; a message when one is not an identifier. */
export function parseKeys(text: string): number[] | string {
  const out: number[] = [];
  for (const t of text.split(/[\s,]+/).filter(Boolean)) {
    const h = t.replace(/^0x/i, "");
    const id = parseInt(h, 16);
    if (!/^[0-9a-f]{1,8}$/i.test(h) || id > 0x1fffffff) return `Not an identifier: ${t}`;
    out.push(keyNum(id, h.length > 3 || id > 0x7ff));
  }
  return out;
}

function SaveDialog({ open, onClose, source, requirePro, addLog }: { open: boolean; onClose: () => void; source: Source; requirePro: RequirePro; addLog: AddLog }) {
  const [format, setFormat] = useState("candump");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [ids, setIds] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const save = async () => {
    if (!requirePro("Trace export")) return;
    const keys = parseKeys(ids);
    if (typeof keys === "string") { setProblem(keys); return; }
    const [a, b] = [from, to].map((v) => (v.trim() === "" ? null : Number(v)));
    if (Number.isNaN(a) || Number.isNaN(b)) { setProblem("Times are seconds from the start, for example 12.5."); return; }
    const f = FORMATS.find((x) => x.value === format)!;
    try {
      const path = await pickSavePath(`can-part.${f.ext}`, { name: f.label, extensions: [f.ext] });
      if (!path) return;
      const n = await invoke<number>("trace_save", { request: { source, path, format, fromS: a, toS: b, keys } });
      addLog("info", `Saved ${n.toLocaleString()} frames to ${path}`);
      setProblem(null);
      onClose();
    } catch (e) { setProblem(String(e)); }
  };
  return (
    <Dialog open={open} onClose={onClose} title="Save part of the recording" width={420} footer={<><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" onClick={() => void save()}>Save</Button></>}>
      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <Field label="Format"><select className="vt-input" value={format} onChange={(e) => setFormat(e.target.value)}>{FORMATS.map((f) => <option key={f.value} value={f.value}>{f.label}</option>)}</select></Field>
        <div style={{ display: "flex", gap: 8 }}>
          <Field label="From (s)"><input className="vt-input" value={from} placeholder="start" onChange={(e) => setFrom(e.target.value)} /></Field>
          <Field label="To (s)"><input className="vt-input" value={to} placeholder="end" onChange={(e) => setTo(e.target.value)} /></Field>
        </div>
        <Field label="Only these IDs (hex, optional)"><input className="vt-input vt-input--mono" value={ids} placeholder="7E8, 18FEF100" onChange={(e) => setIds(e.target.value)} /></Field>
        <span style={hint}>Times count from the first frame. To split a recording, save it twice: up to a time, and from it.</span>
        {problem && <Callout tone="danger">{problem}</Callout>}
      </div>
    </Dialog>
  );
}
