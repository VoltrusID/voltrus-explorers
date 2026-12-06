import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ArrowUpRight, Layers, X } from "lucide-react";
import { Badge, Button, Dialog } from "./primitives";
import {
  EXPLORERS,
  dismissHint,
  footerText,
  getToolsUrl,
  handoffLink,
  hintVisible,
  readHintState,
  showsPlans,
  writeHintState,
  type Capability,
  type ExplorerApp,
  type HintState,
  type OpenOutcome,
  type ToolsHandoff,
  type ToolsInfo,
  type Visual,
} from "./toolsCatalog";

/* ── Shared state: build info, hint dismissals, panel requests ───────────── */

/** Event the macOS Help menu item sends (mt-store `tools::PANEL_EVENT`). */
const PANEL_EVENT = "mt-tools-panel";

function fallbackInfo(): ToolsInfo {
  const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;
  const os = /iPhone|iPad|iPod/.test(ua) ? "ios" : /Windows/.test(ua) ? "windows" : /Mac/.test(ua) ? "macos" : "linux";
  // No backend (a browser preview, an app that does not register `tools_info` yet): the strictest copy, no handoff.
  return { channel: "app_store", os, handoff: false };
}

let infoPromise: Promise<ToolsInfo> | null = null;
function loadInfo(): Promise<ToolsInfo> {
  infoPromise ??= invoke<ToolsInfo>("tools_info").catch(() => fallbackInfo());
  return infoPromise;
}

export function useToolsInfo(): ToolsInfo | null {
  const [info, setInfo] = useState<ToolsInfo | null>(null);
  useEffect(() => {
    let live = true;
    loadInfo().then((i) => { if (live) setInfo(i); });
    return () => { live = false; };
  }, []);
  return info;
}

let hintState: HintState = readHintState();
const hintListeners = new Set<() => void>();
function setHintState(next: HintState) {
  hintState = next;
  writeHintState(next);
  hintListeners.forEach((l) => l());
}
function useHintState(): HintState {
  return useSyncExternalStore(
    (l) => { hintListeners.add(l); return () => hintListeners.delete(l); },
    () => hintState,
  );
}

async function openUrl(url: string) {
  try {
    await invoke("connect_open_url", { url });
  } catch (e) {
    if (!String(e).includes("not found")) throw e;
    await invoke("open_url", { url });
  }
}

/** Opens Voltrus Tools with `handoff` (or just opens it). */
export async function openInTools(app: ExplorerApp, handoff?: ToolsHandoff | null): Promise<OpenOutcome> {
  return invoke<OpenOutcome>("tools_open", { link: handoffLink(app, handoff) });
}

/* ── Visuals: small schematic drawings, one per kind of capability ───────── */

