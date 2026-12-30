import { Badge, Button, EmptyState, Segmented } from "@mactools/ui";
import { Radar } from "lucide-react";
import { useEffect, useMemo, useState, type RefObject } from "react";
import { frameFilter, idText } from "./can";
import { clearNotch, notchSeen, type SniffRow } from "./sniff";
import { hint, row } from "./ui";

/** Rows go away when their identifier has been quiet this long (µs), as in cansniffer. */
const EXPIRE_US = 5e6;
const HOT_US = 1e6;
const UP = "var(--accent-text)";
const DOWN = "var(--danger)";

interface Props { rows: RefObject<Map<string, SniffRow>>; filter: string; connected: boolean }

export default function SnifferView({ rows, filter, connected }: Props) {
  const [view, setView] = useState<"hex" | "bits">("hex");
  const [keepAll, setKeepAll] = useState(false);
  const [onlyNew, setOnlyNew] = useState(false);
  const [learning, setLearning] = useState(false);
  const [notched, setNotched] = useState(0);
  const [, tick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => {
      if (learning) setNotched(notchSeen(rows.current));
      tick((n) => n + 1);
    }, 200);
    return () => clearInterval(t);
  }, [learning, rows]);
  const query = useMemo(() => frameFilter({ ids: filter, text: "", data: "" }), [filter]);
  const now = Date.now() * 1000;
  const all = [...rows.current.values()];
  const shown = all
    .filter((r) => (keepAll || now - r.lastTs < EXPIRE_US) && (!onlyNew || r.lastHot > 0) && query.test({ id: r.id, ext: r.ext, data: r.data }))
    .sort((a, b) => Number(a.ext) - Number(b.ext) || a.id - b.id);

  if (all.length === 0) {
    return (
      <EmptyState icon={<Radar size={20} strokeWidth={1.75} />} title="Nothing to sniff yet"
        description={connected ? "Bytes light up here as they change, once frames arrive." : "Connect to a bus: the Sniffer shows live frames, and lights up the bytes that change."} />
    );
  }
  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 8 }}>
      <div style={row}>
        <Segmented label="Show data as" value={view} onChange={setView} options={[{ value: "hex", label: "Bytes" }, { value: "bits", label: "Bits" }]} />
        <Button size="sm" variant={learning ? "primary" : undefined} aria-pressed={learning} onClick={() => setLearning(!learning)}
          title="While this is on, everything that changes is treated as noise">{learning ? "Stop learning noise" : "Learn noise"}</Button>
        <Button size="sm" onClick={() => setNotched(notchSeen(rows.current))} title="Treat every bit that has changed so far as noise">Mute what changed</Button>
        <Button size="sm" disabled={notched === 0} onClick={() => { clearNotch(rows.current); setNotched(0); setLearning(false); }}>Unmute all</Button>
        {notched > 0 && <Badge>{notched} bits muted</Badge>}
        <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
          <input type="checkbox" checked={onlyNew} onChange={(e) => setOnlyNew(e.target.checked)} /> Only IDs with new changes
        </label>
        <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
          <input type="checkbox" checked={keepAll} onChange={(e) => setKeepAll(e.target.checked)} /> Keep quiet IDs
        </label>
        <span style={{ flex: 1 }} />
        <Badge>{shown.length} of {all.length} IDs</Badge>
      </div>
      <div style={{ flex: 1, minHeight: 0, overflow: "auto", background: "var(--card)", border: "1px solid var(--border)", borderRadius: "var(--radius-lg)", padding: "4px 8px" }}>
        {shown.length === 0 && <div style={{ ...hint, padding: 8 }}>{onlyNew ? "No new changes yet. Do the thing you are looking for now." : "No identifier to show."}</div>}
        {shown.map((r) => (
          <div key={r.key} className="mono can-mon-row" style={{ display: "flex", gap: 12, minHeight: 24, alignItems: "center", fontSize: "var(--fs-sm)", borderBottom: "1px solid var(--border)" }}>
            <span style={{ width: 84, flexShrink: 0, color: now - r.lastTs > EXPIRE_US ? "var(--text-muted)" : undefined }}>{idText(r.id, r.ext)}</span>
            <span style={{ display: "flex", flexWrap: "wrap", gap: view === "hex" ? 6 : 10 }}>
              {r.data.map((b, i) => <Cell key={i} value={b} dir={r.dir[i]} hot={r.hot[i]} notch={r.notch[i]} age={now - r.at[i]} bits={view === "bits"} />)}
            </span>
          </div>
        ))}
      </div>
      <span style={hint}>
        Green ▲ went up, red ▼ went down in the last second. To find a signal: press “Learn noise” and leave everything alone for a few seconds, stop
        learning, tick “Only IDs with new changes”, then do the thing (press the brake, switch the lights).
      </span>
    </div>
  );
}

function Cell({ value, dir, hot, notch, age, bits }: { value: number; dir: number; hot: number; notch: number; age: number; bits: boolean }) {
  const on = age < HOT_US && hot !== 0;
  const color = on ? (dir > 0 ? UP : DOWN) : notch === 255 ? "var(--text-muted)" : undefined;
  if (!bits) {
    return (
      <span style={{ color, fontWeight: on ? 700 : undefined, whiteSpace: "nowrap" }}>
        {value.toString(16).toUpperCase().padStart(2, "0")}
        <span aria-hidden style={{ fontSize: 8, display: "inline-block", width: 8 }}>{on ? (dir > 0 ? "▲" : "▼") : ""}</span>
      </span>
    );
  }
  return (
    <span style={{ whiteSpace: "nowrap" }}>
      {[7, 6, 5, 4, 3, 2, 1, 0].map((n) => {
        const set = (value >> n) & 1;
        const fresh = on && (hot >> n) & 1;
        return <span key={n} style={{ color: fresh ? (set ? UP : DOWN) : (notch >> n) & 1 ? "var(--text-muted)" : set ? undefined : "var(--text-dim)", fontWeight: fresh ? 700 : undefined }}>{set}</span>;
      })}
    </span>
  );
}
