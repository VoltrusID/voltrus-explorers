import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  Badge,
  Button,
  DataTable,
  Dialog,
  EmptyState,
  Field,
  LogPanel,
  ProAboutRow,
  ProBadge,
  ReportProblemButton,
  Section,
  Segmented,
  SheetSelect,
  StatusBar,
  Tabs,
  Toolbar,
  UpdateAboutRow,
  UpdateBanner,
  openTextFile,
  saveTextFile,
  useProStatus,
} from "@mactools/ui";
import type { LogEntry } from "@mactools/ui";
import { Activity, Play, Plug, Square, Upload, Download, Zap } from "lucide-react";
import appIcon from "../src-tauri/icons/128x128.png";
import {
  appendCapped,
  applyAsdu,
  bySourceTime,
  clockTime,
  cotText,
  typeName,
  type Asdu,
  type FrameEvent,
  type MasterEvent,
  type PointRow,
  type SessionState,
  type SoeEntry,
} from "./model";
import { parseTagsCsv, tagIndex, tagsToCsv, type Tag } from "./tags";
import { TEMPLATES, driftStep, templateConfig, type StationTemplate } from "./templates";

/** Points shown live without Pro, as in DNP3 Explorer. */
const FREE_POINT_LIMIT = 10;
/** Events kept in the sequence-of-events list without Pro. */
const FREE_EVENT_LIMIT = 100;
const PRO_EVENT_LIMIT = 20_000;
const FRAME_LIMIT = 3000;
const TAGS_KEY = "iec104-explorer-tags";
const CONN_KEY = "iec104-explorer-connection";

interface ConnForm {
  host: string;
  port: number;
  ca: number;
  originator: number;
  k: number;
  w: number;
  t0: number;
  t1: number;
  t2: number;
  t3: number;
  /** Station clock zone, minutes from UTC. */
  tz: number;
  strict: boolean;
}

const DEFAULT_CONN: ConnForm = { host: "127.0.0.1", port: 2404, ca: 1, originator: 0, k: 12, w: 8, t0: 30, t1: 15, t2: 10, t3: 20, tz: 0, strict: true };

type CommandType = "single" | "double" | "step" | "setpointNormalized" | "setpointScaled" | "setpointFloat" | "bitstring";
type Phase = "select" | "execute" | "cancel";

interface CommandStep {
  phase: Phase;
  cause: string;
  negative: boolean;
  atMs: number;
}

interface CommandOutcome {
  steps: CommandStep[];
  ok: boolean;
  error: string | null;
}

interface StationPoint {
  ca: number;
  ioa: number;
  name: string;
  value: { kind: string; value: unknown };
  quality: number;
}

interface StationControl {
  ca: number;
  ioa: number;
  name: string;
  typeId: number;
  selectRequired: boolean;
  feedbackIoa: number | null;
  refuse: boolean;
}

interface StationStatus {
  points: StationPoint[];
  controls: StationControl[];
  startedConnections: number;
  bufferedEvents: number;
}

type StationEvent =
  | { type: "connected" | "started" | "stopped"; peer: string }
  | { type: "disconnected"; peer: string; reason: string }
  | { type: "request"; peer: string; request: string; answer: string }
  | { type: "log"; message: string };

function loadJson<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    return raw ? { ...fallback, ...JSON.parse(raw) } : fallback;
  } catch {
    return fallback;
  }
}

function loadTags(): Tag[] {
  try {
    const raw = localStorage.getItem(TAGS_KEY);
    return raw ? (JSON.parse(raw) as Tag[]) : [];
  } catch {
    return [];
  }
}

function commandPayload(type: CommandType, value: string): Record<string, unknown> {
  const n = Number(value);
  switch (type) {
    case "single":
    case "double":
      return { kind: type, on: value === "on" || value === "1" || value === "true" };
    case "step":
      return { kind: "step", higher: value === "higher" || value === "1" };
    case "setpointNormalized":
      return { kind: type, value: Math.max(-32768, Math.min(32767, Math.round(n * 32768))) };
    case "setpointScaled":
      return { kind: type, value: Math.max(-32768, Math.min(32767, Math.round(n))) };
    case "setpointFloat":
      return { kind: type, value: n };
    case "bitstring":
      return { kind: type, value: Math.max(0, Math.min(0xffffffff, Math.round(n))) >>> 0 };
  }
}

const mono: React.CSSProperties = { fontFamily: "var(--font-mono)", fontSize: "var(--fs-xs)" };
const boxStyle: React.CSSProperties = { ...mono, flex: 1, minHeight: 0, overflow: "auto", background: "var(--sunken)", border: "1px solid var(--border)", borderRadius: "var(--radius)" };
const cell: React.CSSProperties = { padding: "2px 8px", whiteSpace: "nowrap", verticalAlign: "top", textAlign: "left" };
const head: React.CSSProperties = { ...cell, position: "sticky", top: 0, background: "var(--surface)", color: "var(--text-muted)", fontWeight: 500 };

