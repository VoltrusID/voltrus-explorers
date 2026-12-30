import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Badge, Button, Callout, EmptyState, Field, ProBadge, Segmented, SheetSelect } from "@mactools/ui";
import { ArrowLeftRight, Play, Square } from "lucide-react";
import { useEffect, useState } from "react";
import { parseKeys } from "./AnalyzeView";
import { configOf, ifaceProblem, type Profile } from "./can";
import type { SendProps } from "./SendTools";
import { card, hint, row, type AddLog } from "./ui";

export interface BridgeProps { profiles: Profile[]; addLog: AddLog }
interface Status { there: number; back: number; failed: number; problem: string | null; stopped?: boolean }

export default function BridgeView({ visible, connected, canSend, requirePro, profiles, addLog }: SendProps & BridgeProps) {
  const [name, setName] = useState("");
  const [way, setWay] = useState<"both" | "there" | "back">("both");
  const [ids, setIds] = useState("");
  const [block, setBlock] = useState(false);
  const [running, setRunning] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState<Status | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const sub = listen<Status>("can-bridge", ({ payload: p }) => {
      setStatus(p);
      if (p.stopped) { setRunning(null); if (p.problem) setError(p.problem); void invoke("bridge_stop").catch(() => undefined); }
    });
    return () => { void sub.then((un) => un()); };
  }, []);
  useEffect(() => { setRunning(null); setStatus(null); }, [connected]);
  if (!visible) return null;
  if (!connected) return <EmptyState icon={<ArrowLeftRight size={20} strokeWidth={1.75} />} title="Connect to the first bus" description="A bridge passes frames between the open bus and a second one. Save the second adapter as a profile on the left, then connect to the first." />;
  const start = async () => {
    if (!requirePro("Bridging two buses")) return;
    const p = profiles.find((x) => x.name === name);
    if (!p) { setError("Pick the profile of the second bus."); return; }
    const problem = ifaceProblem(p);
    const keys = parseKeys(ids);
    if (problem || typeof keys === "string") { setError(problem ?? String(keys)); return; }
    setBusy(true);
    setError(null);
    try {
      setRunning(await invoke<string>("bridge_start", { request: { config: configOf(p), there: way !== "back", back: way !== "there", keys, block } }));
      setStatus(null);
    } catch (e) { setError(String(e)); addLog("error", `Bridge: ${String(e)}`); } finally { setBusy(false); }
  };
  const stop = async () => { await invoke("bridge_stop").catch(() => undefined); setRunning(null); };
  const on = running !== null;
  return (
    <div style={{ ...card, display: "flex", flexDirection: "column", gap: 10, overflow: "auto" }}>
      {error && <Callout tone="danger">{error}</Callout>}
      <div style={{ ...row, alignItems: "flex-end" }}>
        <div style={{ width: 240 }}><Field label="Second bus (a saved profile)"><SheetSelect aria-label="Second bus" sheetTitle="Second bus" value={name} disabled={on} onChange={(v) => setName(String(v))}
          options={[{ value: "", label: profiles.length ? "Pick a profile" : "No saved profiles" }, ...profiles.map((p) => ({ value: p.name, label: p.name }))]} /></Field></div>
        <Segmented label="Direction" value={way} onChange={setWay} options={[{ value: "both", label: "Both ways" }, { value: "there", label: "Open bus to second" }, { value: "back", label: "Second to open bus" }]} />
      </div>
      <div style={{ ...row, alignItems: "flex-end" }}>
        <Segmented label="Which identifiers" value={block ? "block" : "only"} onChange={(v) => setBlock(v === "block")} options={[{ value: "only", label: "Only these IDs" }, { value: "block", label: "All but these IDs" }]} />
        <div style={{ flex: 1, minWidth: 200 }}><Field label="IDs (hex); empty passes everything"><input className="vt-input vt-input--mono" value={ids} disabled={on} placeholder="165, 18FEF100" onChange={(e) => setIds(e.target.value)} /></Field></div>
      </div>
      <div style={row}>
        {on ? <Button variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => void stop()}>Stop</Button>
          : <Button variant="primary" disabled={busy || !name || (!canSend && way !== "there")} icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void start()}>{busy ? "Opening" : <>Start bridge <ProBadge /></>}</Button>}
        {on && <Badge tone="success">Bridged to {running}</Badge>}
        {status && <><Badge>{status.there.toLocaleString()} to the second</Badge><Badge>{status.back.toLocaleString()} back</Badge>{status.failed > 0 && <Badge tone="danger" title={status.problem ?? undefined}>{status.failed.toLocaleString()} failed</Badge>}</>}
      </div>
      <span style={hint}>
        Connect the two adapters to two separate buses. On one and the same bus, both ways would send every frame round and round. To look at what one device says, cut the bus
        open and put it alone on one side. Frames from the second bus show here as sent frames.
      </span>
      <Callout tone="warn">A bridge adds delay, and in a vehicle it can break safety functions. Use it parked or on the bench.</Callout>
    </div>
  );
}
