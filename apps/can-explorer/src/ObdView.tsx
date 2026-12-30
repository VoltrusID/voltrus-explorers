import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Badge, Button, Callout, EmptyState, Field, ProBadge } from "@mactools/ui";
import { Car, Play, Search, Square } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { fmtNum, idText } from "./can";
import { ValueChart } from "./charts";
import {
  KIND_LABEL, defaultItems, ecuText, foldObd, itemKey, noCodesText, silence,
  type ObdCell, type ObdEvent, type ObdPid, type ObdScan, type TroubleCodes,
} from "./obd";
import { card, hint, row, th, type AddLog, type RequirePro } from "./ui";

interface Props { visible: boolean; connected: boolean; canSend: boolean; requirePro: RequirePro; addLog: AddLog }

const hex2 = (n: number) => n.toString(16).toUpperCase().padStart(2, "0");

/** Stays mounted while another tab is open, so that values keep coming in. */
export default function ObdView({ visible, connected, canSend, requirePro, addLog }: Props) {
  const [pids, setPids] = useState<ObdPid[]>([]);
  const [scan, setScan] = useState<ObdScan | null>(null);
  const [codes, setCodes] = useState<TroubleCodes | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [cells, setCells] = useState<Map<string, ObdCell>>(new Map());
  const [running, setRunning] = useState(false);
  const [rate, setRate] = useState(20);
  const [busy, setBusy] = useState<"scan" | "codes" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [chart, setChart] = useState<string | null>(null);

  useEffect(() => { invoke<ObdPid[]>("obd_pids").then((p) => setPids(p ?? []), () => {}); }, []);
  useEffect(() => {
    const sub = listen<ObdEvent>("can-obd", ({ payload: e }) => {
      if (e.stopped) {
        setRunning(false);
        if (e.error) setError(e.error);
      } else setCells((c) => foldObd(c, e));
    });
    return () => { void sub.then((un) => un()); };
  }, []);
  useEffect(() => {
    setScan(null); setCodes(null); setCells(new Map()); setPicked(new Set()); setRunning(false); setError(null); setChart(null);
  }, [connected]);

  const known = useMemo(() => new Map(pids.map((p) => [p.pid, p])), [pids]);
  const ask = async <T,>(what: "scan" | "codes", f: () => Promise<T>, done: (r: T) => void) => {
    setBusy(what);
    setError(null);
    try { done(await f()); } catch (e) { setError(String(e)); } finally { setBusy(null); }
  };
  const check = () => {
    setRunning(false);
    setCodes(null);
    void ask("scan", () => invoke<ObdScan>("obd_scan"), (s) => {
      setScan(s);
      setCells(new Map());
      const d = defaultItems(s, known);
      setPicked(d);
      setChart([...d][0] ?? null);
      addLog("info", s.ecus.length ? `OBD-II: ${s.ecus.length} control unit${s.ecus.length === 1 ? "" : "s"} answered` : "OBD-II: no control unit answered");
    });
  };
  const start = async () => {
    if (!requirePro("Live OBD-II values") || !scan?.addressing) return;
    setError(null);
    const items = [...picked].map((k) => k.split(".").map(Number));
    try {
      await invoke("obd_start", { poll: { addressing: scan.addressing, items, rate } });
      setRunning(true);
    } catch (e) { setError(String(e)); }
  };
  const stop = async () => { await invoke("obd_stop").catch(() => undefined); setRunning(false); };

  if (!visible) return null;
  if (!connected || !canSend) {
    return (
      <EmptyState icon={<Car size={20} strokeWidth={1.75} />} title={connected ? "This connection only listens" : "Connect to a car first"}
        description={connected
          ? "OBD-II works by asking the car. Disconnect, switch Listen only off and connect again."
          : "Plug a CAN adapter into the car's OBD-II port (CAN high on pin 6, CAN low on pin 14), pick 500 kbit/s and connect. To try it without a car, use the simulator."} />
    );
  }
  const quiet = scan && scan.ecus.length === 0 ? silence(scan.heard) : null;
  const shownPid = chart ? known.get(Number(chart.split(".")[1])) : undefined;
  const shownCell = chart ? cells.get(chart) : undefined;

  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 8, overflow: "auto" }}>
      <div style={row}>
        <Button variant={scan ? undefined : "primary"} disabled={busy !== null} icon={<Search size={14} strokeWidth={1.75} />} onClick={check}>
          {busy === "scan" ? "Asking the car" : scan ? "Check again" : "Check the car"}
        </Button>
        {scan?.addressing && (
          <Button disabled={busy !== null} onClick={() => void ask("codes", () => invoke<TroubleCodes>("obd_codes", { addressing: scan.addressing }), setCodes)}>
            {busy === "codes" ? "Reading" : "Read trouble codes"}
          </Button>
        )}
        {scan?.vin && <Badge title="Vehicle identification number">VIN {scan.vin}</Badge>}
        {scan?.addressing && <Badge title="How the control units are addressed">{scan.addressing === "std" ? "11-bit" : "29-bit"}</Badge>}
        <span style={{ flex: 1 }} />
        <span style={hint}>Reads only: it never clears codes or changes anything in the car.</span>
      </div>
      {error && <Callout tone="danger">{error}</Callout>}
      {!scan && !error && (
        <span style={hint}>
          Switch the ignition on, then check the car: the app asks which control units answer and what they can tell, the VIN, and then the values you tick. Do this parked,
          or let someone else drive.
        </span>
      )}
      {quiet && (
        <Callout tone="warn">
          <strong>{quiet.title}</strong>
          <ul style={{ margin: "6px 0 0", paddingLeft: 18, display: "grid", gap: 4 }}>{quiet.checks.map((c) => <li key={c}>{c}</li>)}</ul>
        </Callout>
      )}
      {codes && (
        <div style={{ ...card, flexShrink: 0 }}>
          <strong style={{ fontSize: "var(--fs-sm)" }}>Trouble codes</strong>
          {codes.codes.length === 0 ? <div style={hint}>{noCodesText(codes)}</div> : (
            <div style={{ ...row, marginTop: 6 }}>
              {codes.codes.map((c, i) => <Badge key={i} tone={c.kind === "stored" ? "danger" : "warn"} title={`${KIND_LABEL[c.kind]}, control unit ${hex2(c.ecu)}`}>{c.code} · {KIND_LABEL[c.kind].toLowerCase()}</Badge>)}
            </div>
          )}
          {codes.notes.map((n) => <div key={n} style={hint}>{n}</div>)}
        </div>
      )}
      {scan && scan.ecus.length > 0 && (
        <>
          <div style={{ ...row, alignItems: "flex-end" }}>
            {running ? <Button variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => void stop()}>Stop</Button>
              : <Button variant="primary" disabled={picked.size === 0 || busy !== null} icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void start()}>Show live values <ProBadge /></Button>}
            <Field label="Requests per second">
              <select className="vt-input" value={rate} disabled={running} onChange={(e) => setRate(Number(e.target.value))}>{[5, 10, 20, 50].map((r) => <option key={r} value={r}>{r}</option>)}</select>
            </Field>
            <Badge>{picked.size} ticked</Badge>
            <span style={hint}>The fewer you tick, the faster each one updates. The answers are in the trace and in recordings too.</span>
          </div>
          <div style={{ ...card, flex: 1, minHeight: 160, overflow: "auto" }}>
            <table className="vt-table">
              <thead><tr><th style={th} /><th style={th}>Value</th><th style={th} className="is-num">Now</th><th style={th}>PID</th><th style={th} className="is-num">Answers</th></tr></thead>
              <tbody>
                {scan.ecus.map((e) => {
                  const list = e.pids.filter((p) => known.has(p));
                  const others = e.pids.length - list.length;
                  return [
                    <tr key={e.ecu}><td colSpan={5}><strong>{ecuText(e)}</strong> <span style={hint}>{idText(e.id, e.id > 0x7ff)}{others > 0 ? `, ${others} more status values not shown` : ""}{e.pids.length === 0 ? ", offers no standard values" : ""}</span></td></tr>,
                    ...list.map((p) => {
                      const key = itemKey(e.ecu, p);
                      const c = cells.get(key);
                      const info = known.get(p)!;
                      return (
                        <tr key={key} aria-selected={chart === key} onClick={() => setChart(key)} style={{ cursor: "pointer" }}>
                          <td><input type="checkbox" aria-label={info.values[0].name} checked={picked.has(key)} disabled={running} onClick={(ev) => ev.stopPropagation()}
                            onChange={(ev) => setPicked((s) => { const n = new Set(s); if (ev.target.checked) n.add(key); else n.delete(key); return n; })} /></td>
                          <td>{info.values.map((v) => v.name).join(" / ")}</td>
                          <td className="is-num">
                            {c?.refused ? <span style={hint}>refused: {c.refused}</span>
                              : c && c.misses >= 3 ? <span style={hint}>no answer</span>
                                : c?.series.length ? info.values.map((v, i) => `${fmtNum(Math.round((c.series[i]?.[c.series[i].length - 1]?.[1] ?? 0) * 100) / 100)}${v.unit ? ` ${v.unit}` : ""}`).join(" / ") : ""}
                          </td>
                          <td className="is-mono">{hex2(p)}</td>
                          <td className="is-num">{c?.answers || ""}</td>
                        </tr>
                      );
                    }),
                  ];
                })}
              </tbody>
            </table>
          </div>
          {shownPid && shownCell && (shownCell.series[0]?.length ?? 0) > 1 && (
            <div style={{ ...card, flexShrink: 0 }}>
              {shownPid.values.map((v, i) => shownCell.series[i] && (
                <div key={v.name}>
                  <strong style={{ fontSize: "var(--fs-sm)" }}>{v.name}</strong> <span style={hint}>{v.unit}</span>
                  <ValueChart points={shownCell.series[i]} t0={shownCell.series[i][0][0]} height={110} label={v.name} />
                </div>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}
