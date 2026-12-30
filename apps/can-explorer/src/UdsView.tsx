import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Badge, Button, Callout, Dialog, EmptyState, Field, ProBadge, Segmented } from "@mactools/ui";
import { Pencil, Play, Plus, Search, Square, Trash2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { fmtNum, hex, idText, parseData } from "./can";
import { ValueChart } from "./charts";
import {
  EMPTY_CUSTOM, foldUds, loadCustom, onlyReads, parseRoute, riskText, routeText, sameRoute, saveCustom, toCustom,
  type Custom, type CustomForm, type DataValue, type Fault, type Route, type UdsCell, type UdsEvent, type UdsReply,
} from "./uds";
import FlashView from "./FlashView";
import { card, hint, row, th, type AddLog, type RequirePro } from "./ui";

interface Props { visible: boolean; connected: boolean; canSend: boolean; requirePro: RequirePro; addLog: AddLog }
type Part = "live" | "unit" | "raw" | "flash";

const hex4 = (n: number) => n.toString(16).toUpperCase().padStart(4, "0");
const labelRow: React.CSSProperties = { display: "flex", gap: 8, alignItems: "flex-end", flexWrap: "wrap" };

export default function UdsView({ visible, connected, canSend, requirePro, addLog }: Props) {
  const [part, setPart] = useState<Part>("unit");
  const [units, setUnits] = useState<Route[] | null>(null);
  const [route, setRoute] = useState<Route | null>(null);
  const [ext, setExt] = useState(false);
  const [tx, setTx] = useState("");
  const [rx, setRx] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [progress, setProgress] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [data, setData] = useState<DataValue[]>([]);
  const [asked, setAsked] = useState<string | null>(null);
  const [faults, setFaults] = useState<Fault[] | "silent" | null>(null);
  const [from, setFrom] = useState("0100");
  const [to, setTo] = useState("01FF");
  const [request, setRequest] = useState("22 F1 90");
  const [sure, setSure] = useState(false);
  const [replies, setReplies] = useState<{ q: string; a: string; ok: boolean }[]>([]);
  const [custom, setCustomState] = useState<CustomForm[]>(loadCustom);
  const setCustom = useCallback((l: CustomForm[]) => { setCustomState(l); saveCustom(l); }, []);
  const [editing, setEditing] = useState<CustomForm | null>(null);
  const [cells, setCells] = useState<Map<string, UdsCell>>(new Map());
  const [running, setRunning] = useState(false);
  const [chart, setChart] = useState<string | null>(null);
  const searching = useRef(false);

  useEffect(() => {
    const subs = [
      listen<{ done: number; found?: DataValue | null }>("can-uds-progress", ({ payload: p }) => {
        setProgress(p.done);
        if (p.found && searching.current) setData((d) => [...d, p.found!]);
      }),
      listen<UdsEvent>("can-uds", ({ payload: e }) => {
        if (e.stopped) { setRunning(false); if (e.error) setError(e.error); } else setCells((c) => foldUds(c, e));
      }),
    ];
    return () => subs.forEach((s) => void s.then((un) => un()));
  }, []);
  useEffect(() => {
    setUnits(null); setRoute(null); setData([]); setAsked(null); setFaults(null); setReplies([]); setCells(new Map()); setRunning(false); setError(null); setBusy(null);
  }, [connected]);
  // A confirmation is for the request it was given for.
  useEffect(() => setSure(false), [request, route]);

  const run = async (what: string, f: () => Promise<void>) => {
    setBusy(what);
    setProgress(0);
    setError(null);
    try { await f(); } catch (e) { setError(String(e)); } finally { setBusy(null); searching.current = false; }
  };
  const pick = (r: Route) => { setRoute(r); setData([]); setAsked(null); setFaults(null); };
  const find = () => run("find", async () => {
    setRunning(false);
    await invoke("uds_stop");
    const list = await invoke<Route[]>("uds_find", { ext });
    setUnits(list);
    if (list[0]) pick(list[0]);
    addLog("info", `UDS: ${list.length} control unit${list.length === 1 ? "" : "s"} found (${ext ? "29-bit" : "11-bit"})`);
  });
  const useManual = () => {
    const r = parseRoute(tx, rx);
    if (typeof r === "string") { setError(r); return; }
    setError(null);
    setUnits((u) => (u?.some((x) => sameRoute(r, x)) ? u : [...(u ?? []), r]));
    pick(r);
  };
  const identify = () => run("read", async () => {
    const d = await invoke<DataValue[]>("uds_read", { route, range: null });
    setData(d);
    setAsked("identification");
  });
  const search = () => {
    const [a, b] = [from, to].map((s) => (/^\s*(0x)?[0-9a-f]{1,4}\s*$/i.test(s) ? parseInt(s.trim().replace(/^0x/i, ""), 16) : NaN));
    if (Number.isNaN(a) || Number.isNaN(b) || a > b) { setError("The range is two hex numbers up to FFFF, for example 0100 to 01FF."); return; }
    void run("search", async () => {
      setData([]);
      setAsked(`${hex4(a)} to ${hex4(b)}`);
      searching.current = true;
      const d = await invoke<DataValue[]>("uds_read", { route, range: [a, b] });
      setData(d);
    });
  };
  const readFaults = () => run("faults", async () => { setFaults((await invoke<Fault[] | null>("uds_faults", { route })) ?? "silent"); });
  const bytes = parseData(request);
  const risky = typeof bytes !== "string" && bytes.length > 0 && !onlyReads(bytes);
  const send = () => run("raw", async () => {
    const r = await invoke<UdsReply>("uds_raw", { route, request, confirmed: sure });
    const a = r.data ? hex(r.data) : r.refused ? `refused: ${r.refused}` : "no answer";
    setReplies((l) => [{ q: `${idText(route!.tx, route!.ext)}: ${typeof bytes === "string" ? request : hex(bytes)}`, a, ok: !!r.data }, ...l].slice(0, 100));
    setSure(false);
  });
  const start = async () => {
    if (!requirePro("Live UDS values")) return;
    setError(null);
    try {
      await invoke("uds_start", { values: custom.map(toCustom).filter((c): c is Custom => typeof c !== "string"), rate: 10 });
      setRunning(true);
      setChart((c) => c ?? custom[0]?.key ?? null);
    } catch (e) { setError(String(e)); }
  };
  const stop = async () => { await invoke("uds_stop").catch(() => undefined); setRunning(false); };
  const edit = (f: Partial<CustomForm>) => setEditing({
    ...EMPTY_CUSTOM, ...(route ? { tx: idText(route.tx, route.ext), rx: idText(route.rx, route.ext) } : {}), ...f, key: f.key ?? `v${Date.now()}`,
  });

  if (!visible) return null;
  if (!connected || !canSend) {
    return <EmptyState title={connected ? "This connection only listens" : "Connect first"}
      description={connected ? "Diagnostics work by asking. Disconnect, switch Listen only off and connect again." : "Connect to a vehicle's bus, or try the simulator: it has a battery unit that speaks UDS."} />;
  }
  const chosen = custom.find((c) => c.key === chart);
  const points = chart ? cells.get(chart)?.points : undefined;

  return (
    <div style={{ display: "flex", flex: 1, minHeight: 0, gap: 8 }}>
      <div style={{ ...card, width: 230, flexShrink: 0, display: "flex", flexDirection: "column", gap: 8, overflow: "auto" }}>
        <strong style={{ fontSize: "var(--fs-sm)" }}>Control units</strong>
        <Segmented label="Identifiers" size="sm" value={ext ? "ext" : "std"} onChange={(v) => setExt(v === "ext")} options={[{ value: "std", label: "11-bit" }, { value: "ext", label: "29-bit" }]} />
        {busy === "find" ? <Button size="sm" variant="danger" onClick={() => void stop()}>Stop ({Math.round(progress * 100)}%)</Button>
          : <Button size="sm" variant={units ? undefined : "primary"} disabled={busy !== null} icon={<Search size={14} strokeWidth={1.75} />} onClick={() => void find()}>Find control units</Button>}
        {units?.map((u) => (
          <Button key={routeText(u)} size="sm" variant={sameRoute(route, u) ? "primary" : "ghost"} disabled={busy !== null} onClick={() => pick(u)}><span className="mono">{routeText(u)}</span></Button>
        ))}
        {units?.length === 0 && <span style={hint}>None answered. Switch the ignition fully on, try the other ID type, or enter the IDs yourself.</span>}
        {!units && <span style={hint}>Asks each diagnostic address in turn, about 15 seconds. The question (tester present) changes nothing. For vehicles, parked; not for machines with CANopen, which use the same IDs.</span>}
        <Field label="Or enter IDs: request"><input className="vt-input vt-input--mono" value={tx} placeholder="7E4" onChange={(e) => setTx(e.target.value)} /></Field>
        <Field label="Answer (optional)"><input className="vt-input vt-input--mono" value={rx} placeholder="7EC" onChange={(e) => setRx(e.target.value)} /></Field>
        <Button size="sm" disabled={!tx.trim() || busy !== null} onClick={useManual}>Use these IDs</Button>
      </div>
      <div style={{ display: "flex", flexDirection: "column", flex: 1, minWidth: 0, gap: 8 }}>
        <div style={row}>
          <Segmented label="What" value={part} onChange={(p) => { if (busy !== "flash") setPart(p); }} options={[{ value: "unit", label: "Read a unit" }, { value: "live", label: "Live values" }, { value: "raw", label: "Raw request" }, { value: "flash", label: "Write software" }]} />
          <span style={{ flex: 1 }} />
          {route && part !== "live" && <Badge title="Asked on the first ID, answered on the second">{routeText(route)}</Badge>}
        </div>
        {error && <Callout tone="danger">{error}</Callout>}
        {part !== "live" && !route ? <EmptyState title="Pick a control unit" description="Find the control units, or enter the IDs of one, on the left." /> : part === "unit" ? (
          <div style={{ ...card, flex: 1, minHeight: 0, overflow: "auto", display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={labelRow}>
              <Button disabled={busy !== null} onClick={() => void identify()}>{busy === "read" ? "Reading" : "Identify"}</Button>
              <Button disabled={busy !== null} onClick={() => void readFaults()}>{busy === "faults" ? "Reading" : "Read trouble codes"}</Button>
              <span style={{ width: 12 }} />
              <Field label="Search data from"><input className="vt-input vt-input--mono" style={{ width: 80 }} value={from} onChange={(e) => setFrom(e.target.value)} /></Field>
              <Field label="to"><input className="vt-input vt-input--mono" style={{ width: 80 }} value={to} onChange={(e) => setTo(e.target.value)} /></Field>
              {busy === "search" ? <Button variant="danger" onClick={() => void stop()}>Stop ({Math.round(progress * 100)}%)</Button> : <Button disabled={busy !== null} icon={<Search size={14} strokeWidth={1.75} />} onClick={search}>Search</Button>}
            </div>
            {faults && (
              <div style={row}>
                {faults === "silent" ? <span style={hint}>The unit did not answer the question about trouble codes, so this says nothing about faults.</span>
                  : faults.length === 0 ? <Badge tone="success">No trouble codes in this unit</Badge>
                    : faults.map((f, i) => <Badge key={i} tone={f.active || f.confirmed ? "danger" : "warn"}>{f.code} · {f.active ? "active" : f.confirmed ? "stored" : "pending"}</Badge>)}
              </div>
            )}
            {data.length > 0 ? (
              <table className="vt-table">
                <thead><tr><th style={th}>ID</th><th style={th}>Content</th><th style={th} /></tr></thead>
                <tbody>
                  {data.map((d) => (
                    <tr key={d.did}>
                      <td className="is-mono">{hex4(d.did)}{d.name && <div style={hint}>{d.name}</div>}</td>
                      <td style={{ wordBreak: "break-word" }}>{d.refused ? <span style={hint}>has it, but: {d.refused}</span> : <>{d.text && <div>{d.text}</div>}<span className="mono" style={d.text ? hint : undefined}>{hex(d.data) || "(empty)"}</span></>}</td>
                      <td className="is-num">{!d.refused && d.data.length > 0 && !d.text && <Button size="sm" onClick={() => { edit({ request: `22 ${hex4(d.did).slice(0, 2)} ${hex4(d.did).slice(2)}` }); setPart("live"); }}>Watch</Button>}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            ) : (
              <span style={hint}>
                {asked && busy === null ? `Nothing found in ${asked}. Units often keep live data in other ranges, such as 2000, D000 or F400.`
                  : "Identify reads part numbers, versions and the serial number. Search asks for each data ID in a range and lists the ones the unit has. Both only read. Then press Watch to turn one into a live value."}
              </span>
            )}
          </div>
        ) : part === "flash" && route ? (
          <FlashView route={route} busy={busy !== null} onBusy={(on) => { if (on) void stop(); setBusy(on ? "flash" : null); }} requirePro={requirePro} addLog={addLog} />
        ) : part === "raw" ? (
          <div style={{ ...card, flex: 1, minHeight: 0, overflow: "auto", display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={labelRow}>
              <div style={{ flex: 1, minWidth: 200 }}><Field label="Request (hex)"><input className="vt-input vt-input--mono" value={request} onChange={(e) => setRequest(e.target.value)} /></Field></div>
              <Button variant={risky ? "danger" : "primary"} disabled={busy !== null || typeof bytes === "string" || bytes.length === 0 || (risky && !sure)} onClick={() => void send()}>Send</Button>
            </div>
            {typeof bytes === "string" && <span style={hint}>{bytes}</span>}
            {risky && (
              <Callout tone="warn">
                <label style={{ display: "flex", gap: 8, alignItems: "flex-start" }}>
                  <input type="checkbox" checked={sure} onChange={(e) => setSure(e.target.checked)} />
                  <span>This request {riskText(bytes as number[])}. The vehicle is parked, it is mine or I may work on it, and I know what this does.</span>
                </label>
              </Callout>
            )}
            {replies.map((r, i) => <div key={i} className="mono" style={{ fontSize: "var(--fs-sm)", wordBreak: "break-all" }}><span style={{ color: "var(--text-dim)" }}>{r.q}</span><br />{r.ok ? r.a : <span style={{ color: "var(--text-muted)" }}>{r.a}</span>}</div>)}
            {replies.length === 0 && <span style={hint}>Type the service and its data without the length: the app splits long requests and joins long answers. Example: 22 F1 90 reads the VIN.</span>}
          </div>
        ) : (
          <>
            <div style={row}>
              {running ? <Button variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => void stop()}>Stop</Button>
                : <Button variant="primary" disabled={custom.length === 0 || busy !== null} icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void start()}>Start <ProBadge /></Button>}
              <Button disabled={running} icon={<Plus size={14} strokeWidth={1.75} />} onClick={() => edit({})}>Add value</Button>
              <span style={hint}>For values the car only gives on the maker's own request, such as battery charge or cell temperatures. Requests for many cars are shared in owner forums.</span>
            </div>
            <div style={{ ...card, flex: 1, minHeight: 120, overflow: "auto" }}>
              {custom.length === 0 ? <span style={hint}>No values yet. Add one from its request, or find data in a unit under Read a unit and press Watch.</span> : (
                <table className="vt-table">
                  <thead><tr><th style={th}>Value</th><th style={th} className="is-num">Now</th><th style={th}>Request</th><th style={th} /></tr></thead>
                  <tbody>
                    {custom.map((c) => {
                      const cell = cells.get(c.key);
                      const last = cell?.points[cell.points.length - 1];
                      return (
                        <tr key={c.key} aria-selected={chart === c.key} onClick={() => setChart(c.key)} style={{ cursor: "pointer" }}>
                          <td>{c.name}</td>
                          <td className="is-num">{cell?.problem ? <span style={hint}>{cell.problem}</span> : last ? `${fmtNum(Math.round(last[1] * 1000) / 1000)}${c.unit ? ` ${c.unit}` : ""}` : ""}</td>
                          <td className="is-mono" style={{ fontSize: "var(--fs-xs)" }}>{c.tx}: {c.request}</td>
                          <td className="is-num" style={{ whiteSpace: "nowrap" }}>
                            <Button size="sm" variant="ghost" aria-label={`Edit ${c.name}`} disabled={running} icon={<Pencil size={14} strokeWidth={1.75} />} onClick={(e) => { e.stopPropagation(); setEditing(c); }} />
                            <Button size="sm" variant="ghost" aria-label={`Remove ${c.name}`} disabled={running} icon={<Trash2 size={14} strokeWidth={1.75} />} onClick={(e) => { e.stopPropagation(); setCustom(custom.filter((x) => x.key !== c.key)); }} />
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              )}
            </div>
            {chosen && points && points.length > 1 && (
              <div style={{ ...card, flexShrink: 0 }}>
                <strong style={{ fontSize: "var(--fs-sm)" }}>{chosen.name}</strong> <span style={hint}>{chosen.unit}</span>
                <ValueChart points={points} t0={points[0][0]} height={120} label={chosen.name} />
              </div>
            )}
          </>
        )}
      </div>
      {editing && <CustomDialog form={editing} onClose={() => setEditing(null)} onSave={(f) => { setCustom(custom.some((c) => c.key === f.key) ? custom.map((c) => (c.key === f.key ? f : c)) : [...custom, f]); setEditing(null); }} />}
    </div>
  );
}

function CustomDialog({ form, onClose, onSave }: { form: CustomForm; onClose: () => void; onSave: (f: CustomForm) => void }) {
  const [f, setF] = useState(form);
  const [problem, setProblem] = useState<string | null>(null);
  const text = (label: string, k: "name" | "unit" | "tx" | "rx" | "request" | "byte" | "length" | "scale" | "offset", placeholder = "", mono = false) => (
    <div style={{ flex: 1, minWidth: 0 }}>
      <Field label={label}><input className={`vt-input${mono ? " vt-input--mono" : ""}`} value={f[k]} placeholder={placeholder} onChange={(e) => setF({ ...f, [k]: e.target.value })} /></Field>
    </div>
  );
  const save = () => {
    const c = toCustom(f);
    if (typeof c === "string") { setProblem(c); return; }
    if (!onlyReads(c.request)) { setProblem(`This request ${riskText(c.request)}, so it cannot be sent over and over.`); return; }
    onSave(f);
  };
  const line: React.CSSProperties = { display: "flex", gap: 8 };
  return (
    <Dialog open onClose={onClose} title="Live value" width={460} footer={<><Button variant="ghost" onClick={onClose}>Cancel</Button><Button variant="primary" onClick={save}>Save</Button></>}>
      <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={line}>{text("Name", "name", "Battery charge")}{text("Unit", "unit", "%")}</div>
        <div style={line}>{text("Request ID", "tx", "7E4", true)}{text("Answer ID", "rx", "7EC", true)}</div>
        {text("Request (hex)", "request", "22 01 01", true)}
        <div style={line}>{text("First byte", "byte")}{text("Bytes", "length")}{text("Scale", "scale")}{text("Offset", "offset")}</div>
        <div style={row}>
          <Segmented label="Byte order" size="sm" value={f.order} onChange={(order) => setF({ ...f, order })} options={[{ value: "big", label: "High byte first" }, { value: "little", label: "Low byte first" }]} />
          <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}><input type="checkbox" checked={f.signed} onChange={(e) => setF({ ...f, signed: e.target.checked })} /> Can be negative</label>
        </div>
        <span style={hint}>Bytes count from 0 after the ID the answer repeats: in 62 01 01 7C 0F A0, byte 0 is 7C. The value is the number times scale plus offset.</span>
        {problem && <Callout tone="danger">{problem}</Callout>}
      </div>
    </Dialog>
  );
}