function Diagram({ visual, labels }: { visual: Visual; labels?: [string, string] }) {
  const [a, b] = labels ?? ["", ""];
  const stroke = "var(--border)";
  const accent = "var(--accent)";
  const text = { fontSize: 8, fill: "var(--text-dim)", fontFamily: "var(--font-sans)" } as const;
  const box = (x: number, y: number, w: number, h: number, hi = false) => (
    <rect x={x} y={y} width={w} height={h} rx={3} fill="var(--sunken)" stroke={hi ? accent : stroke} />
  );
  let body;
  switch (visual) {
    case "panes":
      body = (
        <>
          {box(4, 4, 112, 56)}
          <line x1={4} y1={13} x2={116} y2={13} stroke={stroke} />
          {box(8, 17, 50, 39, true)}
          {box(62, 17, 50, 18)}
          {box(62, 38, 50, 18)}
          <text x={12} y={28} {...text}>{a}</text>
          <text x={66} y={29} {...text}>{b}</text>
          <text x={66} y={50} {...text}>…</text>
        </>
      );
      break;
    case "pair":
      body = (
        <>
          {box(4, 10, 50, 44, true)}
          {box(66, 10, 50, 44)}
          <text x={9} y={22} {...text}>{a}</text>
          <text x={71} y={22} {...text}>{b}</text>
          <polyline points="9,46 17,38 25,42 33,30 41,34 49,26" fill="none" stroke={accent} />
          <polyline points="71,46 79,38 87,42 95,30 103,34 111,26" fill="none" stroke={accent} strokeDasharray="2 2" />
        </>
      );
      break;
    case "historian":
      body = (
        <>
          {box(4, 4, 112, 56)}
          <polyline points="10,48 24,40 38,44 52,28 66,34 80,22 94,26 110,16" fill="none" stroke="var(--text-muted)" />
          <polyline points="10,46 24,38 38,42 52,30 66,30 80,24 94,24 110,18" fill="none" stroke={accent} />
          <line x1={80} y1={8} x2={80} y2={56} stroke={stroke} strokeDasharray="2 2" />
          <text x={10} y={14} {...text}>history · live</text>
        </>
      );
      break;
    case "sync":
      body = (
        <>
          {box(6, 18, 34, 26)}
          {box(80, 18, 34, 26)}
          <circle cx={60} cy={14} r={8} fill="none" stroke={accent} />
          <path d="M40 31 H54 M66 31 H80" stroke={accent} />
          <path d="M60 22 V40" stroke={stroke} />
          <circle cx={60} cy={48} r={5} fill="none" stroke={stroke} />
          <circle cx={48} cy={52} r={4} fill="none" stroke={stroke} />
          <circle cx={72} cy={52} r={4} fill="none" stroke={stroke} />
        </>
      );
      break;
    case "serial":
      body = (
        <>
          {box(4, 20, 30, 24, true)}
          {box(86, 20, 30, 24)}
          <text x={9} y={35} {...text}>USB</text>
          <text x={89} y={35} {...text}>PLC</text>
          <path d="M34 28 H86 M34 36 H86" stroke={accent} />
          {[44, 54, 64, 74].map((x) => <rect key={x} x={x} y={24} width={5} height={4} fill={accent} />)}
          <text x={42} y={52} {...text}>RS-485</text>
        </>
      );
      break;
    case "can":
      body = (
        <>
          <path d="M6 30 H114 M6 38 H114" stroke={accent} />
          {[14, 50, 86].map((x, i) => (
            <g key={x}>
              {box(x, 8, 22, 14, i === 0)}
              <line x1={x + 11} y1={22} x2={x + 11} y2={30} stroke={stroke} />
            </g>
          ))}
          <text x={16} y={18} {...text}>sim</text>
          <text x={52} y={18} {...text}>ECU</text>
          <text x={88} y={18} {...text}>ECU</text>
          <text x={6} y={54} {...text}>CAN H / L</text>
        </>
      );
      break;
    case "terminal":
      body = (
        <>
          {box(4, 4, 112, 56)}
          <text x={10} y={20} {...text} fontFamily="var(--font-mono)">$ voltrus read …</text>
          <text x={10} y={34} {...text} fontFamily="var(--font-mono)">40001  231.4</text>
          <text x={10} y={48} {...text} fontFamily="var(--font-mono)">40002  49.98</text>
        </>
      );
      break;
    case "checklist":
      body = (
        <>
          {box(4, 4, 112, 56)}
          {[16, 30, 44].map((y, i) => (
            <g key={y}>
              <rect x={10} y={y - 6} width={8} height={8} rx={1.5} fill="none" stroke={i < 2 ? accent : stroke} />
              {i < 2 && <path d={`M11.5 ${y - 2} l2 2 l3 -4`} stroke={accent} fill="none" />}
              <line x1={24} y1={y - 2} x2={i === 2 ? 70 : 96} y2={y - 2} stroke={stroke} />
            </g>
          ))}
        </>
      );
      break;
  }
  return (
    <svg width={120} height={64} viewBox="0 0 120 64" aria-hidden="true" style={{ flexShrink: 0 }}>
      {body}
    </svg>
  );
}

function CapabilityRow({ cap, plans }: { cap: Capability; plans: boolean }) {
  return (
    <li style={{ display: "flex", gap: 12, alignItems: "flex-start", padding: "10px 0", borderTop: "1px solid var(--border)" }}>
      <Diagram visual={cap.visual} labels={cap.labels} />
      <div style={{ minWidth: 0 }}>
        <div style={{ display: "flex", gap: 6, alignItems: "center", flexWrap: "wrap", fontWeight: 600, color: "var(--text)" }}>
          {cap.title}
          {cap.status === "next" && <Badge tone="info">Next release</Badge>}
          {cap.status === "coming" && <Badge>Coming</Badge>}
          {plans && cap.plan && cap.status === "available" && <Badge tone="accent">{cap.plan}</Badge>}
        </div>
        <p style={{ margin: "2px 0 0", fontSize: "var(--fs-sm)", color: "var(--text-dim)", lineHeight: 1.45 }}>{cap.body}</p>
      </div>
    </li>
  );
}

/* ── Handoff: open Voltrus Tools, or offer it when it is not installed ───── */

function useHandoff(app: ExplorerApp, info: ToolsInfo | null) {
  const [result, setResult] = useState<OpenOutcome | "error" | null>(null);
  const [busy, setBusy] = useState(false);
  const run = useCallback(async (handoff: ToolsHandoff | null | undefined) => {
    setBusy(true);
    setResult(null);
    try {
      setResult(await openInTools(app, handoff));
    } catch {
      setResult("error");
    } finally {
      setBusy(false);
    }
  }, [app]);
  const get = useCallback((surface: string) => {
    if (info) openUrl(getToolsUrl(info, app, surface)).catch(() => {});
  }, [app, info]);
  const reset = useCallback(() => setResult(null), []);
  return { result, busy, run, get, reset };
}

