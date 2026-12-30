import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Button, Callout, IconButton, ProBadge } from "@mactools/ui";
import { Play, Plus, Square, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { loadRules, saveRules, toRule, type RuleForm, type RuleIn } from "./rules";
import type { SendProps } from "./SendTools";
import { card, hint, row, th } from "./ui";

export default function RulesView({ visible, connected, canSend, requirePro }: SendProps) {
  const [rules, setRulesState] = useState<RuleForm[]>(loadRules);
  const setRules = useCallback((l: RuleForm[]) => { setRulesState(l); saveRules(l); }, []);
  const [problems, setProblems] = useState<Map<string, string>>(new Map());
  const [counts, setCounts] = useState<Record<string, number>>({});
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const sub = listen<{ counts?: Record<string, number>; stopped?: boolean; error?: string }>("can-rules", ({ payload: p }) => {
      if (p.counts) setCounts(p.counts);
      if (p.stopped) setRunning(false);
      if (p.error) setError(p.error);
    });
    return () => { void sub.then((un) => un()); };
  }, []);
  useEffect(() => { setRunning(false); }, [connected]);
  // The backend knows the syntax; ask it about each line a moment after typing.
  useEffect(() => {
    let on = true;
    const t = setTimeout(async () => {
      const out = new Map<string, string>();
      for (const r of rules) {
        const x = toRule(r);
        const p = typeof x === "string" ? x : await invoke<string | null>("rule_check", { rule: x }).catch(String);
        if (p) out.set(r.key, p);
      }
      if (on) setProblems(out);
    }, 250);
    return () => { on = false; clearTimeout(t); };
  }, [rules]);

  if (!visible) return null;
  const edit = (key: string, patch: Partial<RuleForm>) => setRules(rules.map((r) => (r.key === key ? { ...r, ...patch } : r)));
  const active = rules.filter((r) => r.on);
  const start = async () => {
    if (!requirePro("Rules")) return;
    setError(null);
    try {
      await invoke("rules_start", { rules: active.map(toRule).filter((r): r is RuleIn => typeof r !== "string") });
      setCounts({});
      setRunning(true);
    } catch (e) { setError(String(e)); }
  };
  const text = (r: RuleForm, k: "name" | "id" | "data" | "triggers" | "changes", label: string, mono = true) => (
    <input className={`vt-input${mono ? " vt-input--mono" : ""}`} aria-label={label} spellCheck={false} disabled={running} value={r[k]} onChange={(e) => edit(r.key, { [k]: e.target.value })} />
  );
  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 8 }}>
      <div style={row}>
        {running ? <Button variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => { void invoke("rules_stop"); setRunning(false); }}>Stop</Button>
          : <Button variant="primary" disabled={!connected || !canSend || active.length === 0 || active.some((r) => problems.has(r.key))} icon={<Play size={14} strokeWidth={1.75} />} onClick={() => void start()}>Start {active.length} rule{active.length === 1 ? "" : "s"} <ProBadge /></Button>}
        <Button disabled={running} icon={<Plus size={14} strokeWidth={1.75} />} onClick={() => setRules([...rules, { key: `r${Date.now()}`, on: true, name: "", id: "100", data: "00 00", fd: false, triggers: "id0x200", changes: "" }])}>Add rule</Button>
        {!connected && <span style={hint}>Connect to a bus to start them.</span>}
      </div>
      {error && <Callout tone="danger">{error}</Callout>}
      <div style={{ ...card, flex: 1, minHeight: 0, overflow: "auto" }}>
        <table className="vt-table" style={{ width: "100%" }}>
          <thead><tr><th style={{ ...th, width: 30 }}>On</th><th style={th}>Name</th><th style={{ ...th, width: 100 }}>ID (hex)</th><th style={th}>Data (hex)</th><th style={th}>Send when</th><th style={th}>Change bytes</th><th style={th} className="is-num">Sent</th><th style={th} /></tr></thead>
          <tbody>
            {rules.map((r) => (
              <tr key={r.key}>
                <td><input type="checkbox" aria-label="On" checked={r.on} disabled={running} onChange={(e) => edit(r.key, { on: e.target.checked })} /></td>
                <td>{text(r, "name", "Name", false)}</td>
                <td>{text(r, "id", "Identifier")}</td>
                <td>{text(r, "data", "Data")}{problems.has(r.key) && <div role="alert" style={{ ...hint, color: "var(--danger-text, var(--danger))" }}>{problems.get(r.key)}</div>}</td>
                <td>{text(r, "triggers", "Send when")}</td>
                <td>{text(r, "changes", "Change bytes")}</td>
                <td className="is-num">{counts[r.key] ?? ""}</td>
                <td><IconButton label="Remove" disabled={running} onClick={() => setRules(rules.filter((x) => x.key !== r.key))}><Trash2 size={14} strokeWidth={1.75} /></IconButton></td>
              </tr>
            ))}
          </tbody>
        </table>
        <div style={{ ...hint, marginTop: 10, display: "grid", gap: 4 }}>
          <span><strong>Send when</strong>: <span className="mono">100ms</span> every 100 ms; <span className="mono">id0x200</span> when 200 arrives; <span className="mono">id0x200 5ms 10x</span> 5 ms after it, ten times at most. Several, with commas.</span>
          <span><strong>Change bytes</strong>, before each frame: <span className="mono">D0=D0+1</span>; <span className="mono">D1=ID:0x200:D3&0xF0</span> takes byte 3 of the last 200 received. Operators + - * / % & | ^ work from left to right. Numbers are decimal, or hex with 0x.</span>
          <span>This is the syntax of SavvyCAN's frame sender, so lines from there work here.</span>
        </div>
      </div>
    </div>
  );
}
