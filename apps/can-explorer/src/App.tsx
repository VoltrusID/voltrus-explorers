import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  Badge,
  Button,
  Callout,
  Dialog,
  EmptyState,
  Field,
  LogPanel,
  ProAboutRow,
  ReportProblemButton,
  ToolsButton,
  ToolsHint,
  type ToolsHandoff,
  ProBadge,
  Section,
  Segmented,
  SheetSelect,
  StatusBar,
  StatusDot,
  Tabs,
  Toolbar,
  UpdateAboutRow,
  UpdateBanner,
  nextTrendColor,
  noteDeviceError,
  noteDeviceSuccess,
  openTextFile,
  pickOpenPath,
  pickSavePath,
  saveTextFile,
  useProStatus,
  withUtm,
} from "@mactools/ui";
import type { LogEntry } from "@mactools/ui";
import { Cable, ChevronLeft, ChevronRight, Play, Plug, Plus, RefreshCw, RotateCcw, Square, Trash2, X } from "lucide-react";
import appIcon from "../src-tauri/icons/128x128.png";
import AnalyzeView from "./AnalyzeView";
import MarkButton from "./MarkButton";
import MonitorView from "./MonitorView";
import DiagnosticsView from "./DiagnosticsView";
import ReplayView from "./ReplayView";
import { REPLAY_INITIAL, TRACE_FILE_FILTER, applyReplayEvent, type ReplayEvent, type ReplayState } from "./replay";
import SignalsView from "./SignalsView";
import SimDashboard from "./SimView";
import SnifferView from "./SnifferView";
import { foldSniff, type SniffRow } from "./sniff";
import TraceView from "./TraceView";
import SendTools from "./SendTools";
import TrendPanel, { type TrendSeries } from "./TrendPanel";
import {
  busStateBadge, dataRateOptions, mergeLatest, IFACE_DEFAULTS, TRACE_MAX, configOf, foldMonitor, ifaceProblem, keyOf, loadProfiles, loadTxList, needsPro,
  pushCapped, rateOptions, rateText, sameIface, saveProfiles, saveTxList, toCandump, traceCsv, type IfaceForm, type MonitorRow, type Profile, type TxItem,
  ID_FILTER_HELP, ID_FILTER_PLACEHOLDER, monitorEvicted, QUIET_AFTER_S, quietChecks, searchFailure, searchRates,
} from "./can";
import type { BitrateSearch, ConnInfo, DbcView, FrameView, GsUsbDevice, Layer, PcanChannel, PortInfo, RecordEvent, Stats, TraceIdView, TraceInfo } from "./types";
import { hint } from "./ui";

type Tab = "monitor" | "sniffer" | "analyze" | "obd" | "trace" | "transmit" | "signals" | "replay";
type Mode = "bus" | "simulator";

const MAX_LOG = 2000;
const LOG_FILTER = { name: "candump log", extensions: ["log", "txt", "candump"] };
/** Frames of an opened trace file shown at once; the bar above the tabs moves through the file. */
const IMPORT_PAGE = 10000;

/** Monitor rows of an opened trace, from the backend's per-identifier summary. */
function importedRows(ids: TraceIdView[]): Map<string, MonitorRow> {
  const rows = new Map<string, MonitorRow>();
  for (const r of ids) {
    const f = r.last;
    const key = keyOf(f.id, f.ext) + (f.dir === "tx" ? ":tx" : "");
    rows.set(key, {
      key, id: f.id, ext: f.ext, dir: f.dir, fd: f.fd, brs: f.brs, esi: !!f.esi, flexray: f.flexray, rtr: f.rtr, dlc: f.dlc, count: r.count, firstTs: r.firstTs, lastTs: f.ts,
      periodMs: r.periodMs, data: f.data, changedAt: r.changedAt, lastChange: Math.max(r.firstTs, ...r.changedAt), winTs: f.ts, winN: 0,
      msg: f.msg, sigs: f.sigs, label: f.label,
    });
  }
  return rows;
}
const DBC_FILTER = { name: "DBC", extensions: ["dbc"] };

const LAYERS: { value: Layer; label: string }[] = [
  { value: "none", label: "None" },
  { value: "j1939", label: "J1939" },
  { value: "canopen", label: "CANopen" },
  { value: "obd2", label: "OBD-II" },
];

const toForm = ({ name: _name, ...form }: Profile): IfaceForm => form;

/** Windows offers PCAN (PEAK's driver) and no SocketCAN. */
const IS_WINDOWS = typeof navigator !== "undefined" && /Windows/.test(navigator.userAgent);

/** "PCAN-USB 1" for 0x51; the names the app lists. */
function pcanName(handle: number): string {
  if (handle >= 0x51 && handle <= 0x58) return `PCAN-USB ${handle - 0x50}`;
  if (handle >= 0x509 && handle <= 0x510) return `PCAN-USB ${handle - 0x500}`;
  if (handle >= 0x41 && handle <= 0x48) return `PCAN-PCI ${handle - 0x40}`;
  return `PCAN channel 0x${handle.toString(16).toUpperCase()}`;
}