function HandoffResult({ result, onGet, appStore }: { result: OpenOutcome | "error" | null; onGet: () => void; appStore: boolean }) {
  if (!result || result === "opened") return null;
  const getLabel = appStore ? "View in the Mac App Store" : "Download Voltrus Tools";
  const text =
    result === "missing" || result === "error"
      ? "Voltrus Tools is not installed on this computer."
      : "If Voltrus Tools did not open, it is not installed yet.";
  return (
    <div className="vt-callout" role="status" style={{ marginTop: 8, display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 6 }}>
      <span>{text}</span>
      <Button size="sm" onClick={onGet} icon={<ArrowUpRight size={14} />}>{getLabel}</Button>
    </div>
  );
}

/* ── (a) The entry: a button, and one panel per app ─────────────────────── */

// Several buttons may be mounted (the status bar and the About dialog); the first one mounted hosts the panel and the
// menu listener, the others open it. The connection to hand off is the last one any button or hint was given.
let nextId = 0;
let hosts: number[] = [];
let panelOpen = false;
let currentHandoff: ToolsHandoff | null = null;
const panelStore = new Set<() => void>();
const notifyPanel = () => panelStore.forEach((l) => l());
const subscribePanel = (l: () => void) => { panelStore.add(l); return () => { panelStore.delete(l); }; };

function setPanelOpen(open: boolean) {
  panelOpen = open;
  notifyPanel();
}

/** Opens the "Only in Voltrus Tools" panel; `handoff` is the connection its "Open in Voltrus Tools" carries. */
export function openToolsPanel(handoff?: ToolsHandoff | null) {
  if (handoff !== undefined) currentHandoff = handoff;
  setPanelOpen(true);
}

function useRememberHandoff(handoff: ToolsHandoff | null | undefined) {
  useEffect(() => {
    if (handoff !== undefined) currentHandoff = handoff;
  }, [handoff]);
}

function ToolsPanel({ app }: { app: ExplorerApp }) {
  const open = useSyncExternalStore(subscribePanel, () => panelOpen);
  const info = useToolsInfo();
  const hints = useHintState();
  const h = useHandoff(app, info);
  const e = EXPLORERS[app];

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let live = true;
    listen(PANEL_EVENT, () => setPanelOpen(true))
      .then((un) => { if (live) unlisten = un; else un(); })
      .catch(() => { /* no event bridge */ });
    return () => { live = false; unlisten?.(); };
  }, []);
  const reset = h.reset;
  useEffect(() => { if (open) reset(); }, [open, reset]);

  const plans = info ? showsPlans(info.channel) : false;
  const appStore = info?.channel === "app_store";
  const handoff = currentHandoff;
  const carries = !!handoff && e.inTools;

  return (
    <Dialog
      open={open}
      onClose={() => setPanelOpen(false)}
      title="Only in Voltrus Tools"
      width={560}
      footer={
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end", flexWrap: "wrap", width: "100%" }}>
          <Button variant="ghost" onClick={() => h.get("panel")} icon={<ArrowUpRight size={14} />}>
            {appStore ? "View in the Mac App Store" : "Voltrus Tools on voltrus.id"}
          </Button>
          {info?.handoff && (
            <Button variant="primary" loading={h.busy} onClick={() => h.run(handoff)}>
              {carries ? "Open this connection in Voltrus Tools" : "Open Voltrus Tools"}
            </Button>
          )}
        </div>
      }
    >
      <p style={{ margin: "0 0 6px", color: "var(--text-dim)", fontSize: "var(--fs-sm)", lineHeight: 1.5 }}>
        {e.name} does one protocol. Voltrus Tools is the all-protocol app from the same team, for when the job reaches
        past {e.protocol}:
      </p>
      <ul style={{ listStyle: "none", margin: 0, padding: 0 }}>
        {e.capabilities.map((cap) => <CapabilityRow key={cap.id + cap.title} cap={cap} plans={plans} />)}
      </ul>
      <p style={{ margin: "10px 0 0", fontSize: "var(--fs-xs)", color: "var(--text-muted)", lineHeight: 1.5 }}>
        {info ? footerText(info, app) : ""}
        {carries && info?.handoff && " “Open this connection” adds its address, never its password, to Voltrus Tools; nothing connects until you press Connect there."}
      </p>
      <HandoffResult result={h.result} onGet={() => h.get("handoff-missing")} appStore={appStore} />
      <label style={{ display: "flex", gap: 6, alignItems: "center", marginTop: 10, fontSize: "var(--fs-xs)", color: "var(--text-muted)" }}>
        <input
          type="checkbox"
          checked={hints.off}
          onChange={(ev) => setHintState({ ...hintState, off: ev.target.checked })}
        />
        Don't show Voltrus Tools tips in this app
      </label>
    </Dialog>
  );
}

