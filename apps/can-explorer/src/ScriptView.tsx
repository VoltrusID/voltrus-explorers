import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Badge, Button, ProBadge, SheetSelect, openTextFile, saveTextFile } from "@mactools/ui";
import { FileDown, FileUp, Play, Plus, Square, Trash2 } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { hex, idText } from "./can";
import { EXAMPLE, loadScripts, saveScripts, startScript, type Runner, type Script } from "./script";
import type { FrameView } from "./types";
import type { UdsReply } from "./uds";
import type { SendProps } from "./SendTools";
import { card, hint, row } from "./ui";

const JS = { name: "JavaScript", extensions: ["js", "txt"] };
interface Line { t: number; who: string; text: string; error: boolean }

export default function ScriptView({ visible, connected, canSend, requirePro }: SendProps) {
  const [list, setListState] = useState<Script[]>(loadScripts);
  const setList = useCallback((l: Script[]) => { setListState(l); saveScripts(l); }, []);
  const [sel, setSel] = useState<string>(list[0]?.key ?? "");
  const current = list.find((s) => s.key === sel) ?? list[0];
  const runners = useRef(new Map<string, Runner>());
  const [running, setRunning] = useState<Set<string>>(new Set());
  const [params, setParams] = useState<Map<string, Record<string, unknown>>>(new Map());
  const [log, setLog] = useState<Line[]>([]);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [allow, setAllow] = useState(false);
  const say = useCallback((who: string, text: string, error = false) => setLog((l) => [...l.slice(-499), { t: Date.now(), who, text, error }]), []);

  useEffect(() => {
    const live = runners.current;
    const sub = listen<{ frames: FrameView[] }>("can-frames", ({ payload }) => {
      if (live.size === 0) return;
      const frames = payload.frames.filter((f) => f.dir === "rx" && !f.rtr).map((f) => [f.id, f.data] as [number, number[]]);
      for (const r of live.values()) r.frames(frames);
    });
    return () => { void sub.then((un) => un()); for (const r of [...live.values()]) r.stop(); };
  }, []);
  useEffect(() => { if (!connected) for (const r of [...runners.current.values()]) r.stop(); }, [connected]);

  const start = (s: Script) => {
    if (!requirePro("Scripts")) return;
    runners.current.get(s.key)?.stop();
    const unlocked = allow;
    try {
      runners.current.set(s.key, startScript(s.code, {
        send: (f) => invoke("can_send", { frame: { ...f, rtr: false, data: hex(f.data), rtrLen: 0 } }),
        uds: async (tx, rx, bytes) => {
          const r = await invoke<UdsReply>("uds_raw", { route: { tx, rx, ext: tx > 0x7ff }, request: hex(bytes), confirmed: unlocked });
          if (r.data) return r.data;
          throw new Error(r.refused ? `${idText(tx, tx > 0x7ff)} refused: ${r.refused}` : `${idText(tx, tx > 0x7ff)} did not answer`);
        },
        log: (t, e) => say(s.name, t, e),
        params: (p) => setParams((m) => new Map(m).set(s.key, p)),
        ended: () => {
          runners.current.delete(s.key);
          setRunning((r) => { const n = new Set(r); n.delete(s.key); return n; });
          setParams((m) => { const n = new Map(m); n.delete(s.key); return n; });
        },
      }, unlocked));
      setRunning((r) => new Set(r).add(s.key));
    } catch (e) { say(s.name, String(e), true); }
  };
  const add = (name: string, code: string) => {
    const key = `s${Date.now()}`;
    setList([...list, { key, name, code }]);
    setSel(key);
  };
  const edit = (patch: Partial<Script>) => { if (current) setList(list.map((s) => (s.key === current.key ? { ...s, ...patch } : s))); };
  const load = async () => {
    try {
      const f = await openTextFile(JS);
      if (f) add(f.path.split(/[\\/]/).pop() ?? "Script", f.text);
    } catch (e) { say("Open", String(e), true); }
  };

  if (!visible) return null;
  const on = current ? running.has(current.key) : false;
  const values = current ? params.get(current.key) : undefined;
  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 8 }}>
      <div style={row}>
        <div style={{ width: 200 }}><SheetSelect aria-label="Script" sheetTitle="Script" value={current?.key ?? ""} onChange={(v) => setSel(String(v))}
          options={list.length ? list.map((s) => ({ value: s.key, label: `${running.has(s.key) ? "▶ " : ""}${s.name}` })) : [{ value: "", label: "No scripts" }]} /></div>
        <input className="vt-input" aria-label="Script name" style={{ width: 160 }} value={current?.name ?? ""} disabled={!current} onChange={(e) => edit({ name: e.target.value })} />
        {on ? <Button variant="danger" icon={<Square size={14} strokeWidth={1.75} />} onClick={() => runners.current.get(current!.key)?.stop()}>Stop</Button>
          : <Button variant="primary" disabled={!current || !connected || !canSend} title={connected ? undefined : "Connect to a bus first"} icon={<Play size={14} strokeWidth={1.75} />} onClick={() => current && start(current)}>Run <ProBadge /></Button>}
        <Button icon={<Plus size={14} strokeWidth={1.75} />} onClick={() => add(`Script ${list.length + 1}`, EXAMPLE)}>New</Button>
        <Button icon={<FileUp size={14} strokeWidth={1.75} />} onClick={() => void load()}>Open</Button>
        <Button disabled={!current} icon={<FileDown size={14} strokeWidth={1.75} />} onClick={() => { if (current) saveTextFile(`${current.name.replace(/\.js$/, "")}.js`, current.code, JS).catch((e) => say("Save", String(e), true)); }}>Save</Button>
        {deleting && deleting === current?.key ? (
          <><Button variant="danger" onClick={() => { setList(list.filter((s) => s.key !== current.key)); setDeleting(null); }}>Delete for good</Button><Button variant="ghost" onClick={() => setDeleting(null)}>Keep</Button></>
        ) : <Button variant="ghost" disabled={!current || on} aria-label="Delete script" icon={<Trash2 size={14} strokeWidth={1.75} />} onClick={() => setDeleting(current?.key ?? null)} />}
      </div>
      <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: "var(--fs-sm)" }}>
        <input type="checkbox" checked={allow} disabled={running.size > 0} onChange={(e) => setAllow(e.target.checked)} /> Let uds.request and uds.sendUDS send requests that can change a control unit
      </label>
      <div style={{ display: "flex", flex: 1, minHeight: 0, gap: 8 }}>
        <textarea className="vt-input vt-input--mono" aria-label="Code" spellCheck={false} value={current?.code ?? ""} readOnly={on} onChange={(e) => edit({ code: e.target.value })}
          onKeyDown={(e) => {
            if (e.key !== "Tab" || e.shiftKey) return;
            e.preventDefault();
            const t = e.currentTarget, at = t.selectionStart;
            edit({ code: `${t.value.slice(0, at)}  ${t.value.slice(t.selectionEnd)}` });
            requestAnimationFrame(() => t.setSelectionRange(at + 2, at + 2));
          }}
          style={{ flex: 3, minWidth: 0, height: "100%", resize: "none", fontSize: "var(--fs-sm)", lineHeight: 1.5, whiteSpace: "pre", overflow: "auto" }} />
        <div style={{ flex: 2, minWidth: 0, display: "flex", flexDirection: "column", gap: 8 }}>
          {values && (
            <div style={{ ...card, display: "flex", flexDirection: "column", gap: 4 }}>
              {Object.entries(values).map(([n, v]) => <Param key={n} name={n} value={v} onSet={(x) => runners.current.get(current!.key)?.set(n, x)} />)}
            </div>
          )}
          <div style={{ ...card, flex: 1, minHeight: 0, overflow: "auto", fontSize: "var(--fs-xs)" }}>
            {log.length === 0 ? (
              <span style={hint}>
                Functions you can write: setup(), tick(), gotCommFrame(bus, id, len, data). Functions you can use: host.log(text), host.setTickInterval(ms),
                host.addParameter("name"), can.setFilter(id, mask, 0), can.sendFrame(0, id, len, data), can.sendFDFrame(0, id, len, data, brs), and
                await uds.request(0x7E4, 0x7EC, [0x22, 0x01, 0x01]). Longer messages: isotp.setFilter, isotp.sendISOTP(0, id, len, data) with gotISOTPMessage(bus, id, len, data), and
                uds.setFilter, uds.sendUDS(0, id, service, sublen, sub, len, data) with gotUDSMessage(bus, id, service, sub, len, data). Scripts for SavvyCAN work unchanged on bus 0. They have no access to files or the internet.
              </span>
            ) : log.map((l, i) => (
              <div key={i} className="mono" style={{ color: l.error ? "var(--danger-text, var(--danger))" : undefined, wordBreak: "break-word" }}>
                <span style={{ color: "var(--text-muted)" }}>{new Date(l.t).toLocaleTimeString()} {l.who}: </span>{l.text}
              </div>
            ))}
          </div>
          <div style={row}><Badge>{running.size} running</Badge><span style={{ flex: 1 }} /><Button size="sm" disabled={!log.length} onClick={() => setLog([])}>Clear log</Button></div>
        </div>
      </div>
    </div>
  );
}

/** Shows a variable of the script; what is typed goes to the script on Enter. */
function Param({ name, value, onSet }: { name: string; value: unknown; onSet: (v: unknown) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  const commit = () => {
    if (draft === null) return;
    onSet(typeof value === "boolean" ? draft === "true" : draft.trim() !== "" && Number.isFinite(Number(draft)) ? Number(draft) : draft);
    setDraft(null);
  };
  return (
    <label style={{ display: "flex", gap: 8, alignItems: "center", fontSize: "var(--fs-sm)" }}>
      <span className="mono" style={{ flex: 1 }}>{name}</span>
      <input className="vt-input vt-input--mono" style={{ width: 130 }} value={draft ?? String(value)} onChange={(e) => setDraft(e.target.value)} onBlur={() => setDraft(null)}
        onKeyDown={(e) => { if (e.key === "Enter") commit(); }} />
    </label>
  );
}