function App() {
  const { requirePro, pro, status: proStatus } = useProStatus();
  const [mode, setMode] = useState<Mode>("bus");
  const [tab, setTab] = useState<Tab>("monitor");
  /** Show the tabs with nothing connected or opened: comparing two files needs neither. */
  const [tools, setToolsState] = useState(false);
  const setTools = useCallback((on: boolean) => { setToolsState(on); if (on) setTab("analyze"); }, []);
  const [bottomTab, setBottomTab] = useState<"log" | "trend">("log");
  const [showInfo, setShowInfo] = useState(false);
  const [log, setLog] = useState<LogEntry[]>([]);
  const [error, setError] = useState<string | null>(null);

  // Interface
  const [form, setForm] = useState<IfaceForm>(IFACE_DEFAULTS);
  const [ports, setPorts] = useState<PortInfo[]>([]);
  const [socketcan, setSocketcan] = useState<string[]>([]);
  const [gsDevices, setGsDevices] = useState<GsUsbDevice[]>([]);
  const [pcanChannels, setPcanChannels] = useState<PcanChannel[]>([]);
  /** Why PCAN channels cannot be listed (PEAK's driver is not installed); null when they can. */
  const [pcanProblem, setPcanProblem] = useState<string | null>(null);
  const [conn, setConn] = useState<ConnInfo | null>(null);
  const [connVirtual, setConnVirtual] = useState(false);
  /** SocketCAN interface the app is connected to, if any. */
  const [connIfname, setConnIfname] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [stats, setStats] = useState<Stats | null>(null);
  /** The interface the open connection was made with. */
  const [connForm, setConnForm] = useState<IfaceForm | null>(null);
  /** A frame was received on this connection. */
  const heardRef = useRef(false);
  /** Connected for a while without receiving anything. */
  const [quiet, setQuiet] = useState(false);
  /** Bit rate being listened to by "Find"; 0 while it starts, null when it is not running. */
  const [finding, setFinding] = useState<number | null>(null);

  // Profiles
  const [profiles, setProfiles] = useState<Profile[]>(loadProfiles);
  const [activeProfile, setActiveProfile] = useState<string | null>(null);
  const [profileName, setProfileName] = useState("");

  // Data
  const monitorRef = useRef(new Map<string, MonitorRow>());
  const sniffRef = useRef(new Map<string, SniffRow>());
  const [monitorRows, setMonitorRows] = useState<MonitorRow[]>([]);
  const [trace, setTrace] = useState<FrameView[]>([]);
  const [traceSource, setTraceSource] = useState<string | null>(null);
  const [paused, setPaused] = useState(false);
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  const [filter, setFilter] = useState("");
  const [latest, setLatest] = useState<Map<string, FrameView>>(new Map());
  const [dbc, setDbc] = useState<DbcView | null>(null);
  const [layer, setLayer] = useState<Layer>("none");
  const [recording, setRecordingState] = useState<string | null>(null);
  const recordingRef = useRef<string | null>(null);
  const setRecording = useCallback((p: string | null) => { recordingRef.current = p; setRecordingState(p); }, []);
  /** A trace file opened offline: while it is shown, live frames do not reach the Monitor and Trace (recording goes on). */
  const [imported, setImported] = useState<{ info: TraceInfo; start: number } | null>(null);
  const importedRef = useRef(false);

  // Replay (kept here so the Replay tab shows a running replay when it is opened again)
  const [replay, setReplay] = useState<ReplayState>(REPLAY_INITIAL);
  const updateReplay = useCallback((patch: Partial<ReplayState>) => setReplay((s) => ({ ...s, ...patch })), []);

  // Transmit
  const [txItems, setTxItemsState] = useState<TxItem[]>(loadTxList);
  const setTxItems = useCallback((items: TxItem[]) => { setTxItemsState(items); saveTxList(items); }, []);
  const [txRunning, setTxRunning] = useState<Set<string>>(new Set());

  // Simulator
  const [simRunning, setSimRunning] = useState(false);
  /** Where the simulator runs: "" for the virtual bus, else a SocketCAN interface (Linux). */
  const [simBus, setSimBus] = useState("");
  const [simOn, setSimOn] = useState("");

  // Trend: key `Message.Signal`
  const [trend, setTrend] = useState<Map<string, TrendSeries>>(new Map());
  const trendRef = useRef(trend);
  trendRef.current = trend;
  const [trendWindow, setTrendWindow] = useState(60);

  const [appVersion, setAppVersion] = useState<string | null>(null);
  useEffect(() => { getVersion().then(setAppVersion, () => {}); }, []);
  const addLog = useCallback((direction: LogEntry["direction"], message: string) => {
    setLog((prev) => pushCapped(prev, [{ timestamp: Date.now(), direction, message }], MAX_LOG));
  }, []);

  // ── Events from Rust ──
  useEffect(() => {
    const subs = [
      listen<{ direction: LogEntry["direction"]; message: string }>("can-log", (e) => addLog(e.payload.direction, e.payload.message)),
      listen<{ frames: FrameView[]; dropped: number }>("can-frames", (e) => {
        const { frames } = e.payload;
        if (frames.length === 0) return;
        if (!heardRef.current && frames.some((f) => f.dir === "rx")) {
          heardRef.current = true;
          setQuiet(false);
        }
        foldSniff(sniffRef.current, frames);
        if (!importedRef.current) {
          foldMonitor(monitorRef.current, frames);
          setMonitorRows(Array.from(monitorRef.current.values()));
          if (!pausedRef.current) setTrace((prev) => pushCapped(prev, frames, TRACE_MAX));
        }
        setLatest((prev) => {
          let next: Map<string, FrameView> | null = null;
          for (const f of frames) if (f.msg) { next ??= new Map(prev); next.set(f.msg, mergeLatest(next.get(f.msg), f)); }
          return next ?? prev;
        });
        if (trendRef.current.size > 0) {
          setTrend((prev) => {
            const next = new Map(prev);
            let changed = false;
            for (const f of frames) {
              if (!f.msg || !f.sigs) continue;
              for (const [name, value] of f.sigs) {
                const key = `${f.msg}.${name}`;
                const s = next.get(key);
                if (!s) continue;
                const cutoff = f.ts / 1000 - trendWindow * 1000 - 5000;
                const points = [...s.points, { t: f.ts / 1000, v: value }];
                next.set(key, { ...s, points: (points.length > 3000 ? points.slice(-3000) : points).filter((p) => p.t > cutoff) });
                changed = true;
              }
            }
            return changed ? next : prev;
          });
        }
      }),
      listen<{ bitrate: number }>("can-find", (e) => setFinding((f) => (f === null ? f : e.payload.bitrate))),
      listen<RecordEvent>("can-record", (e) => {
        const p = e.payload;
        if (recordingRef.current === p.path) setRecording(null);
        const what = `${p.frames.toLocaleString()} frame${p.frames === 1 ? "" : "s"} recorded to ${p.path}`;
        if (p.error) addLog("error", `Recording stopped: ${p.error}. ${what}`);
        else if (p.reason === "disconnected" || p.reason === "closed") addLog("info", `Recording ended with the connection: ${what}`);
        else addLog("info", `Recording saved: ${what}`);
      }),
      listen<ReplayEvent>("can-replay", (e) => setReplay((s) => applyReplayEvent(s, e.payload))),
      listen<Stats>("can-stats", (e) => setStats(e.payload)),
      listen<{ state: "closed"; reason: string | null }>("can-conn", (e) => {
        setConn(null);
        setConnVirtual(false);
    setConnIfname(null);
        setTxRunning(new Set());
        if (e.payload.reason) {
          setError(e.payload.reason);
          addLog("error", e.payload.reason);
          noteDeviceError();
        }
      }),
      listen<{ key: string; stopped: boolean; error?: string }>("can-periodic", (e) => {
        if (e.payload.stopped) setTxRunning((prev) => { const n = new Set(prev); n.delete(e.payload.key); return n; });
        if (e.payload.error) addLog("error", `Cyclic ${e.payload.key}: ${e.payload.error}`);
      }),
    ];
    return () => { subs.forEach((s) => s.then((un) => un())); };
  }, [addLog, trendWindow, setRecording]);

  // ── Ports ──
  const refreshPorts = useCallback(async () => {
    try {
      const p = await invoke<PortInfo[]>("can_list_ports");
      setPorts(p);
      setForm((f) => (f.port || p.length === 0 ? f : { ...f, port: p[0].name }));
    } catch (e) {
      addLog("error", `Listing serial ports failed: ${String(e)}`);
    }
    try { setSocketcan(await invoke<string[]>("can_list_socketcan")); } catch { /* not Linux */ }
    try { setGsDevices(await invoke<GsUsbDevice[]>("can_list_gsusb")); } catch (e) { addLog("error", `Listing USB adapters failed: ${String(e)}`); }
    if (IS_WINDOWS) {
      try {
        setPcanChannels(await invoke<PcanChannel[]>("can_list_pcan"));
        setPcanProblem(null);
      } catch (e) {
        setPcanChannels([]);
        setPcanProblem(String(e));
      }
    }
  }, [addLog]);
  useEffect(() => { void refreshPorts(); }, [refreshPorts]);

  // ── Connect ──
  const clearData = useCallback(() => {
    sniffRef.current = new Map();
    monitorRef.current = new Map();
    setMonitorRows([]);
    setTrace([]);
    setTraceSource(null);
    setLatest(new Map());
    if (importedRef.current) {
      importedRef.current = false;
      setImported(null);
      setPaused(false);
      void invoke("trace_close").catch(() => undefined);
    }
  }, []);

  const connectWith = useCallback(async (f: IfaceForm) => {
    const problem = ifaceProblem(f);
    if (problem) { setError(problem); return; }
    setLoading(true);
    setError(null);
    try {
      heardRef.current = false;
      const info = await invoke<ConnInfo>("can_connect", { config: configOf(f) });
      clearData();
      setConnForm(f);
      setConn(info);
      setConnVirtual(f.kind === "virtual");
      setConnIfname(f.kind === "socketcan" ? f.ifname.trim() : null);
      setStats(null);
      noteDeviceSuccess();
    } catch (e) {
      setError(String(e));
      addLog("error", String(e));
      noteDeviceError();
    } finally {
      setLoading(false);
    }
  }, [addLog, clearData]);

  const disconnect = useCallback(async () => {
    try { await invoke("can_disconnect"); } catch { /* not connected */ }
    setConn(null);
    setConnVirtual(false);
    setConnIfname(null);
    setTxRunning(new Set());
  }, []);

  useEffect(() => {
    setQuiet(false);
    if (!conn || connVirtual) return;
    const t = setTimeout(() => { if (!heardRef.current) setQuiet(true); }, QUIET_AFTER_S * 1000);
    return () => clearTimeout(t);
  }, [conn, connVirtual]);

  const findBitrate = useCallback(async (f: IfaceForm) => {
    if (f.kind !== "slcan" && f.kind !== "gsusb" && f.kind !== "pcan") return;
    if (f.kind === "slcan" && !f.port) { setError("Pick the adapter's serial port."); return; }
    setFinding(0);
    setError(null);
    try {
      const r = await invoke<BitrateSearch>("can_find_bitrate", { config: configOf(f), rates: searchRates(f.kind) });
      if (r.bitrate !== null) {
        const bitrate = r.bitrate;
        setForm((cur) => (cur.kind === f.kind && cur.port === f.port ? { ...cur, bitrate } : cur));
        addLog("info", `Found traffic at ${rateText(bitrate)}. Press Connect to open the bus.`);
      } else {
        setError(searchFailure(r));
        addLog("error", searchFailure(r));
      }
    } catch (e) {
      setError(String(e));
      addLog("error", String(e));
    } finally {
      setFinding(null);
    }
  }, [addLog]);

  // ── DBC and layer ──
  const loadDbc = useCallback(async (add = false) => {
    try {
      const file = await openTextFile(DBC_FILTER);
      if (!file) return;
      const v = await invoke<DbcView>("dbc_load", { name: file.path.split(/[\\/]/).pop() ?? file.path, text: file.text, add });
      setDbc(v);
      setLatest(new Map());
      if (v.skipped > 0) addLog("info", `${v.skipped} DBC statements not used (value tables, environment variables, signal groups)`);
    } catch (e) {
      setError(String(e));
      addLog("error", `DBC: ${String(e)}`);
    }
  }, [addLog]);

  const loadSimDbc = useCallback(async () => {
    try { setDbc(await invoke<DbcView>("dbc_load_sim")); setLatest(new Map()); } catch (e) { setError(String(e)); }
  }, []);

  const saveSimDbc = useCallback(async () => {
    try {
      const path = await saveTextFile("can-explorer-simulator.dbc", await invoke<string>("dbc_sim_text"), DBC_FILTER);
      if (path) addLog("info", `Simulator DBC saved to ${path}`);
    } catch (e) { addLog("error", String(e)); }
  }, [addLog]);

  /** After a file was edited, unloaded or started. */
  const changeDbc = useCallback((v: DbcView | null) => { setDbc(v); setLatest(new Map()); if (!v) setTrend(new Map()); }, []);

  const clearDbc = useCallback(async () => {
    await invoke("dbc_clear");
    setDbc(null);
    setLatest(new Map());
    setTrend(new Map());
  }, []);

  const changeLayer = useCallback(async (l: Layer) => {
    setLayer(l);
    try { await invoke("can_set_layer", { layer: l }); } catch (e) { addLog("error", String(e)); }
  }, [addLog]);

  // ── Simulator ──
  const startSim = useCallback(async () => {
    if (!requirePro("The bus simulator")) return false;
    try {
      await invoke("sim_start", { ifname: simBus || null });
      setSimOn(simBus);
      setSimRunning(true);
      return true;
    } catch (e) { setError(String(e)); return false; }
  }, [requirePro, simBus]);

  const stopSim = useCallback(async () => {
    await invoke("sim_stop");
    setSimRunning(false);
  }, []);

  const monitorSim = useCallback(async () => {
    if (!simRunning && !(await startSim())) return;
    const f: IfaceForm = simOn ? { ...form, kind: "socketcan", ifname: simOn } : { ...form, kind: "virtual" };
    setForm(f);
    setActiveProfile(null);
    // The simulator's traffic only decodes with its own DBC; another file would mislabel its identifiers.
    if (dbc?.name !== "simulator.dbc") {
      await loadSimDbc();
      if (dbc) addLog("info", `Loaded the simulator's DBC in place of ${dbc.name}`);
    }
    if (layer === "none") await changeLayer("j1939");
    setMode("bus");
    setTab("monitor");
    await connectWith(f);
  }, [simRunning, startSim, simOn, form, dbc, loadSimDbc, addLog, layer, changeLayer, connectWith]);

  // ── Trace files ──
  const exportTrace = useCallback(async (kind: "candump" | "csv", frames: FrameView[]) => {
    if (!requirePro("Trace export")) return;
    try {
      const path = kind === "candump"
        ? await saveTextFile("can-trace.log", toCandump(frames, conn?.logName ?? "can0"), LOG_FILTER)
        : await saveTextFile("can-trace.csv", traceCsv(frames));
      if (path) addLog("info", `Exported ${frames.length} frames to ${path}`);
    } catch (e) {
      addLog("error", `Export failed: ${String(e)}`);
    }
  }, [requirePro, conn, addLog]);

  /** Shows frames `start..start + IMPORT_PAGE` of the opened file (decoded with the current DBC and layer) and its Monitor rows. */
  const showImported = useCallback(async (info: TraceInfo, start: number) => {
    const s = Math.max(0, Math.min(start, Math.max(0, info.frames - 1)));
    const [frames, ids] = await Promise.all([
      invoke<FrameView[]>("trace_page", { start: s, count: IMPORT_PAGE }),
      invoke<TraceIdView[]>("trace_ids"),
    ]);
    setTrace(frames);
    monitorRef.current = importedRows(ids);
    setMonitorRows(Array.from(monitorRef.current.values()));
    setImported({ info, start: s });
  }, []);

  const importTrace = useCallback(async () => {
    try {
      const path = await pickOpenPath(TRACE_FILE_FILTER);
      if (!path) return;
      const info = await invoke<TraceInfo>("trace_open_path", { path });
      importedRef.current = true;
      setPaused(true);
      setTraceSource(path);
      await showImported(info, 0);
      const pages = info.frames > IMPORT_PAGE ? ` The trace shows ${IMPORT_PAGE.toLocaleString()} at a time; move through the file with the arrows above the tabs.` : "";
      addLog("info", `Opened ${path}: ${info.frames.toLocaleString()} frames (${info.format}).${pages} Live frames are not shown until the file is closed.`);
      for (const n of info.notes) addLog("info", n);
    } catch (e) {
      setError(String(e));
    }
  }, [addLog, showImported]);

  /** Closes the opened file and goes back to live frames. */
  const closeImport = useCallback(() => {
    importedRef.current = false;
    setImported(null);
    setTraceSource(null);
    setTrace([]);
    monitorRef.current = new Map();
    setMonitorRows([]);
    setPaused(false);
    void invoke("trace_close").catch(() => undefined);
  }, []);

  // A new DBC or protocol layer decodes the opened file again.
  const importedNow = useRef(imported);
  importedNow.current = imported;
  useEffect(() => {
    const cur = importedNow.current;
    if (cur) void showImported(cur.info, cur.start).catch((e) => setError(String(e)));
  }, [dbc, layer, showImported]);

  // Recording happens in the backend: every frame the bus delivers goes to the file, whether or not the screen keeps up.
  const startRecording = useCallback(async () => {
    if (!requirePro("Recording to a file")) return;
    if (!conn) { setError("Connect to a bus first; the recording takes every frame of the connection."); return; }
    const stamp = new Date().toISOString().replace(/[:T]/g, "-").slice(0, 19);
    const path = await pickSavePath(`can-${stamp}.log`, LOG_FILTER);
    if (!path) return;
    try {
      await invoke("record_start", { path });
      setRecording(path);
      addLog("info", `Recording every frame to ${path} (the file is replaced)`);
    } catch (e) {
      addLog("error", String(e));
      setError(String(e));
    }
  }, [requirePro, conn, addLog, setRecording]);

  const stopRecording = useCallback(async () => {
    // The backend flushes the file and answers with a `can-record` event, which logs the frame count.
    try { await invoke("record_stop"); } catch (e) { addLog("error", String(e)); }
    setRecording(null);
  }, [addLog, setRecording]);

  // ── Trend ──
  const toggleTrend = useCallback((key: string, label: string) => {
    if (!trendRef.current.has(key) && !requirePro("Live signal trends")) return;
    setTrend((prev) => {
      const next = new Map(prev);
      if (next.has(key)) next.delete(key);
      else next.set(key, { name: label, color: nextTrendColor(Array.from(next.values(), (s) => s.color)), points: [] });
      return next;
    });
    setBottomTab("trend");
  }, [requirePro]);

  // ── Profiles ──
  const saveProfile = useCallback((name: string) => {
    const n = name.trim();
    if (!n) return;
    if (needsPro(profiles, n, pro) && !requirePro("More than one saved interface profile", "profiles")) return;
    const next = [...profiles.filter((p) => p.name !== n), { ...form, name: n }];
    setProfiles(next);
    saveProfiles(next);
    setActiveProfile(n);
    setProfileName("");
  }, [profiles, pro, requirePro, form]);

  const loadProfile = useCallback((name: string) => {
    const p = profiles.find((x) => x.name === name);
    if (!p) return;
    setForm(toForm(p));
    setActiveProfile(p.name);
  }, [profiles]);

  const deleteProfile = useCallback((name: string) => {
    const next = profiles.filter((p) => p.name !== name);
    setProfiles(next);
    saveProfiles(next);
    if (activeProfile === name) setActiveProfile(null);
  }, [profiles, activeProfile]);

  const profileDirty = useMemo(() => {
    const saved = profiles.find((p) => p.name === activeProfile);
    return !!saved && !sameIface(toForm(saved), form);
  }, [profiles, activeProfile, form]);

  const openPrivacy = useCallback(async () => {
    try { await invoke("open_url", { url: await withUtm("https://voltrus.id/privacy/", "privacy") }); } catch (e) { addLog("error", String(e)); }
  }, [addLog]);

  const connected = conn != null;
  // Voltrus Tools takes the standard bit rates; the adapter itself is picked there.
  const toolsHandoff: ToolsHandoff | null = connected && form.kind !== "virtual"
    ? { kind: "can", bitrate: [10000, 20000, 50000, 83333, 100000, 125000, 250000, 500000, 750000, 800000, 1000000].includes(form.bitrate) ? form.bitrate : undefined }
    : null;
  const canSend = conn?.canSend ?? false;
  const set = (patch: Partial<IfaceForm>) => setForm((f) => ({ ...f, ...patch }));

  // ── Sidebar ──
  const portOptions = [
    ...(form.port && !ports.some((p) => p.name === form.port) ? [{ value: form.port, label: `${form.port} (not present)` }] : []),
    ...ports.map((p) => ({ value: p.name, label: `${p.likelyCan ? "● " : ""}${p.name}${p.description ? ` · ${p.description}` : ""}` })),
  ];

  const findButton = (
    <Button size="sm" disabled={connected || loading || finding !== null} onClick={() => void findBitrate(form)}
      title="Find the bit rate: listens at the common ones for about a second each. It never sends anything or acknowledges frames.">Find</Button>
  );
  const busSidebar = (
    <>
      <Section title="Profiles">
        <SheetSelect
          aria-label="Interface profile"
          sheetTitle="Interface profile"
          value={activeProfile ?? ""}
          options={[{ value: "", label: "New profile" }, ...profiles.map((p) => ({ value: p.name, label: p.name }))]}
          onChange={(v) => { if (v) loadProfile(v); else setActiveProfile(null); }}
          disabled={connected}
        />
        {activeProfile ? (
          <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
            <Badge tone={profileDirty ? "warn" : "success"}>{profileDirty ? "Modified" : "Saved"}</Badge>
            <span style={{ flex: 1 }} />
            {profileDirty && <Button size="sm" onClick={() => saveProfile(activeProfile)}>Save</Button>}
            {profileDirty && <Button size="sm" icon={<RotateCcw size={14} strokeWidth={1.75} />} onClick={() => loadProfile(activeProfile)}>Revert</Button>}
            <Button size="sm" variant="danger" icon={<Trash2 size={14} strokeWidth={1.75} />} onClick={() => deleteProfile(activeProfile)}>Delete</Button>
          </div>
        ) : (
          <div style={{ display: "flex", gap: 6 }}>
            <input className="vt-input" aria-label="Profile name" placeholder="Profile name" value={profileName}
              onChange={(e) => setProfileName(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") saveProfile(profileName); }} />
            <Button size="sm" icon={<Plus size={14} strokeWidth={1.75} />} disabled={!profileName.trim()} onClick={() => saveProfile(profileName)}>Save</Button>
          </div>
        )}
        {!pro && <span style={hint}>One saved profile. More <ProBadge /></span>}
      </Section>
      <Section title="Interface">
        <SheetSelect aria-label="Interface kind" sheetTitle="Interface" value={form.kind} disabled={connected || finding !== null} searchable={false} onChange={(k) => set({ kind: k })}
          options={[
            { value: "slcan" as const, label: "SLCAN (CANable, CANUSB, USBtin)" },
            { value: "gsusb" as const, label: "gs_usb (candleLight)" },
            ...(IS_WINDOWS ? [{ value: "pcan" as const, label: "PCAN (beta)" }] : []),
            { value: "gvret" as const, label: "GVRET, beta (ESP32RET, Macchina)" },
            ...(IS_WINDOWS ? [] : [{ value: "socketcan" as const, label: "SocketCAN (Linux)" }]),
            { value: "socketcand" as const, label: "socketcand, beta (network)" },
            { value: "mqtt" as const, label: "MQTT, beta (broker)" },
            { value: "flexray" as const, label: "FlexRay, beta (pico-flexray)" },
            { value: "virtual" as const, label: "Virtual bus (in the app)" },
          ]} />
        {form.kind === "slcan" && (
          <>
            <Field label="Serial port">
              <div style={{ display: "flex", gap: 6 }}>
                <SheetSelect aria-label="Serial port" sheetTitle="Serial port" value={form.port} disabled={connected}
                  options={portOptions.length > 0 ? portOptions : [{ value: "", label: "No serial ports found" }]} onChange={(v) => set({ port: String(v) })} />
                <Button size="sm" variant="ghost" aria-label="Refresh ports" icon={<RefreshCw size={14} strokeWidth={1.75} />} onClick={() => void refreshPorts()} disabled={connected} />
              </div>
            </Field>
            <Field label="Bit rate">
              <div style={{ display: "flex", gap: 6 }}>
                <SheetSelect aria-label="Bit rate" sheetTitle="Bit rate" value={String(form.bitrate)} disabled={connected || finding !== null}
                  options={rateOptions("slcan", form.bitrate)} onChange={(v) => set({ bitrate: Number(v) })} />
                {findButton}
              </div>
            </Field>
            <Field label="CAN FD data rate">
              <SheetSelect aria-label="CAN FD data rate" sheetTitle="CAN FD data rate" value={String(form.dataBitrate)} disabled={connected}
                options={dataRateOptions("slcan", form.dataBitrate)} onChange={(v) => set({ dataBitrate: Number(v) })} />
            </Field>
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={form.listenOnly} disabled={connected} onChange={(e) => set({ listenOnly: e.target.checked })} /> Listen only (no ACK, no sending)
            </label>
            <span style={hint}>
              SLCAN adapters: CANable and CANable 2 (slcan firmware), Lawicel CANUSB and CAN232, USBtin and compatibles. ● marks a known CAN adapter.
              The app asks the adapter which firmware it runs and refuses settings it does not have. CAN FD needs a CANable 2. Listen only works on Lawicel and USBtin, not on CANable slcan firmware (use candleLight and gs_usb).
            </span>
          </>
        )}
        {form.kind === "gsusb" && (
          <>
            <Field label="Adapter">
              <div style={{ display: "flex", gap: 6 }}>
                <SheetSelect aria-label="gs_usb adapter" sheetTitle="gs_usb adapter" value={form.gsDevice} disabled={connected}
                  options={[
                    { value: "", label: gsDevices.length > 0 ? "First adapter found" : "No gs_usb adapter found" },
                    ...(form.gsDevice && !gsDevices.some((d) => d.id === form.gsDevice) ? [{ value: form.gsDevice, label: `${form.gsDevice} (not present)` }] : []),
                    ...gsDevices.map((d) => ({ value: d.id, label: d.description })),
                  ]}
                  onChange={(v) => set({ gsDevice: String(v) })} />
                <Button size="sm" variant="ghost" aria-label="Refresh adapters" icon={<RefreshCw size={14} strokeWidth={1.75} />} onClick={() => void refreshPorts()} disabled={connected} />
              </div>
            </Field>
            <Field label="Channel">
              <SheetSelect aria-label="Channel" sheetTitle="Channel" value={String(form.channel)} disabled={connected}
                options={[0, 1, 2].map((c) => ({ value: String(c), label: `Channel ${c + 1}` }))} onChange={(v) => set({ channel: Number(v) })} />
            </Field>
            <Field label="Bit rate">
              <div style={{ display: "flex", gap: 6 }}>
                <SheetSelect aria-label="Bit rate" sheetTitle="Bit rate" value={String(form.bitrate)} disabled={connected || finding !== null}
                  options={rateOptions("gsusb", form.bitrate)} onChange={(v) => set({ bitrate: Number(v) })} />
                {findButton}
              </div>
            </Field>
            <Field label="CAN FD data rate">
              <SheetSelect aria-label="CAN FD data rate" sheetTitle="CAN FD data rate" value={String(form.dataBitrate)} disabled={connected}
                options={dataRateOptions("gsusb", form.dataBitrate)} onChange={(v) => set({ dataBitrate: Number(v) })} />
            </Field>
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={form.listenOnly} disabled={connected} onChange={(e) => set({ listenOnly: e.target.checked })} /> Listen only (no ACK, no sending)
            </label>
            <span style={hint}>
              candleLight firmware over USB, no driver needed: CANable and CANable 2 with candleLight, candleLight, CANtact, Geschwister Schneider USB/CAN and compatibles.
              {IS_WINDOWS
                ? " On Windows the adapter needs the WinUSB driver: current candleLight firmware gets it by itself; otherwise install it once with Zadig."
                : " On Linux the kernel's gs_usb driver is detached while the app uses the adapter."}
            </span>
          </>
        )}
        {form.kind === "pcan" && (
          <>
            <Field label="Channel">
              <div style={{ display: "flex", gap: 6 }}>
                <SheetSelect aria-label="PCAN channel" sheetTitle="PCAN channel" value={String(form.pcanChannel)} disabled={connected}
                  options={[
                    ...pcanChannels.map((c) => ({ value: String(c.handle), label: c.occupied ? `${c.name} (in use by another program)` : c.name })),
                    ...(pcanChannels.some((c) => c.handle === form.pcanChannel) ? [] : [{ value: String(form.pcanChannel), label: `${pcanName(form.pcanChannel)}${pcanChannels.length > 0 ? " (not present)" : ""}` }]),
                  ]}
                  onChange={(v) => set({ pcanChannel: Number(v) })} />
                <Button size="sm" variant="ghost" aria-label="Refresh adapters" icon={<RefreshCw size={14} strokeWidth={1.75} />} onClick={() => void refreshPorts()} disabled={connected} />
              </div>
            </Field>
            <Field label="Bit rate">
              <div style={{ display: "flex", gap: 6 }}>
                <SheetSelect aria-label="Bit rate" sheetTitle="Bit rate" value={String(form.bitrate)} disabled={connected || finding !== null}
                  options={rateOptions("pcan", form.bitrate)} onChange={(v) => set({ bitrate: Number(v) })} />
                {findButton}
              </div>
            </Field>
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={form.listenOnly} disabled={connected} onChange={(e) => set({ listenOnly: e.target.checked })} /> Listen only (no ACK, no sending)
            </label>
            <span style={hint}>
              Beta: PEAK PCAN-USB, PCAN-USB Pro and PCAN-PCI through PEAK's own driver, not yet tested on every PEAK adapter; tell us how it works for you. Classic CAN; CAN FD on PCAN is not supported yet.
              {pcanProblem ? ` ${pcanProblem}` : pcanChannels.length === 0 ? " No PCAN adapter found: plug it in and refresh." : ""}
            </span>
          </>
        )}
        {form.kind === "gvret" && (
          <>
            <Segmented label="Connection" size="sm" value={form.tcp ? "tcp" : "usb"} onChange={(v) => set({ tcp: v === "tcp" })} options={[{ value: "usb", label: "USB" }, { value: "tcp", label: "Wi-Fi or network" }]} />
            {form.tcp ? (
              <Field label="Address"><input className="vt-input vt-input--mono" value={form.address} disabled={connected} placeholder="192.168.4.1" onChange={(e) => set({ address: e.target.value })} /></Field>
            ) : (
              <Field label="Serial port">
                <div style={{ display: "flex", gap: 6 }}>
                  <SheetSelect aria-label="Serial port" sheetTitle="Serial port" value={form.port} disabled={connected}
                    options={portOptions.length > 0 ? portOptions : [{ value: "", label: "No serial ports found" }]} onChange={(v) => set({ port: String(v) })} />
                  <Button size="sm" variant="ghost" aria-label="Refresh ports" icon={<RefreshCw size={14} strokeWidth={1.75} />} onClick={() => void refreshPorts()} disabled={connected} />
                </div>
              </Field>
            )}
            <Field label="Bus of the device">
              <SheetSelect aria-label="Bus of the device" sheetTitle="Bus of the device" value={form.gvretBus} disabled={connected} options={[0, 1, 2, 3, 4].map((b) => ({ value: b, label: `Bus ${b + 1}` }))} onChange={(v) => set({ gvretBus: v })} />
            </Field>
            {!form.keepRate && (
              <Field label="Bit rate">
                <div style={{ display: "flex", gap: 6 }}>
                  <SheetSelect aria-label="Bit rate" sheetTitle="Bit rate" value={String(form.bitrate)} disabled={connected || finding !== null} options={rateOptions("gvret", form.bitrate)} onChange={(v) => set({ bitrate: Number(v) })} />
                  {findButton}
                </div>
              </Field>
            )}
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={form.keepRate} disabled={connected} onChange={(e) => set({ keepRate: e.target.checked })} /> Keep the device's bit rate
            </label>
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={form.listenOnly} disabled={connected} onChange={(e) => set({ listenOnly: e.target.checked })} /> Listen only (no ACK, no sending)
            </label>
            <span style={hint}>Devices with GVRET firmware, as SavvyCAN uses them: ESP32RET boards, Macchina M2 and A0. An ESP32 can take a few seconds to answer. On Wi-Fi, join the device's network first; its address is then usually 192.168.4.1. Beta: checked against the firmware's source and a simulated device, not yet on real ones. Tell us how yours does.</span>
          </>
        )}
        {form.kind === "socketcand" && (
          <>
            <Field label="Address of the server"><input className="vt-input vt-input--mono" value={form.address} disabled={connected} placeholder="192.168.1.20" onChange={(e) => set({ address: e.target.value })} /></Field>
            <Field label="Bus on the server"><input className="vt-input vt-input--mono" value={form.ifname} disabled={connected} placeholder="can0" onChange={(e) => set({ ifname: e.target.value })} /></Field>
            <span style={hint}>A CAN adapter on a Linux computer or Raspberry Pi, over the network. There, bring the bus up and run <span className="mono">socketcand -v -i can0</span>. Port 29536 unless you add another one after a colon. Classic CAN only; the connection is not encrypted, so keep it on your own network.</span>
          </>
        )}
        {form.kind === "mqtt" && (
          <>
            <Field label="Address of the broker"><input className="vt-input vt-input--mono" value={form.address} disabled={connected} placeholder="192.168.1.20" onChange={(e) => set({ address: e.target.value })} /></Field>
            <Field label="Topic"><input className="vt-input vt-input--mono" value={form.topic} disabled={connected} placeholder="mycar" onChange={(e) => set({ topic: e.target.value })} /></Field>
            <Field label="User name (optional)"><input className="vt-input" value={form.user} disabled={connected} autoComplete="off" onChange={(e) => set({ user: e.target.value })} /></Field>
            <Field label="Password"><input className="vt-input" type="password" value={form.password} disabled={connected} autoComplete="off" onChange={(e) => set({ password: e.target.value })} /></Field>
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={form.tls} disabled={connected} onChange={(e) => set({ tls: e.target.checked })} /> Encrypted (TLS)
            </label>
            <span style={hint}>Frames through an MQTT broker, in the form SavvyCAN uses: they arrive on topic/identifier and go out on topic/s/identifier. Port 1883, or 8883 with TLS, unless you add another one after a colon. The password is not saved with a profile. Beta: tested with a broker, not yet with a device.</span>
          </>
        )}
        {form.kind === "flexray" && (
          <>
            <Field label="Channel">
              <SheetSelect aria-label="Channel" sheetTitle="Channel" value={String(Math.min(form.channel, 1))} disabled={connected} options={[{ value: "0", label: "FR1" }, { value: "1", label: "FR2" }]} onChange={(v) => set({ channel: Number(v) })} />
            </Field>
            <span style={hint}>Listens to FlexRay with a pico-flexray board on USB. The ID column shows the slot; the cycle count stands beside it. DBC files made for FlexRay, with the cycle as the first byte, decode. The app only listens: it never sends on FlexRay, and it switches off the board's own frame replacement. Beta: built from the board's published record format, not yet tested with a real board.{IS_WINDOWS ? " On Windows, install the WinUSB driver for the board once with Zadig." : ""}</span>
          </>
        )}
        {form.kind === "socketcan" && (
          <>
            <Field label="Interface">
              <input className="vt-input vt-input--mono" value={form.ifname} disabled={connected} list="socketcan-ifaces" onChange={(e) => set({ ifname: e.target.value })} />
              <datalist id="socketcan-ifaces">{socketcan.map((s) => <option key={s} value={s} />)}</datalist>
            </Field>
            <span style={hint}>
              Linux only. Bring the interface up first, e.g. <span className="mono">sudo ip link set can0 up type can bitrate 500000</span>, or a virtual one with{" "}
              <span className="mono">sudo ip link add vcan0 type vcan && sudo ip link set vcan0 up</span>. For listen only, add{" "}
              <span className="mono">listen-only on</span> to the bit rate command.
              {socketcan.length > 0 ? ` Found: ${socketcan.join(", ")}.` : ""}
            </span>
          </>
        )}
        {form.kind === "virtual" && <span style={hint}>A bus inside the app, 500 kbit/s. The simulator sits on it; start it from the Simulator mode.</span>}
        {connected ? (
          <Button variant="danger" block icon={<X size={14} strokeWidth={1.75} />} onClick={() => void disconnect()}>Disconnect</Button>
        ) : (
          <Button variant="primary" block icon={<Plug size={14} strokeWidth={1.75} />} disabled={loading || finding !== null} onClick={() => void connectWith(form)}>
            {finding ? `Listening at ${rateText(finding)}` : finding === 0 ? "Listening" : loading ? "Opening" : "Connect"}
          </Button>
        )}
      </Section>
      <Section title="Decoding">
        <Field label="Protocol labels">
          <SheetSelect aria-label="Protocol labels" sheetTitle="Protocol labels" value={layer} options={LAYERS} onChange={(v) => void changeLayer(v as Layer)} />
        </Field>
        {dbc ? (
          <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
            <Badge tone="success" title={dbc.name}>{dbc.name}</Badge>
            <span style={hint}>{dbc.messages.length} msgs</span>
            <span style={{ flex: 1 }} />
            <Button size="sm" variant="ghost" disabled={dbc.files?.some((f) => f.dirty)} title={dbc.files?.some((f) => f.dirty) ? "There are changes that are not saved: save or unload the files in the Signals tab" : undefined} onClick={() => void clearDbc()}>Unload</Button>
          </div>
        ) : (
          <div style={{ display: "flex", gap: 6 }}>
            <Button size="sm" onClick={() => void loadDbc()}>Open DBC</Button>
            <Button size="sm" variant="ghost" onClick={() => void loadSimDbc()}>Simulator DBC</Button>
          </div>
        )}
      </Section>
    </>
  );

  const monitoringSim = simOn ? connIfname === simOn : connVirtual;
  const simSidebar = (
    <Section title="Bus simulator" meta={simRunning ? <StatusDot tone="success" label="Running" /> : undefined}>
      <span style={hint}>
        A diesel genset on the virtual bus: a J1939 engine ECU, a generator controller, a multiplexed pump drive, a CANopen I/O node, OBD-II answers and a CAN FD
        battery pack. The made-up signals are described by the simulator's DBC.
      </span>
      {socketcan.length > 0 && (
        <Field label="Run on">
          <SheetSelect aria-label="Simulator bus" sheetTitle="Simulator bus" value={simRunning ? simOn : simBus} disabled={simRunning}
            options={[{ value: "", label: "Virtual bus (in the app)" }, ...socketcan.map((s) => ({ value: s, label: `SocketCAN ${s}` }))]}
            onChange={(v) => setSimBus(String(v))} />
        </Field>
      )}
      {socketcan.length > 0 && <span style={hint}>On a SocketCAN interface such as vcan0, other programs (candump, your own code) see the simulator too.</span>}
      {simRunning ? (
        <>
          <Button variant="primary" block icon={<Cable size={14} strokeWidth={1.75} />} disabled={monitoringSim} onClick={() => void monitorSim()}>
            {monitoringSim ? `Monitoring ${simOn ? `SocketCAN ${simOn}` : "the virtual bus"}` : "Monitor it"}
          </Button>
          <Button variant="danger" block icon={<Square size={14} strokeWidth={1.75} />} onClick={() => void stopSim()}>Stop simulator</Button>
        </>
      ) : (
        <Button variant="primary" block icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void startSim()}>Start simulator</Button>
      )}
      <Button block variant="ghost" onClick={() => void saveSimDbc()}>Save the simulator's DBC</Button>
    </Section>
  );

  // ── Main ──
  const header = connected && (
    <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
      <Badge tone="success">{conn.description}</Badge>
      {!conn.canSend && <Badge tone="warn">Listen only</Badge>}
      {stats && (
        <>
          <span className="mono" style={{ fontSize: "var(--fs-xs)", color: "var(--text-dim)" }}>
            RX {stats.rx.toLocaleString()} ({stats.rxPerSec}/s) · TX {stats.tx.toLocaleString()} ({stats.txPerSec}/s)
          </span>
          {stats.load != null && <Badge tone={stats.load > 70 ? "danger" : stats.load > 40 ? "warn" : "neutral"}>Load {stats.load.toFixed(1)}%</Badge>}
          {stats.errors > 0 && <Badge tone="danger">{stats.errors} errors</Badge>}
          {(() => { const b = busStateBadge(stats.busState); return b && <Badge tone={b.tone} title={b.title}>{b.text}</Badge>; })()}
          {stats.dropped > 0 && <Badge tone="warn" title="Frames the screen could not keep up with; they still count in RX">{stats.dropped} not shown</Badge>}
        </>
      )}
      <span style={{ flex: 1 }} />
      <MarkButton addLog={addLog} />
      <input className="vt-input vt-input--mono" aria-label="Filter" placeholder={ID_FILTER_PLACEHOLDER} title={ID_FILTER_HELP} value={filter} onChange={(e) => setFilter(e.target.value)} style={{ width: 240 }} />
    </div>
  );

  const welcome = (
    <div style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center" }}>
      <EmptyState
        icon={<Cable size={20} strokeWidth={1.75} />}
        title="Connect to a CAN bus"
        description="Plug in a USB CAN adapter (SLCAN: CANable, CANUSB, USBtin; or gs_usb / candleLight), pick it and the bus bit rate, and connect. On Linux, SocketCAN interfaces work too. No hardware? Try the built-in simulator."
        action={
          <div style={{ display: "flex", gap: 8 }}>
            <Button variant="primary" icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void monitorSim()}>Try the simulator <ProBadge /></Button>
            <Button onClick={() => void importTrace()}>Open a trace file</Button>
            <Button onClick={() => setTools(true)}>Compare recordings</Button>
          </div>
        }
      />
    </div>
  );

  const showBusTabs = tools || connected || trace.length > 0 || imported != null;
  const importBar = imported && (() => {
    const { info, start } = imported;
    const end = Math.min(info.frames, start + IMPORT_PAGE);
    const move = (to: number) => void showImported(info, to).catch((e) => setError(String(e)));
    const paged = info.frames > IMPORT_PAGE;
    return (
      <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
        <Badge tone="neutral" title={info.name}>File: {info.name.split(/[\\/]/).pop()}</Badge>
        <span className="mono" style={{ fontSize: "var(--fs-xs)", color: "var(--text-dim)" }}>
          {info.frames.toLocaleString()} frames ({info.format}){paged ? ` · showing ${(start + 1).toLocaleString()}–${end.toLocaleString()}` : ""}
        </span>
        {paged && (
          <>
            <Button size="sm" variant="ghost" disabled={start === 0} onClick={() => move(0)}>First</Button>
            <Button size="sm" variant="ghost" aria-label="Earlier frames" icon={<ChevronLeft size={14} strokeWidth={1.75} />} disabled={start === 0} onClick={() => move(start - IMPORT_PAGE)} />
            <Button size="sm" variant="ghost" aria-label="Later frames" icon={<ChevronRight size={14} strokeWidth={1.75} />} disabled={end >= info.frames} onClick={() => move(start + IMPORT_PAGE)} />
            <Button size="sm" variant="ghost" disabled={end >= info.frames} onClick={() => move(Math.floor((info.frames - 1) / IMPORT_PAGE) * IMPORT_PAGE)}>Last</Button>
          </>
        )}
        <span style={{ flex: 1 }} />
        {connected && <span style={{ ...hint, margin: 0 }}>Live frames are hidden while the file is open{recording ? "; recording goes on" : ""}.</span>}
        <Button size="sm" icon={<X size={14} strokeWidth={1.75} />} onClick={closeImport}>{connected ? "Close file, show live" : "Close file"}</Button>
      </div>
    );
  })();
  const busMain = !showBusTabs ? welcome : (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 8 }}>
      {header}
      <ToolsHint app="can-explorer" show={connected} handoff={toolsHandoff} />
      {importBar}
      {!connected && (
        <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
          <Badge tone="neutral">Not connected</Badge>
          <span style={{ flex: 1 }} />
          <input className="vt-input vt-input--mono" aria-label="Filter" placeholder={ID_FILTER_PLACEHOLDER} title={ID_FILTER_HELP} value={filter} onChange={(e) => setFilter(e.target.value)} style={{ width: 240 }} />
        </div>
      )}
      <Tabs
        label="Views"
        value={tab}
        onChange={setTab}
        items={[
          { value: "monitor", label: "Monitor", count: monitorRows.length || undefined },
          { value: "sniffer", label: "Sniffer" },
          { value: "trace", label: "Trace", count: trace.length || undefined },
          { value: "transmit", label: "Transmit", count: txRunning.size || undefined },
          { value: "signals", label: "Signals" },
          { value: "analyze", label: "Analyze" },
          { value: "obd", label: "Diagnostics" },
          { value: "replay", label: "Replay" },
        ]}
      />
      {tab === "monitor" && (
        <MonitorView
          rows={monitorRows}
          filter={filter}
          onClear={() => { if (importedRef.current) closeImport(); else { monitorRef.current = new Map(); setMonitorRows([]); } }}
          evicted={monitorEvicted(monitorRef.current)}
          quiet={connected && quiet && connForm && !imported ? quietChecks(connForm) : null}
          trending={new Set(trend.keys())}
          onToggleTrend={toggleTrend}
        />
      )}
      <DiagnosticsView visible={tab === "obd"} connected={connected} canSend={canSend} requirePro={requirePro} addLog={addLog} />
      {tab === "sniffer" && <SnifferView rows={sniffRef} filter={filter} connected={connected} />}
      {tab === "analyze" && (
        <AnalyzeView connected={connected} file={imported?.info ?? null} dbc={dbc} setDbc={changeDbc} requirePro={requirePro} addLog={addLog} onOpenFile={() => void importTrace()} />
      )}
      {tab === "trace" && (
        <TraceView
          frames={trace}
          filter={filter}
          paused={paused}
          onPause={(p) => { if (!p && importedRef.current) closeImport(); else setPaused(p); }}
          onClear={() => { if (importedRef.current) closeImport(); else { setTrace([]); setTraceSource(null); } }}
          onExport={(k, f) => void exportTrace(k, f)}
          onImport={() => void importTrace()}
          recording={recording}
          onRecord={() => void startRecording()}
          onStopRecord={() => void stopRecording()}
          source={traceSource}
        />
      )}
      <SendTools
        visible={tab === "transmit"}
        connected={connected}
        bridge={{ profiles, addLog }}
        transmit={{ pro, items: txItems, setItems: setTxItems, running: txRunning, setRunning: setTxRunning, canSend, requirePro, addLog }}
      />
      {tab === "signals" && (
        <SignalsView dbc={dbc} latest={latest} canSend={canSend} connected={connected} requirePro={requirePro} addLog={addLog} setDbc={changeDbc} onAdd={() => void loadDbc(true)} onLoad={() => void loadDbc()} onLoadSim={() => void loadSimDbc()} />
      )}
      {tab === "replay" && <ReplayView connected={connected} canSend={canSend} requirePro={requirePro} addLog={addLog} state={replay} update={updateReplay} />}
    </div>
  );

  const simMain = simRunning ? (
    <SimDashboard addLog={addLog} onConnect={() => void monitorSim()} connectedToVirtual={monitoringSim} busName={simOn ? `SocketCAN ${simOn}` : "the virtual bus"} />
  ) : (
    <EmptyState
      icon={<Cable size={20} strokeWidth={1.75} />}
      title="Simulator not running"
      description="Starts a genset that talks J1939, CANopen and OBD-II on the virtual bus. Monitor it from this app."
      action={<Button variant="primary" icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void startSim()}>Start simulator <ProBadge /></Button>}
    />
  );

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100vh", background: "var(--bg)", color: "var(--text)" }}>
      <Toolbar
        title="CAN Explorer"
        icon={appIcon}
        connected={connected}
        onDisconnect={() => { void disconnect(); }}
        onInfo={() => setShowInfo(true)}
      />
      <div style={{ display: "flex", flex: 1, overflow: "hidden" }}>
        <aside className="vt-sidebar" style={{ width: 290, flexShrink: 0, borderRight: "1px solid var(--border)" }}>
          <Section>
            <Segmented
              label="Mode"
              block
              value={mode}
              onChange={(v) => { if (v === "simulator" && !requirePro("The bus simulator")) return; setMode(v); }}
              options={[
                { value: "bus", label: "Bus" },
                { value: "simulator", label: (<>Simulator <ProBadge />{simRunning && <StatusDot tone="success" label="Simulator running" />}</>) },
              ]}
            />
          </Section>
          {mode === "bus" ? busSidebar : simSidebar}
        </aside>
        <main style={{ display: "flex", flex: 1, flexDirection: "column", overflow: "hidden", padding: 8, minWidth: 0, gap: 8 }}>
          {error && (
            <Callout tone="danger">
              <div style={{ display: "flex", gap: 8, alignItems: "flex-start" }}>
                <span style={{ flex: 1 }}>{error}</span>
                <button type="button" className="vt-btn vt-btn--sm vt-btn--ghost" aria-label="Dismiss" onClick={() => setError(null)}><X size={14} /></button>
              </div>
            </Callout>
          )}
          <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
            {mode === "bus" ? busMain : simMain}
          </div>
          <div style={{ height: 220, flexShrink: 0, display: "flex", flexDirection: "column", gap: 6 }}>
            <Tabs
              label="Bottom panel"
              value={bottomTab}
              onChange={setBottomTab}
              items={[
                { value: "log", label: "Log" },
                { value: "trend", label: <>Trend <ProBadge /></>, count: trend.size || undefined },
              ]}
            />
            {bottomTab === "log" ? (
              <LogPanel entries={log} onExport={(f) => addLog("info", `Log exported to ${f}`)} onClear={() => setLog([])} />
            ) : trend.size === 0 ? (
              <div style={{ ...hint, padding: 8 }}>Open a decoded row in the Monitor and click the trend icon next to a signal.</div>
            ) : (
              <TrendPanel
                series={Array.from(trend.values())}
                onRemove={(name) => setTrend((prev) => { const next = new Map(prev); for (const [k, s] of next) if (s.name === name) next.delete(k); return next; })}
                windowSec={trendWindow}
                onWindowChange={setTrendWindow}
                theme="dark"
              />
            )}
          </div>
        </main>
      </div>
      <StatusBar connected={connected} label={conn?.description} error={error}>
        <ToolsButton app="can-explorer" handoff={toolsHandoff} />
      </StatusBar>
      {/* An open bus, recording or running simulator is never cut by an update: it installs at quit instead. */}
      <UpdateBanner busy={connected || recording !== null || simRunning} />

      <Dialog open={showInfo} onClose={() => setShowInfo(false)} title="About CAN Explorer" width={460} footer={(
        <>
          {proStatus && !proStatus.store && (
            <Button variant="ghost" onClick={() => invoke("open_url", { url: "https://github.com/VoltrusID/voltrus-explorers" })}>
              Source on GitHub
            </Button>
          )}
          <Button variant="ghost" onClick={openPrivacy}>Privacy policy</Button>
          <Button block={!proStatus || proStatus.store} onClick={() => setShowInfo(false)}>Close</Button>
        </>
      )}>
        <div style={{ fontSize: "var(--fs-sm)", color: "var(--text-dim)", lineHeight: 1.6 }}>
          <p style={{ margin: "0 0 12px" }}>
            A CAN and CAN FD bus monitor. Connect through a USB adapter (SLCAN, or gs_usb for candleLight firmware) or Linux SocketCAN, watch every identifier and the trace, decode frames with a DBC file and
            label J1939, CANopen and OBD-II traffic, and send frames.
          </p>
          <p style={{ margin: "0 0 12px" }}>
            Pro adds cyclic transmit, sending by signal values, live signal trends, trace recording, trace export, replay of logs, comparing recordings, the signal finders, sending by rules, scripts and fuzzing, bridging two buses, live OBD-II and UDS values, the bus simulator and
            unlimited interface profiles.
          </p>
          <div style={{ borderTop: "1px solid var(--border)", paddingTop: 12, marginBottom: 12 }}>
            {appVersion && <div style={{ marginBottom: 8 }}>Version {appVersion}</div>}
            <ProAboutRow />
            <div style={{ marginTop: 8, display: "flex", gap: 4, flexWrap: "wrap" }}>
              <ReportProblemButton />
              <ToolsButton app="can-explorer" variant="button" />
            </div>
            <div style={{ marginTop: 8 }}>
              <UpdateAboutRow />
            </div>
          </div>
          <p style={{ margin: "0 0 12px", fontSize: "var(--fs-xs)", color: "var(--text-muted)" }}>
            CAN Explorer is an independent tool. CANopen is a registered trademark of CAN in Automation e.V., J1939 is an SAE standard, and CANable, CANUSB and USBtin
            are their makers' products; it is not affiliated with or endorsed by any of them.
          </p>
          <span style={{ color: "var(--text-muted)" }}>Part of the </span>
          <strong style={{ color: "var(--accent-text)" }}>Voltrus</strong>
          <span style={{ color: "var(--text-muted)" }}> suite by </span>
          <strong style={{ color: "var(--text)" }}>JoyoDigitama</strong>
        </div>
      </Dialog>
    </div>
  );
}

export default App;