export interface ToolsButtonProps {
  app: ExplorerApp;
  /** The connection "Open in Voltrus Tools" carries, when there is one. */
  handoff?: ToolsHandoff | null;
  /** `compact`: an icon and a short label, for status bars. `button`: a small ghost button, for About dialogs. */
  variant?: "compact" | "button";
  /** Full width (`button` only). */
  block?: boolean;
}

/**
 * "Only in Voltrus Tools": opens the panel with what Voltrus Tools adds for this protocol and the "Open in Voltrus
 * Tools" handoff. The panel also opens from the macOS Help menu item and from a hint's "What else it adds".
 */
export function ToolsButton({ app, handoff, variant = "compact", block }: ToolsButtonProps) {
  const [id] = useState(() => ++nextId);
  const [, force] = useState(0);
  useRememberHandoff(handoff);
  useEffect(() => {
    hosts = [...hosts, id];
    const rerender = () => force((n) => n + 1);
    panelStore.add(rerender);
    notifyPanel();
    return () => {
      hosts = hosts.filter((x) => x !== id);
      panelStore.delete(rerender);
      notifyPanel();
    };
  }, [id]);
  const isHost = hosts[0] === id;
  const label = "Only in Voltrus Tools";
  return (
    <>
      {variant === "compact" ? (
        <button
          type="button"
          className="vt-statusbar__item"
          onClick={() => openToolsPanel(handoff)}
          title="What Voltrus Tools, the all-protocol app, adds to this one"
          style={{ marginLeft: "auto", background: "none", border: 0, padding: 0, cursor: "pointer", color: "var(--text-muted)", display: "inline-flex", gap: 4, alignItems: "center", font: "inherit" }}
        >
          <Layers size={12} strokeWidth={1.75} aria-hidden="true" />
          {label}
        </button>
      ) : (
        <Button size="sm" variant="ghost" block={block} icon={<Layers size={14} strokeWidth={1.75} />} onClick={() => openToolsPanel(handoff)}>
          {label}
        </Button>
      )}
      {/* Portalled: a status bar's nowrap and stacking must not reach the panel. */}
      {isHost && createPortal(<ToolsPanel app={app} />, document.body)}
    </>
  );
}

/* ── (b) A contextual hint, dismissed for good with its ✕ ─────────────────── */

export interface ToolsHintProps {
  app: ExplorerApp;
  /** Shown only while true (e.g. connected). */
  show: boolean;
  handoff?: ToolsHandoff | null;
  /** Overrides the app's default hint (`EXPLORERS[app].hint`). */
  id?: string;
  text?: string;
}

export function ToolsHint({ app, show, handoff, id, text }: ToolsHintProps) {
  const info = useToolsInfo();
  const hints = useHintState();
  const h = useHandoff(app, info);
  const e = EXPLORERS[app];
  useRememberHandoff(handoff);
  const hintId = id ?? e.hint.id;
  if (!show || !info || !hintVisible(hints, hintId)) return null;
  const carries = handoff && e.inTools;
  return (
    <div className="vt-callout" role="note" style={{ marginTop: 8, flexDirection: "column", gap: 6 }} data-tools-hint={hintId}>
      <div style={{ display: "flex", gap: 6, alignItems: "flex-start" }}>
        <Layers size={14} strokeWidth={1.75} aria-hidden="true" style={{ marginTop: 2 }} />
        <div style={{ flex: 1, minWidth: 0 }}>{text ?? e.hint.text}</div>
        <button
          type="button"
          aria-label="Don't show this tip again"
          title="Don't show this tip again"
          onClick={() => setHintState(dismissHint(hintState, hintId))}
          style={{ background: "none", border: 0, padding: 0, cursor: "pointer", color: "var(--text-muted)", lineHeight: 0 }}
        >
          <X size={14} />
        </button>
      </div>
      <div style={{ display: "flex", gap: 6, flexWrap: "wrap", paddingLeft: 20 }}>
        {info.handoff && (
          <Button size="sm" loading={h.busy} onClick={() => h.run(handoff)}>
            {carries ? "Open in Voltrus Tools" : "Open Voltrus Tools"}
          </Button>
        )}
        <Button size="sm" variant="ghost" onClick={() => openToolsPanel(handoff)}>What else it adds</Button>
      </div>
      <HandoffResult result={h.result} onGet={() => h.get("hint")} appStore={info.channel === "app_store"} />
    </div>
  );
}
