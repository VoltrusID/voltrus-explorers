import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Point } from "./analyze";
import { fmtNum } from "./can";

function useWidth() {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(600);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setWidth(Math.max(120, el.clientWidth)));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, width] as const;
}

/** A marked moment. */
export interface Mark { ts: number; text: string }

const text: React.CSSProperties = { fontSize: "var(--fs-xs)", fill: "var(--text-dim)" };
const tip: React.CSSProperties = {
  position: "absolute", top: 0, pointerEvents: "none", background: "var(--card)", border: "1px solid var(--border)", borderRadius: "var(--radius-sm)",
  padding: "2px 6px", fontSize: "var(--fs-xs)", whiteSpace: "nowrap", zIndex: 2,
};
const LEFT = 56, RIGHT = 8, TOP = 8;

/** One value over time. It holds between frames, so the line has steps. `t0` is the time shown as 0. */
export function ValueChart({ points, height = 140, t0, label, range, axis = true, marks = [] }: {
  points: Point[]; height?: number; t0: number; label: string; range?: [number, number]; axis?: boolean; marks?: Mark[];
}) {
  const [ref, width] = useWidth();
  const [at, setAt] = useState<number | null>(null);
  const bottom = axis ? 20 : 6;
  const from = points[0]?.[0] ?? 0;
  const span = Math.max(1, (points[points.length - 1]?.[0] ?? 1) - from);
  let [lo, hi] = range ?? points.reduce<[number, number]>(([a, b], p) => [Math.min(a, p[1]), Math.max(b, p[1])], [Infinity, -Infinity]);
  if (lo === hi) { lo -= 1; hi += 1; }
  const w = width - LEFT - RIGHT, h = height - TOP - bottom;
  const x = (t: number) => LEFT + ((t - from) / span) * w;
  const y = (v: number) => TOP + (1 - (v - lo) / (hi - lo)) * h;
  const path = points.map((p, i) => (i === 0 ? `M${x(p[0]).toFixed(1)},${y(p[1]).toFixed(1)}` : `H${x(p[0]).toFixed(1)}V${y(p[1]).toFixed(1)}`)).join("");
  const p = at === null ? null : points[at];
  return (
    <div ref={ref} style={{ position: "relative", height }}>
      <svg width={width} height={height} role="img" aria-label={`${label}, from ${fmtNum(lo)} to ${fmtNum(hi)}`} style={{ display: "block" }}
        onMouseLeave={() => setAt(null)}
        onMouseMove={(e) => {
          const t = from + ((e.clientX - e.currentTarget.getBoundingClientRect().left - LEFT) / w) * span;
          let a = 0, b = points.length - 1;
          while (a < b) { const m = (a + b + 1) >> 1; if (points[m][0] <= t) a = m; else b = m - 1; }
          setAt(points.length ? a : null);
        }}>
        {[lo, hi].map((v) => (
          <g key={v}>
            <line x1={LEFT} x2={width - RIGHT} y1={y(v)} y2={y(v)} stroke="var(--border)" />
            <text x={LEFT - 6} y={y(v) + 4} textAnchor="end" style={text}>{fmtNum(v)}</text>
          </g>
        ))}
        {axis && [0, 0.5, 1].map((k) => (
          <text key={k} x={LEFT + w * k} y={height - 4} textAnchor={k === 0 ? "start" : k === 1 ? "end" : "middle"} style={text}>{((from + span * k - t0) / 1e6).toFixed(1)} s</text>
        ))}
        {marks.filter((m) => m.ts >= from && m.ts <= from + span).map((m, i) => (
          <g key={i}><title>{m.text}</title><line x1={x(m.ts)} x2={x(m.ts)} y1={TOP} y2={TOP + h} stroke="var(--text-muted)" strokeDasharray="3 3" />{axis && <text x={x(m.ts) + 3} y={TOP + 10} style={text}>{m.text.slice(0, 14)}</text>}</g>
        ))}
        <path d={path} fill="none" stroke="var(--accent-text)" strokeWidth={2} strokeLinejoin="round" />
        {p && <line x1={x(p[0])} x2={x(p[0])} y1={TOP} y2={TOP + h} stroke="var(--text-muted)" />}
        {p && <circle cx={x(p[0])} cy={y(p[1])} r={4} fill="var(--accent-text)" stroke="var(--card)" strokeWidth={2} />}
      </svg>
      {p && <span className="mono" style={{ ...tip, ...(x(p[0]) > width / 2 ? { right: width - x(p[0]) + 8 } : { left: x(p[0]) + 8 }) }}>{fmtNum(p[1])} at {((p[0] - t0) / 1e6).toFixed(3)} s</span>}
    </div>
  );
}

