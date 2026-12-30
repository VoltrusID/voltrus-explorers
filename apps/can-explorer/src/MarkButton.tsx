import { invoke } from "@tauri-apps/api/core";
import { Button } from "@mactools/ui";
import { Flag } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import type { AddLog } from "./ui";

/** Marks this moment of the live bus ("brake on"), also from the keyboard. */
export default function MarkButton({ addLog }: { addLog: AddLog }) {
  const [text, setText] = useState("");
  const latest = useRef(text);
  latest.current = text;
  const mark = useCallback(async () => {
    const t = latest.current.trim() || "Marker";
    try {
      await invoke("marker_add", { text: t });
      addLog("info", `Marked: ${t}`);
    } catch (e) { addLog("error", String(e)); }
  }, [addLog]);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() !== "m" || !e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
      e.preventDefault();
      void mark();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [mark]);
  return (
    <span style={{ display: "inline-flex", gap: 4 }}>
      <input className="vt-input" aria-label="Marker text" placeholder="Brake on" style={{ width: 110 }} value={text} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter") void mark(); }} />
      <Button size="sm" icon={<Flag size={14} strokeWidth={1.75} />} title="Mark this moment in the recording (Ctrl+M)" onClick={() => void mark()}>Mark</Button>
    </span>
  );
}
