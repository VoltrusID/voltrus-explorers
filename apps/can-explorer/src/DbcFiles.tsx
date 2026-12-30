import { invoke } from "@tauri-apps/api/core";
import { Badge, Button, Callout, Dialog, pickSavePath } from "@mactools/ui";
import { FileDown, Plus, X } from "lucide-react";
import { useEffect, useState } from "react";
import { idText } from "./can";
import { diffDbc, type DbcDiff } from "./dbcEdit";
import type { DbcView } from "./types";
import { hint, row, type AddLog } from "./ui";

/** The loaded DBC files: add, save, unload, compare. */
export default function DbcFiles({ dbc, setDbc, onAdd, onNewMessage, addLog }: { dbc: DbcView; setDbc: (v: DbcView | null) => void; onAdd: () => void; onNewMessage: (file: number) => void; addLog: AddLog }) {
  const files = dbc.files ?? [];
  const [sel, setSel] = useState(0);
  const [leaving, setLeaving] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [diff, setDiff] = useState<{ a: string; b: string; list: DbcDiff[] } | null>(null);
  const at = Math.min(sel, files.length - 1);
  useEffect(() => setLeaving(null), [files.length]);
  const run = async (f: () => Promise<void>) => { setError(null); try { await f(); } catch (e) { setError(String(e)); } };
  const unload = (i: number) => run(async () => {
    if (files[i].dirty && leaving !== i) { setLeaving(i); return; }
    setDbc(await invoke<DbcView | null>("dbc_unload", { file: i }));
  });
  const save = (i: number) => run(async () => {
    const path = await pickSavePath(files[i].name, { name: "DBC", extensions: ["dbc"] });
    if (!path) return;
    setDbc(await invoke<DbcView>("dbc_save", { file: i, path }));
    addLog("info", `DBC saved to ${path}`);
  });
  const compare = () => run(async () => {
    const [a, b] = await Promise.all([0, 1].map((file) => invoke<DbcView>("dbc_file", { file })));
    setDiff({ a: a.name, b: b.name, list: diffDbc(a.messages, b.messages, a.name, b.name) });
  });
  if (files.length === 0) return null;
  return (
    <>
      <div style={row}>
        {files.map((f, i) => (
          <span key={i} style={{ display: "inline-flex", alignItems: "center" }}>
            <Button size="sm" variant={i === at ? "primary" : "ghost"} aria-pressed={i === at} onClick={() => setSel(i)}
              title={`${f.messages} messages${f.hidden ? `, ${f.hidden} of them already described by a file before it` : ""}`}>{f.name}{f.dirty ? " •" : ""}</Button>
            {leaving === i ? <Button size="sm" variant="danger" onClick={() => void unload(i)}>Discard changes</Button>
              : <Button size="sm" variant="ghost" aria-label={`Unload ${f.name}`} icon={<X size={12} strokeWidth={1.75} />} onClick={() => void unload(i)} />}
          </span>
        ))}
        <Button size="sm" icon={<Plus size={14} strokeWidth={1.75} />} onClick={onAdd}>Add file</Button>
        <Button size="sm" onClick={() => void run(async () => { setDbc(await invoke<DbcView>("dbc_new")); setSel(files.length); })}>New file</Button>
        <span style={{ flex: 1 }} />
        {files[at].dirty && <Badge tone="warn">Not saved</Badge>}
        <Button size="sm" onClick={() => onNewMessage(at)}>New message</Button>
        <Button size="sm" icon={<FileDown size={14} strokeWidth={1.75} />} onClick={() => void save(at)}>Save {files[at].name}</Button>
        {files.length > 1 && <Button size="sm" onClick={() => void compare()} title={`Compare ${files[0].name} with ${files[1].name}`}>Compare the first two</Button>}
      </div>
      {error && <Callout tone="danger">{error}</Callout>}
      <Dialog open={diff !== null} onClose={() => setDiff(null)} title={diff ? `${diff.a} and ${diff.b}` : ""} width={620} footer={<Button onClick={() => setDiff(null)}>Close</Button>}>
        {diff && (
          <div style={{ maxHeight: "60vh", overflow: "auto", display: "flex", flexDirection: "column", gap: 8, fontSize: "var(--fs-sm)" }}>
            <span style={hint}>{diff.list.length === 0 ? "Both files describe the same messages in the same way." : `${diff.list.length} messages differ. Where something changed, the first file comes before the arrow. Comments are not compared.`}</span>
            {diff.list.map((d) => <div key={`${d.ext}${d.id}`}><strong className="mono">{idText(d.id, d.ext)}</strong> {d.name}{d.changes.map((c, i) => <div key={i} style={{ paddingLeft: 12, color: "var(--text-dim)" }}>{c}</div>)}</div>)}
          </div>
        )}
      </Dialog>
    </>
  );
}