const ROW = 14;
const LABEL = 84;

/** Frames per identifier over time: the stronger the green, the more frames in that slice. */
export function ActivityChart({ rows, seconds, marks = [], onPick }: { rows: { label: string; bins: number[] }[]; seconds: number; marks?: { at: number; text: string }[]; onPick: (index: number) => void }) {
  const [ref, width] = useWidth();
  const canvas = useRef<HTMLCanvasElement>(null);
  const [at, setAt] = useState<{ row: number; bin: number; x: number; y: number } | null>(null);
  const w = width - LABEL, h = rows.length * ROW;
  const bins = rows[0]?.bins.length ?? 1;
  useEffect(() => {
    const c = canvas.current;
    const g = c?.getContext("2d");
    if (!c || !g) return;
    const k = window.devicePixelRatio || 1;
    c.width = w * k;
    c.height = h * k;
    g.scale(k, k);
    g.fillStyle = getComputedStyle(c).color;
    rows.forEach((r, i) => {
      // Each row against its own busiest slice: a slow identifier shows its gaps as clearly as a fast one.
      const top = Math.max(1, ...r.bins);
      r.bins.forEach((n, b) => {
        if (n === 0) return;
        g.globalAlpha = 0.2 + 0.8 * (n / top);
        g.fillRect((b * w) / bins, i * ROW, w / bins + 0.5, ROW - 2);
      });
    });
  }, [rows, w, h, bins]);
  return (
    <div ref={ref} style={{ position: "relative", height: h }}>
      {rows.map((r, i) => (
        <button key={r.label} type="button" className="mono" onClick={() => onPick(i)} title="Open this message"
          style={{ all: "unset", cursor: "pointer", position: "absolute", top: i * ROW, left: 0, width: LABEL - 8, height: ROW, lineHeight: `${ROW}px`, fontSize: 11, color: "var(--text-dim)" }}>{r.label}</button>
      ))}
      <canvas ref={canvas} role="img" aria-label="Frames per identifier over time" style={{ position: "absolute", left: LABEL, top: 0, width: w, height: h, color: "var(--accent-text)", cursor: "pointer" }}
        onMouseLeave={() => setAt(null)}
        onMouseMove={(e) => {
          const b = e.currentTarget.getBoundingClientRect();
          const [x, y] = [e.clientX - b.left, e.clientY - b.top];
          const [rowAt, bin] = [Math.floor(y / ROW), Math.floor((x / w) * bins)];
          setAt(rows[rowAt] && bin >= 0 && bin < bins ? { row: rowAt, bin, x: x + LABEL, y } : null);
        }}
        onClick={() => at && onPick(at.row)} />
      {marks.map((m, i) => <span key={i} title={m.text} style={{ position: "absolute", left: LABEL + (m.at / Math.max(seconds, 1e-6)) * w, top: 0, height: h, borderLeft: "2px dashed var(--text)" }} />)}
      {at && (
        <span className="mono" style={{ ...tip, top: at.y + 14, ...(at.x > width / 2 ? { right: width - at.x + 8 } : { left: at.x + 8 }) }}>
          {rows[at.row]?.label}: {rows[at.row]?.bins[at.bin]} frames at {((at.bin / bins) * seconds).toFixed(1)} s
        </span>
      )}
    </div>
  );
}
