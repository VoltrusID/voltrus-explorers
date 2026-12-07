import { Button, EmptyState } from "@mactools/ui";
import { Trash2 } from "lucide-react";
import type { Dnp3Point } from "./points";
import { bySourceTime, clockTime, eventPointName, eventValueText, type FrameEvent, type SoeEntry } from "./wire";

const box: React.CSSProperties = {
  flex: 1,
  minHeight: 0,
  overflow: "auto",
  fontFamily: "var(--font-mono)",
  fontSize: "var(--fs-xs)",
  background: "var(--sunken)",
  border: "1px solid var(--border)",
  borderRadius: "var(--radius)",
};
const cell: React.CSSProperties = { padding: "2px 8px", whiteSpace: "nowrap", verticalAlign: "top", textAlign: "left" };
const head: React.CSSProperties = { ...cell, position: "sticky", top: 0, background: "var(--surface)", color: "var(--text-muted)", fontWeight: 500 };

function PanelHeader({ title, count, onClear }: { title: string; count: number; onClear: () => void }) {
  return (
    <div style={{ display: "flex", alignItems: "center", gap: 8, padding: "4px 0" }}>
      <span style={{ fontSize: "var(--fs-xs)", color: "var(--text-muted)" }}>{title}: {count}</span>
      <span style={{ flex: 1 }} />
      <Button size="sm" variant="ghost" icon={<Trash2 size={14} strokeWidth={1.75} />} onClick={onClear}>Clear</Button>
    </div>
  );
}

/** Every application fragment and link frame, decoded to one line, with its octets in hex. */
export function FramesPanel({ frames, onClear }: { frames: FrameEvent[]; onClear: () => void }) {
  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0 }}>
      <PanelHeader title="Frames" count={frames.length} onClear={onClear} />
      {frames.length === 0 ? (
        <EmptyState compact title="No frames yet" description="Connect to an outstation or start the simulator: every frame both sides exchange is listed here, decoded." />
      ) : (
        <div style={box} role="log" aria-label="Frame log">
          <table style={{ borderCollapse: "collapse", width: "100%" }}>
            <thead>
              <tr>
                <th style={head}>Time</th>
                <th style={head}>Side</th>
                <th style={head}>Dir</th>
                <th style={{ ...head, textAlign: "right" }}>Octets</th>
                <th style={head}>Decoded</th>
                <th style={head}>Fragment (hex)</th>
              </tr>
            </thead>
            <tbody>
              {frames.map((f, i) => (
                <tr key={i}>
                  <td style={cell}>{clockTime(f.atMs)}</td>
                  <td style={cell}>{f.side}</td>
                  <td style={{ ...cell, color: f.sent ? "var(--accent-text)" : "var(--success-text, var(--text))" }}>{f.sent ? "TX" : "RX"}</td>
                  <td style={{ ...cell, textAlign: "right" }}>{f.octets}</td>
                  <td style={cell}>{f.summary}</td>
                  <td style={{ ...cell, color: "var(--text-muted)", whiteSpace: "normal", wordBreak: "break-all" }}>{f.hex}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/** Sequence of events: every event a poll carried, in the order it happened at the outstation. */
export function SoePanel({ entries, points, onClear }: { entries: SoeEntry[]; points: Dnp3Point[]; onClear: () => void }) {
  const ordered = bySourceTime(entries);
  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0 }}>
      <PanelHeader title="Events" count={entries.length} onClear={onClear} />
      {entries.length === 0 ? (
        <EmptyState compact title="No events yet" description="Events come with polls: each one is listed with the time the outstation stamped it and the time it arrived." />
      ) : (
        <div style={box} role="log" aria-label="Sequence of events">
          <table style={{ borderCollapse: "collapse", width: "100%" }}>
            <thead>
              <tr>
                <th style={head}>Outstation time</th>
                <th style={head}>Received</th>
                <th style={head}>Point</th>
                <th style={head}>Object</th>
                <th style={{ ...head, textAlign: "right" }}>Value</th>
                <th style={head}>Flags</th>
              </tr>
            </thead>
            <tbody>
              {ordered.map((e, i) => (
                <tr key={i}>
                  <td style={cell}>{clockTime(e.time)}</td>
                  <td style={{ ...cell, color: "var(--text-muted)" }}>{clockTime(e.receivedMs)}</td>
                  <td style={cell}>{eventPointName(e, points)}</td>
                  <td style={{ ...cell, color: "var(--text-muted)" }}>g{e.group}v{e.variation} #{e.index}</td>
                  <td style={{ ...cell, textAlign: "right" }}>{eventValueText(e)}</td>
                  <td style={cell}>{e.flags.join(" ")}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}