export default function App() {
  const { requirePro, pro } = useProStatus();
  const [mode, setMode] = useState<"master" | "station">("master");
  const [conn, setConn] = useState<ConnForm>(() => loadJson(CONN_KEY, DEFAULT_CONN));
  useEffect(() => localStorage.setItem(CONN_KEY, JSON.stringify(conn)), [conn]);
  const [connected, setConnected] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [started, setStarted] = useState(false);
  const [session, setSession] = useState<SessionState | null>(null);
  const [log, setLog] = useState<LogEntry[]>([]);
  const [frames, setFrames] = useState<FrameEvent[]>([]);
  const [soe, setSoe] = useState<SoeEntry[]>([]);
  const tableRef = useRef(new Map<string, PointRow>());
  const [tableVersion, setTableVersion] = useState(0);
  const [tags, setTags] = useState<Tag[]>(loadTags);
  useEffect(() => localStorage.setItem(TAGS_KEY, JSON.stringify(tags)), [tags]);
  const tagMap = useMemo(() => tagIndex(tags), [tags]);
  const [bottomTab, setBottomTab] = useState<"frames" | "events" | "session" | "log">("frames");
  const [giGroup, setGiGroup] = useState(0);
  const [readIoa, setReadIoa] = useState("");
  const [showInfo, setShowInfo] = useState(false);
  const [hexText, setHexText] = useState("");
  const [decoded, setDecoded] = useState<{ summary: string }[] | null>(null);

  // Command dialog
  const [cmdOpen, setCmdOpen] = useState(false);
  const [cmd, setCmd] = useState({ ca: 1, ioa: 2001, type: "double" as CommandType, value: "on", timeTag: false, qu: 0 });
  const [cmdSteps, setCmdSteps] = useState<CommandStep[]>([]);
  const [cmdResult, setCmdResult] = useState<string | null>(null);
  const [cmdBusy, setCmdBusy] = useState(false);

  // Simulator
  const [stationRunning, setStationRunning] = useState(false);
  const [stationPort, setStationPort] = useState(2404);
  const [templateId, setTemplateId] = useState(TEMPLATES[0].id);
  const [stationStatus, setStationStatus] = useState<StationStatus | null>(null);
  const [faults, setFaults] = useState({ withholdAcks: false, ignoreTestfr: false });
  const [drift, setDrift] = useState(false);
  const [burst, setBurst] = useState(200);
  const template: StationTemplate = TEMPLATES.find((t) => t.id === templateId) ?? TEMPLATES[0];

  const addLog = useCallback((direction: LogEntry["direction"], message: string) => {
    setLog((prev) => appendCapped(prev, [{ timestamp: Date.now(), direction, message }], 5000));
  }, []);

  // Events from the backend.
  useEffect(() => {
    const pendingFrames: FrameEvent[] = [];
    const pendingSoe: SoeEntry[] = [];
    let timer: number | null = null;
    const eventLimit = pro ? PRO_EVENT_LIMIT : FREE_EVENT_LIMIT;
    const flush = () => {
      timer = null;
      const f = pendingFrames.splice(0);
      const s = pendingSoe.splice(0);
      if (f.length) setFrames((prev) => appendCapped(prev, f, FRAME_LIMIT));
      if (s.length) setSoe((prev) => appendCapped(prev, s, eventLimit));
      setTableVersion((v) => v + 1);
    };
    const later = () => { if (timer == null) timer = window.setTimeout(flush, 100); };
    const offFrame = listen<FrameEvent>("iec104-frame", (e) => { pendingFrames.push(e.payload); later(); });
    const offMaster = listen<MasterEvent>("iec104-event", (e) => {
      const ev = e.payload;
      switch (ev.type) {
        case "started": setStarted(true); addLog("rx", "STARTDT confirmed: data transfer started"); break;
        case "stopped": setStarted(false); addLog("rx", "STOPDT confirmed: data transfer stopped"); break;
        case "state": setSession(ev); break;
        case "warning": addLog("error", `Protocol: ${ev.message}`); break;
        case "undecodable": addLog("error", `Undecodable ASDU: ${ev.error}`); break;
        case "closed":
          setConnected(false); setStarted(false); setSession(null);
          addLog("error", `Connection closed: ${ev.reason}`);
          break;
        case "asdu": {
          const asdu = ev as unknown as Asdu;
          pendingSoe.push(...applyAsdu(tableRef.current, asdu, Date.now(), conn.tz));
          if (asdu.typeId >= 45) addLog(asdu.cot.negative ? "error" : "rx", `${typeName(asdu.typeId)} ${cotText(asdu.cot)} CA ${asdu.ca}${asdu.objects[0] ? ` IOA ${asdu.objects[0].ioa}` : ""}`);
          if (asdu.typeId === 70) addLog("info", `End of initialisation from CA ${asdu.ca}`);
          later();
          break;
        }
      }
    });
    const offStation = listen<StationEvent>("iec104-station", (e) => {
      const ev = e.payload;
      if (ev.type === "request") addLog("rx", `${ev.peer}: ${ev.request} → ${ev.answer}`);
      else if (ev.type === "log") addLog("info", ev.message);
      else if (ev.type === "disconnected") addLog("info", `${ev.peer} disconnected: ${ev.reason}`);
      else addLog("info", `${ev.peer} ${ev.type}`);
    });
    return () => {
      if (timer != null) window.clearTimeout(timer);
      offFrame.then((f) => f());
      offMaster.then((f) => f());
      offStation.then((f) => f());
    };
  }, [addLog, conn.tz, pro]);

  // ── Master actions ──
  const connect = async () => {
    setConnecting(true);
    tableRef.current.clear();
    setTableVersion((v) => v + 1);
    try {
      await invoke("connect", {
        config: {
          host: conn.host.trim(),
          port: conn.port,
          originator: conn.originator,
          autoStart: true,
          session: { k: conn.k, w: conn.w, t0Ms: conn.t0 * 1000, t1Ms: conn.t1 * 1000, t2Ms: conn.t2 * 1000, t3Ms: conn.t3 * 1000, strict: conn.strict },
        },
      });
      setConnected(true);
      addLog("info", `Connected to ${conn.host}:${conn.port}, STARTDT sent`);
    } catch (e) {
      addLog("error", `Connect failed: ${String(e)}`);
    } finally {
      setConnecting(false);
    }
  };

  const run = async (label: string, f: () => Promise<unknown>) => {
    try {
      const r = await f();
      addLog("tx", typeof r === "string" ? `${label}: ${r}` : label);
    } catch (e) {
      addLog("error", `${label} failed: ${String(e)}`);
    }
  };

  const runCommand = async (phase: Phase | "all") => {
    if (!requirePro("Commands (select and execute)")) return;
    setCmdBusy(true);
    setCmdResult(null);
    const request = {
      ca: cmd.ca,
      ioa: cmd.ioa,
      command: commandPayload(cmd.type, cmd.value),
      mode: phase === "all" ? "selectExecute" : "direct",
      timeTag: cmd.timeTag,
      qu: cmd.qu,
      actconTimeoutMs: conn.t1 * 1000,
      acttermTimeoutMs: 30_000,
    };
    try {
      if (phase === "all") {
        const outcome = await invoke<CommandOutcome>("command", { request });
        setCmdSteps(outcome.steps);
        setCmdResult(outcome.ok ? "Accepted and terminated. Check the position point for the result." : (outcome.error ?? "Failed"));
      } else {
        const step = await invoke<CommandStep>("command_phase", { request, phase });
        setCmdSteps((prev) => [...prev, step]);
        setCmdResult(step.negative ? `${phase} refused (${step.cause})` : `${phase}: ${step.cause}`);
      }
    } catch (e) {
      setCmdResult(String(e));
    } finally {
      setCmdBusy(false);
    }
  };

  // ── Simulator ──
  const refreshStation = useCallback(async () => {
    try {
      setStationStatus(await invoke<StationStatus>("station_status"));
    } catch {
      /* stopped */
    }
  }, []);

  useEffect(() => {
    if (!stationRunning) return;
    const t = window.setInterval(refreshStation, 700);
    return () => window.clearInterval(t);
  }, [stationRunning, refreshStation]);

  useEffect(() => {
    if (!stationRunning || !drift) return;
    const t = window.setInterval(() => {
      const current = new Map((stationStatus?.points ?? []).map((p) => [p.ioa, p]));
      for (const p of template.points) {
        if (!p.drift) continue;
        const now = current.get(p.ioa)?.value.value;
        const base = typeof now === "number" ? now : Number(p.value.value);
        invoke("station_set_value", { ca: template.ca, ioa: p.ioa, value: driftStep(base, p.drift, Math.random()) }).catch(() => {});
      }
    }, 1000);
    return () => window.clearInterval(t);
  }, [stationRunning, drift, template, stationStatus]);

  const startStation = async () => {
    if (!requirePro("Controlled station simulator")) return;
    try {
      const port = await invoke<number>("station_start", { config: templateConfig(template, stationPort) });
      setStationRunning(true);
      addLog("info", `Simulator "${template.name}" listening on port ${port}, CA ${template.ca}`);
      refreshStation();
    } catch (e) {
      addLog("error", `Simulator start failed: ${String(e)}`);
    }
  };

  const stopStation = async () => {
    await invoke("station_stop").catch(() => {});
    setStationRunning(false);
    setStationStatus(null);
    setDrift(false);
    addLog("info", "Simulator stopped");
  };

  // ── Tags ──
  const importTags = async () => {
    if (!requirePro("Tag list CSV import")) return;
    try {
      const file = await openTextFile();
      if (!file) return;
      const { tags: imported, errors } = parseTagsCsv(file.text);
      errors.forEach((m) => addLog("error", `${file.path}: ${m}`));
      if (imported.length) setTags(imported);
      addLog("info", `Imported ${imported.length} tags from ${file.path}`);
    } catch (e) {
      addLog("error", `Tag import failed: ${String(e)}`);
    }
  };

  const exportTags = async () => {
    if (!requirePro("Tag list CSV export")) return;
    const rows = tags.length > 0 ? tags : [...tableRef.current.values()].map((r) => ({ name: "", ca: r.ca, ioa: r.ioa, type: r.typeId, unit: "", description: "", group: 0 }));
    try {
      const path = await saveTextFile("iec104-tags.csv", tagsToCsv(rows));
      if (path) addLog("info", `Exported ${rows.length} tags to ${path}`);
    } catch (e) {
      addLog("error", `Tag export failed: ${String(e)}`);
    }
  };

  // ── Table data ──
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const rows = useMemo(() => [...tableRef.current.values()].sort((a, b) => a.ca - b.ca || a.ioa - b.ioa), [tableVersion]);
  const shownRows = pro ? rows : rows.slice(0, FREE_POINT_LIMIT);
  const hidden = rows.length - shownRows.length;
  const tableData = shownRows.map((r) => {
    const tag = tagMap.get(r.key);
    return {
      ca: r.ca,
      ioa: r.ioa,
      name: tag?.name ?? "",
      type: typeName(r.typeId),
      value: tag?.unit ? `${r.value} ${tag.unit}` : r.value,
      quality: r.quality.join(" ") || "OK",
      station: r.sourceMs != null ? clockTime(r.sourceMs) + (r.timeInvalid ? " IV" : "") : "",
      received: clockTime(r.receivedMs),
      cot: r.cot,
      updates: r.updates,
    };
  });
  const columns = [
    { key: "ca", label: "CA", width: "50px", align: "right" as const },
    { key: "ioa", label: "IOA", width: "70px", align: "right" as const },
    { key: "name", label: "Name", width: "150px" },
    { key: "type", label: "Type", width: "100px" },
    { key: "value", label: "Value", align: "right" as const },
    { key: "quality", label: "Quality", width: "90px" },
    { key: "station", label: "Station time", width: "110px" },
    { key: "received", label: "Received", width: "110px" },
    { key: "cot", label: "COT", width: "80px" },
    { key: "updates", label: "#", width: "50px", align: "right" as const },
  ];

  const stationRows = (stationStatus?.points ?? []).map((p) => ({
    ca: p.ca,
    ioa: p.ioa,
    name: p.name,
    kind: p.value.kind,
    value: String(p.value.value),
    quality: p.quality,
  }));

  // ── Sidebar ──
  const num = (k: keyof ConnForm) => (e: React.ChangeEvent<HTMLInputElement>) => setConn({ ...conn, [k]: Number(e.target.value) });
  const masterSidebar = (
    <>
      <Section title="Controlled station">
        <Field label="Host">
          <input className="vt-input vt-input--mono" value={conn.host} disabled={connected} onChange={(e) => setConn({ ...conn, host: e.target.value })} aria-label="Host" />
        </Field>
        <div className="vt-field-row">
          <Field label="Port"><input className="vt-input vt-input--mono" type="number" value={conn.port} disabled={connected} onChange={num("port")} /></Field>
          <Field label="CA"><input className="vt-input vt-input--mono" type="number" value={conn.ca} onChange={num("ca")} /></Field>
        </div>
        <details>
          <summary style={{ fontSize: "var(--fs-xs)", color: "var(--text-muted)", cursor: "pointer" }}>Parameters (k, w, t0-t3, originator, clock zone)</summary>
          <div style={{ display: "grid", gridTemplateColumns: "repeat(3, minmax(0, 1fr))", gap: 6, marginTop: 6 }}>
            <Field label="k"><input className="vt-input vt-input--mono" type="number" value={conn.k} disabled={connected} onChange={num("k")} /></Field>
            <Field label="w"><input className="vt-input vt-input--mono" type="number" value={conn.w} disabled={connected} onChange={num("w")} /></Field>
            <Field label="Orig."><input className="vt-input vt-input--mono" type="number" value={conn.originator} disabled={connected} onChange={num("originator")} /></Field>
            <Field label="t0 s"><input className="vt-input vt-input--mono" type="number" value={conn.t0} disabled={connected} onChange={num("t0")} /></Field>
            <Field label="t1 s"><input className="vt-input vt-input--mono" type="number" value={conn.t1} disabled={connected} onChange={num("t1")} /></Field>
            <Field label="t2 s"><input className="vt-input vt-input--mono" type="number" value={conn.t2} disabled={connected} onChange={num("t2")} /></Field>
            <Field label="t3 s"><input className="vt-input vt-input--mono" type="number" value={conn.t3} disabled={connected} onChange={num("t3")} /></Field>
            <Field label="UTC ±min"><input className="vt-input vt-input--mono" type="number" value={conn.tz} onChange={num("tz")} aria-label="Station clock offset from UTC in minutes" /></Field>
          </div>
          <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-xs)", marginTop: 6 }}>
            <input type="checkbox" checked={conn.strict} disabled={connected} onChange={(e) => setConn({ ...conn, strict: e.target.checked })} />
            Close on protocol errors (strict)
          </label>
        </details>
        {!connected ? (
          <Button variant="primary" block loading={connecting} icon={<Plug size={14} strokeWidth={1.75} />} onClick={connect}>Connect</Button>
        ) : (
          <Button variant="danger" block icon={<Square size={14} strokeWidth={1.75} />} onClick={() => invoke("disconnect").then(() => { setConnected(false); setStarted(false); addLog("info", "Disconnected"); })}>Disconnect</Button>
        )}
      </Section>
      {connected && (
        <>
          <Section title="Link">
            <div style={{ display: "grid", gridTemplateColumns: "repeat(3, minmax(0, 1fr))", gap: 6 }}>
              <Button size="sm" onClick={() => run("STARTDT act", () => invoke("start_dt"))}>STARTDT</Button>
              <Button size="sm" onClick={() => run("STOPDT act", () => invoke("stop_dt"))}>STOPDT</Button>
              <Button size="sm" onClick={() => run("TESTFR act", () => invoke("test_fr"))}>TESTFR</Button>
            </div>
          </Section>
          <Section title="Requests">
            <div className="vt-field-row">
              <Field label="Interrogation">
                <SheetSelect
                  aria-label="Interrogation group"
                  sheetTitle="Interrogation"
                  value={giGroup}
                  options={[{ value: 0, label: "Station (QOI 20)" }, ...Array.from({ length: 16 }, (_, i) => ({ value: i + 1, label: `Group ${i + 1} (QOI ${21 + i})` }))]}
                  onChange={(v) => setGiGroup(v)}
                />
              </Field>
              <Button size="sm" onClick={() => run(giGroup === 0 ? "General interrogation" : `Group ${giGroup} interrogation`, () => invoke("interrogation", { ca: conn.ca, qoi: 20 + giGroup }))}>Send</Button>
            </div>
            <div className="vt-field-row">
              <Field label="Read IOA"><input className="vt-input vt-input--mono" value={readIoa} onChange={(e) => setReadIoa(e.target.value)} aria-label="IOA to read" /></Field>
              <Button size="sm" disabled={!/^\d+$/.test(readIoa)} onClick={() => run(`Read IOA ${readIoa}`, () => invoke("read_point", { ca: conn.ca, ioa: Number(readIoa) }))}>Read</Button>
            </div>
            <Button size="sm" block onClick={() => requirePro("Counter interrogation") && run("Counter interrogation (general, read)", () => invoke("counter_interrogation", { ca: conn.ca, qcc: 5 }))}>Counter interrogation {!pro && <ProBadge />}</Button>
            <Button size="sm" block onClick={() => requirePro("Counter interrogation") && run("Counter freeze (general, with reset)", () => invoke("counter_interrogation", { ca: conn.ca, qcc: 5 | (2 << 6) }))}>Freeze counters with reset {!pro && <ProBadge />}</Button>
            <Button size="sm" block onClick={() => requirePro("Clock synchronisation") && run("Clock sync", () => invoke<string>("clock_sync", { ca: conn.ca, offsetMinutes: conn.tz }))}>Clock sync (this computer) {!pro && <ProBadge />}</Button>
            <Button size="sm" block onClick={() => requirePro("Test command") && run("Test command", () => invoke<string>("test_command", { ca: conn.ca, counter: Math.floor(Math.random() * 65536) }))}>Test command {!pro && <ProBadge />}</Button>
            <Button size="sm" block variant="primary" icon={<Zap size={14} strokeWidth={1.75} />} onClick={() => { if (requirePro("Commands (select and execute)")) { setCmd((c) => ({ ...c, ca: conn.ca })); setCmdSteps([]); setCmdResult(null); setCmdOpen(true); } }}>Command… {!pro && <ProBadge />}</Button>
          </Section>
        </>
      )}
      <Section title="Tag list" meta={`${tags.length} tags`}>
        <div className="vt-field-row">
          <Button size="sm" icon={<Upload size={14} strokeWidth={1.75} />} onClick={importTags}>Import CSV</Button>
          <Button size="sm" icon={<Download size={14} strokeWidth={1.75} />} onClick={exportTags}>Export CSV</Button>
        </div>
      </Section>
    </>
  );

  const stationSidebar = (
    <>
      <Section title="Simulated station" meta={<ProBadge />}>
        <Field label="Template">
          <SheetSelect aria-label="Station template" sheetTitle="Station template" value={templateId} options={TEMPLATES.map((t) => ({ value: t.id, label: t.name }))} onChange={(v) => setTemplateId(v)} />
        </Field>
        <p style={{ margin: 0, fontSize: "var(--fs-xs)", color: "var(--text-muted)", lineHeight: 1.5 }}>{template.description}. CA {template.ca}.</p>
        <Field label="TCP port"><input className="vt-input vt-input--mono" type="number" value={stationPort} disabled={stationRunning} onChange={(e) => setStationPort(Number(e.target.value))} /></Field>
        {!stationRunning ? (
          <Button variant="primary" block icon={<Play size={14} strokeWidth={1.75} />} onClick={startStation}>Start simulator</Button>
        ) : (
          <Button variant="danger" block icon={<Square size={14} strokeWidth={1.75} />} onClick={stopStation}>Stop simulator</Button>
        )}
        {stationStatus && (
          <p style={{ margin: 0, fontSize: "var(--fs-xs)", color: "var(--text-muted)" }}>
            {stationStatus.startedConnections} started connection(s), {stationStatus.bufferedEvents} events buffered
          </p>
        )}
      </Section>
      {stationRunning && (
        <Section title="Process and faults">
          <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
            <input type="checkbox" checked={drift} onChange={(e) => setDrift(e.target.checked)} /> Measured values drift
          </label>
          <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
            <input type="checkbox" checked={faults.withholdAcks} onChange={(e) => { const f = { ...faults, withholdAcks: e.target.checked }; setFaults(f); invoke("station_faults", f); }} /> Withhold acknowledgements (master t1)
          </label>
          <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
            <input type="checkbox" checked={faults.ignoreTestfr} onChange={(e) => { const f = { ...faults, ignoreTestfr: e.target.checked }; setFaults(f); invoke("station_faults", f); }} /> Ignore TESTFR
          </label>
          <div className="vt-field-row">
            <Field label="Event burst"><input className="vt-input vt-input--mono" type="number" value={burst} onChange={(e) => setBurst(Number(e.target.value))} /></Field>
            <Button size="sm" icon={<Activity size={14} strokeWidth={1.75} />} onClick={() => run(`Event burst of ${burst}`, () => invoke("station_burst", { count: burst }))}>Send</Button>
          </div>
          {stationStatus?.controls.map((c) => (
            <label key={c.ioa} style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={c.refuse} onChange={(e) => invoke("station_set_refuse", { ca: c.ca, ioa: c.ioa, refuse: e.target.checked }).then(refreshStation)} />
              Interlock: refuse {c.name} (IOA {c.ioa})
            </label>
          ))}
        </Section>
      )}
    </>
  );

  // ── Main area ──
  const masterTable = rows.length === 0 ? (
    <EmptyState
      title={connected ? "No points yet" : "Not connected"}
      description={connected ? "Run a general interrogation, or wait for spontaneous data." : "Enter the station's address and connect. A simulator runs in the Simulator mode."}
    />
  ) : (
    <>
      <DataTable columns={columns} data={tableData} renderCell={(key, row) => (["ioa", "ca", "value", "station", "received", "updates"].includes(key) ? <span className="mono">{String(row[key] ?? "")}</span> : String(row[key] ?? ""))} />
      {hidden > 0 && (
        <div style={{ padding: 8, fontSize: "var(--fs-xs)", color: "var(--text-muted)" }}>
          {hidden} more point(s) received. <Button size="sm" variant="ghost" onClick={() => requirePro("More than 10 live points", "points")}>Show all with Pro</Button>
        </div>
      )}
    </>
  );

  const stationTable = !stationRunning ? (
    <EmptyState title="Simulator not running" description="Pick a template and start the simulator; a master (this app in Master mode, or any other) can then connect." />
  ) : (
    <DataTable
      columns={[
        { key: "ioa", label: "IOA", width: "70px", align: "right" as const },
        { key: "name", label: "Name", width: "180px" },
        { key: "kind", label: "Kind", width: "80px" },
        { key: "value", label: "Value", align: "right" as const },
        { key: "set", label: "Set", width: "150px" },
        { key: "quality", label: "Quality", width: "170px" },
      ]}
      data={stationRows}
      renderCell={(key, row) => {
        const ca = Number(row.ca), ioa = Number(row.ioa);
        if (key === "set") {
          return (
            <input
              className="vt-input vt-input--mono"
              placeholder="value, Enter"
              aria-label={`New value for IOA ${ioa}`}
              onKeyDown={(e) => {
                if (e.key !== "Enter") return;
                const raw = (e.target as HTMLInputElement).value.trim();
                const map: Record<string, number> = { on: row.kind === "double" ? 2 : 1, off: row.kind === "double" ? 1 : 0, intermediate: 0, faulty: 3 };
                const v = raw.toLowerCase() in map ? map[raw.toLowerCase()] : Number(raw);
                if (!Number.isFinite(v)) return;
                invoke("station_set_value", { ca, ioa, value: v }).then(refreshStation).catch((err) => addLog("error", String(err)));
                (e.target as HTMLInputElement).value = "";
              }}
            />
          );
        }
        if (key === "quality") {
          const q = Number(row.quality);
          return (
            <span style={{ display: "flex", gap: 4 }}>
              {([[0x80, "IV"], [0x40, "NT"], [0x20, "SB"], [0x10, "BL"]] as [number, string][]).map(([bit, name]) => (
                <label key={name} style={{ display: "flex", gap: 2, alignItems: "center", fontSize: "var(--fs-xs)" }}>
                  <input type="checkbox" checked={(q & bit) !== 0} onChange={() => invoke("station_set_quality", { ca, ioa, quality: q ^ bit }).then(refreshStation)} aria-label={`${name} on IOA ${ioa}`} />
                  {name}
                </label>
              ))}
            </span>
          );
        }
        return key === "value" || key === "ioa" ? <span className="mono">{String(row[key] ?? "")}</span> : String(row[key] ?? "");
      }}
    />
  );

  const framesPanel = (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 6 }}>
      <div style={{ display: "flex", gap: 6, alignItems: "flex-start" }}>
        <textarea className="vt-input vt-input--mono" rows={2} style={{ flex: 1, resize: "vertical" }} placeholder="Paste hex to decode: frames from 68 or a bare ASDU" value={hexText} onChange={(e) => setHexText(e.target.value)} aria-label="Hex to decode" />
        <Button size="sm" onClick={() => invoke<{ summary: string }[]>("decode_hex", { text: hexText }).then(setDecoded).catch((e) => setDecoded([{ summary: String(e) }]))}>Decode</Button>
        <Button size="sm" variant="ghost" onClick={() => setFrames([])}>Clear</Button>
      </div>
      {decoded && (
        <div style={{ ...mono, padding: 6, background: "var(--sunken)", borderRadius: "var(--radius)" }}>
          {decoded.length === 0 ? "Nothing to decode" : decoded.map((d, i) => <div key={i}>{d.summary}</div>)}
        </div>
      )}
      <div style={boxStyle} role="log" aria-label="Frame log">
        <table style={{ borderCollapse: "collapse", width: "100%" }}>
          <thead>
            <tr><th style={head}>Time</th><th style={head}>Side</th><th style={head}>Dir</th><th style={head}>Decoded</th><th style={head}>Octets (hex)</th></tr>
          </thead>
          <tbody>
            {frames.map((f, i) => (
              <tr key={i}>
                <td style={cell}>{clockTime(f.atMs)}</td>
                <td style={cell}>{f.side}</td>
                <td style={{ ...cell, color: f.sent ? "var(--accent-text)" : undefined }}>{f.sent ? "TX" : "RX"}</td>
                <td style={cell}>{f.summary}</td>
                <td style={{ ...cell, color: "var(--text-muted)", whiteSpace: "normal", wordBreak: "break-all" }}>{f.hex}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );

  const ordered = useMemo(() => bySourceTime(soe), [soe]);
  const eventsPanel = (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 6 }}>
      <div style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-xs)", color: "var(--text-muted)" }}>
        {soe.length} time-tagged events{!pro && ` (last ${FREE_EVENT_LIMIT} without Pro)`}, in the order they happened at the station
        <span style={{ flex: 1 }} />
        <Button size="sm" variant="ghost" onClick={() => setSoe([])}>Clear</Button>
      </div>
      <div style={boxStyle} role="log" aria-label="Sequence of events">
        <table style={{ borderCollapse: "collapse", width: "100%" }}>
          <thead>
            <tr><th style={head}>Station time</th><th style={head}>Received</th><th style={head}>Delay</th><th style={head}>CA/IOA</th><th style={head}>Name</th><th style={head}>Value</th><th style={head}>Quality</th><th style={head}>COT</th></tr>
          </thead>
          <tbody>
            {ordered.map((e, i) => (
              <tr key={i}>
                <td style={cell}>{clockTime(e.sourceMs)}{e.timeInvalid ? " IV" : ""}</td>
                <td style={{ ...cell, color: "var(--text-muted)" }}>{clockTime(e.receivedMs)}</td>
                <td style={{ ...cell, color: "var(--text-muted)" }}>{e.sourceMs != null ? `${e.receivedMs - e.sourceMs} ms` : ""}</td>
                <td style={cell}>{e.ca}/{e.ioa}</td>
                <td style={cell}>{tagMap.get(`${e.ca}:${e.ioa}`)?.name ?? ""}</td>
                <td style={cell}>{e.value}</td>
                <td style={cell}>{e.quality.join(" ")}</td>
                <td style={cell}>{e.cot}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );

  const bar = (value: number, max: number) => (
    <div style={{ height: 6, background: "var(--sunken)", borderRadius: 3, overflow: "hidden" }}>
      <div style={{ width: `${Math.min(100, (value / Math.max(1, max)) * 100)}%`, height: "100%", background: value >= max ? "var(--danger, var(--accent))" : "var(--accent)" }} />
    </div>
  );
  const secs = (ms: number | null) => (ms == null ? "–" : `${(ms / 1000).toFixed(1)} s`);
  const sessionPanel = !session ? (
    <EmptyState compact title="No session" description="Connect to see sequence numbers, the k and w windows and the t1, t2 and t3 timers live." />
  ) : (
    <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(220px, 1fr))", gap: 12, padding: 8, fontSize: "var(--fs-sm)" }}>
      <div>
        <div style={{ color: "var(--text-muted)" }}>State</div>
        <Badge tone={session.started ? "success" : "warn"}>{session.started ? "started" : "stopped"}</Badge>
        {session.pendingU && <Badge tone="info"> waiting: {session.pendingU}</Badge>}
      </div>
      <div className="mono">V(S) {session.vs} · V(R) {session.vr} · acked to {session.ack}</div>
      <div>
        <div>k window: {session.unackedSent} / {session.k} unacknowledged sent</div>
        {bar(session.unackedSent, session.k)}
      </div>
      <div>
        <div>w: {session.unackedReceived} / {session.w} received, not yet acknowledged</div>
        {bar(session.unackedReceived, session.w)}
      </div>
      <div className="mono">t1 {secs(session.t1LeftMs)} · t2 {secs(session.t2LeftMs)} · t3 {secs(session.t3LeftMs)}</div>
      <div>{session.queued} ASDU(s) queued</div>
    </div>
  );

  // ── Render ──
  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100vh", background: "var(--bg)", color: "var(--text)" }}>
      <Toolbar
        title="IEC 104 Explorer"
        icon={appIcon}
        connected={mode === "master" ? connected : stationRunning}
        context={mode === "master" && connected ? `${conn.host}:${conn.port}` : undefined}
        onInfo={() => setShowInfo(true)}
      />
      <UpdateBanner />
      <div style={{ display: "flex", flex: 1, overflow: "hidden" }}>
        <aside className="vt-sidebar" style={{ width: 290, flexShrink: 0, borderRight: "1px solid var(--border)" }}>
          <Section title="Mode">
            <Segmented
              label="Mode"
              block
              value={mode}
              options={[{ value: "master", label: "Master" }, { value: "station", label: "Simulator" }]}
              onChange={(v) => { if (v === "station" && !requirePro("Controlled station simulator")) return; setMode(v); }}
            />
          </Section>
          {mode === "master" ? masterSidebar : stationSidebar}
        </aside>
        <main style={{ display: "flex", flex: 1, flexDirection: "column", overflow: "hidden", padding: 8, minWidth: 0, gap: 6 }}>
          <div style={{ flex: 1, minHeight: 120, overflow: "auto", display: "flex", flexDirection: "column" }}>{mode === "master" ? masterTable : stationTable}</div>
          <Tabs
            label="Bottom panel"
            value={bottomTab}
            onChange={setBottomTab}
            items={[
              { value: "frames", label: "Frames", count: frames.length || undefined },
              { value: "events", label: "Events (SOE)", count: soe.length || undefined },
              { value: "session", label: "Session" },
              { value: "log", label: "Log" },
            ]}
          />
          <div style={{ height: 280, display: "flex", flexDirection: "column", minHeight: 0 }}>
            {bottomTab === "frames" ? framesPanel : bottomTab === "events" ? eventsPanel : bottomTab === "session" ? sessionPanel : <LogPanel entries={log} onExport={(f) => addLog("info", `Log exported to ${f}`)} onClear={() => setLog([])} />}
          </div>
        </main>
      </div>
      <StatusBar connected={mode === "master" ? connected : stationRunning} label={mode === "master" ? (connected ? (started ? "Started" : "Connected, stopped") : "Disconnected") : stationRunning ? "Simulator running" : "Simulator stopped"} />

      <Dialog
        open={cmdOpen}
        onClose={() => setCmdOpen(false)}
        title="Command"
        width={520}
        footer={
          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
            <Button disabled={cmdBusy} onClick={() => runCommand("select")}>Select</Button>
            <Button disabled={cmdBusy} onClick={() => runCommand("execute")}>Execute</Button>
            <Button disabled={cmdBusy} onClick={() => runCommand("cancel")}>Cancel selection</Button>
            <Button variant="primary" loading={cmdBusy} onClick={() => runCommand("all")}>Select and execute</Button>
          </div>
        }
      >
        <div style={{ display: "grid", gridTemplateColumns: "repeat(2, minmax(0, 1fr))", gap: 8 }}>
          <Field label="CA"><input className="vt-input vt-input--mono" type="number" value={cmd.ca} onChange={(e) => setCmd({ ...cmd, ca: Number(e.target.value) })} /></Field>
          <Field label="IOA"><input className="vt-input vt-input--mono" type="number" value={cmd.ioa} onChange={(e) => setCmd({ ...cmd, ioa: Number(e.target.value) })} /></Field>
          <Field label="Type">
            <SheetSelect
              aria-label="Command type"
              sheetTitle="Command type"
              value={cmd.type}
              options={[
                { value: "single", label: "Single (C_SC)" },
                { value: "double", label: "Double (C_DC)" },
                { value: "step", label: "Regulating step (C_RC)" },
                { value: "setpointNormalized", label: "Set point normalised (C_SE_NA)" },
                { value: "setpointScaled", label: "Set point scaled (C_SE_NB)" },
                { value: "setpointFloat", label: "Set point float (C_SE_NC)" },
                { value: "bitstring", label: "Bitstring (C_BO)" },
              ]}
              onChange={(v) => setCmd({ ...cmd, type: v as CommandType, value: v === "double" || v === "single" ? "on" : v === "step" ? "higher" : "0" })}
            />
          </Field>
          <Field label="Value">
            {cmd.type === "single" || cmd.type === "double" ? (
              <Segmented label="Command state" value={cmd.value} options={[{ value: "on", label: cmd.type === "double" ? "ON (close)" : "ON" }, { value: "off", label: cmd.type === "double" ? "OFF (open)" : "OFF" }]} onChange={(v) => setCmd({ ...cmd, value: v })} />
            ) : cmd.type === "step" ? (
              <Segmented label="Step direction" value={cmd.value} options={[{ value: "higher", label: "Higher" }, { value: "lower", label: "Lower" }]} onChange={(v) => setCmd({ ...cmd, value: v })} />
            ) : (
              <input className="vt-input vt-input--mono" value={cmd.value} onChange={(e) => setCmd({ ...cmd, value: e.target.value })} aria-label="Set point value" />
            )}
          </Field>
          <Field label="QU">
            <SheetSelect aria-label="Qualifier of command" sheetTitle="QU" value={cmd.qu} options={[{ value: 0, label: "0 no additional definition" }, { value: 1, label: "1 short pulse" }, { value: 2, label: "2 long pulse" }, { value: 3, label: "3 persistent" }]} onChange={(v) => setCmd({ ...cmd, qu: v })} />
          </Field>
          <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
            <input type="checkbox" checked={cmd.timeTag} onChange={(e) => setCmd({ ...cmd, timeTag: e.target.checked })} /> With time tag (types 58-64)
          </label>
        </div>
        <p style={{ fontSize: "var(--fs-xs)", color: "var(--text-muted)", lineHeight: 1.5 }}>
          Accepted (actcon) means the station took the command; completed (actterm) means it finished it; only the
          monitored point shows that the equipment moved.
        </p>
        {cmdSteps.length > 0 && (
          <div style={{ ...mono, display: "flex", flexDirection: "column", gap: 2 }}>
            {cmdSteps.map((s, i) => (
              <div key={i} style={{ color: s.negative ? "var(--danger-text, var(--text))" : undefined }}>
                {clockTime(s.atMs)} {s.phase}: {s.cause}{s.negative ? " (negative)" : ""}
              </div>
            ))}
          </div>
        )}
        {cmdResult && <p style={{ fontSize: "var(--fs-sm)" }}>{cmdResult}</p>}
      </Dialog>

      <Dialog open={showInfo} onClose={() => setShowInfo(false)} title="IEC 104 Explorer" width={420}>
        <p style={{ fontSize: "var(--fs-sm)", lineHeight: 1.5 }}>
          IEC 60870-5-104 master and controlled station simulator. Every frame is decoded; the session panel shows the k and w
          windows and the t1, t2 and t3 timers as they run.
        </p>
        <ProAboutRow />
        <UpdateAboutRow />
        <ReportProblemButton />
        <Button variant="ghost" onClick={() => invoke("open_url", { url: "https://github.com/VoltrusID/voltrus-explorers" })}>Source code (GPL-3.0)</Button>
      </Dialog>
    </div>
  );
}
