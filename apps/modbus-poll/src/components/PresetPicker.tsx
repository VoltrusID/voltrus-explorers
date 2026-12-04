import { useState } from "react";
import { Button, Dialog, SheetSelect, useProStatus } from "@mactools/ui";
import { FREE_VALUES } from "../constants";
import { PRESETS, findPreset, presetToBlocks, type DevicePreset } from "../presets";
import { PresetNote } from "./PresetNote";
import { useStore } from "../store";

const OPTIONS = PRESETS.map((p) => ({
  value: p.id,
  label: `${p.vendor} ${p.model}`,
  hint: p.confidence === "inferred" ? `${p.category}, inferred map` : p.category,
  group: p.vendor,
}));

/** Master side: pick a vendor and model, get its registers as named, scaled read blocks. */
export function PresetPicker() {
  const { blocks, setBlocks, setEditingBlock, setEndianness, addLog } = useStore();
  const { pro, requirePro } = useProStatus();
  const [pending, setPending] = useState<DevicePreset | null>(null);
  const [keyOnly, setKeyOnly] = useState(true);
  const [confirmReplace, setConfirmReplace] = useState(false);

  const close = () => { setPending(null); setConfirmReplace(false); };

  const apply = (preset: DevicePreset, mode: "replace" | "append") => {
    const load = presetToBlocks(preset, { featuredOnly: keyOnly });
    const next = mode === "replace" ? load.blocks : [...blocks, ...load.blocks];
    const values = next.reduce((n, b) => n + b.quantity, 0);
    close();
    if (!pro && values > FREE_VALUES && !requirePro(`More than ${FREE_VALUES} polled values`, "values")) return;
    setEditingBlock(null);
    setBlocks(next);
    if (load.endianness) setEndianness(load.endianness);
    addLog("info", `${mode === "replace" ? "Loaded" : "Added"} ${preset.vendor} ${preset.model} preset: ${load.blocks.reduce((n, b) => n + b.quantity, 0)} registers in ${load.blocks.length} blocks${load.endianness ? `, ${load.endianness === "big" ? "AB CD" : "CD AB"} word order` : ""}${load.skipped.length ? `, ${load.skipped.length} skipped (not pollable)` : ""}`);
    if (preset.confidence === "inferred") addLog("info", `${preset.model}: ${preset.confidenceNote}`);
  };

  const pick = (id: string) => {
    const preset = findPreset(id);
    if (!preset) return;
    setKeyOnly(true);
    setPending(preset);
  };

  const shown = [...new Set(blocks.map((b) => b.preset).filter((id): id is string => !!id))].map(findPreset).filter((p): p is DevicePreset => !!p);
  const counts = pending && {
    key: presetToBlocks(pending, { featuredOnly: true }).blocks.reduce((n, b) => n + b.quantity, 0),
    all: presetToBlocks(pending).blocks.reduce((n, b) => n + b.quantity, 0),
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8, marginBottom: 8 }}>
      <SheetSelect
        sheetTitle="Device preset"
        aria-label="Load device preset"
        style={{ width: "100%" }}
        value=""
        placeholder="Device preset (vendor, model)…"
        options={OPTIONS}
        onChange={pick}
      />
      <Dialog
        open={pending !== null}
        onClose={close}
        title={pending ? `${pending.vendor} ${pending.model}` : ""}
        footer={pending && (confirmReplace ? (
          <>
            <Button variant="ghost" onClick={() => setConfirmReplace(false)}>Back</Button>
            <Button variant="danger" onClick={() => apply(pending, "replace")}>Replace {blocks.length} block{blocks.length === 1 ? "" : "s"}</Button>
          </>
        ) : (
          <>
            <Button variant="ghost" onClick={close}>Cancel</Button>
            {blocks.length > 0 && <Button onClick={() => setConfirmReplace(true)}>Replace</Button>}
            <Button variant="primary" onClick={() => apply(pending, blocks.length === 0 ? "replace" : "append")}>{blocks.length === 0 ? "Load" : "Append"}</Button>
          </>
        ))}
      >
        {pending && counts && (confirmReplace ? (
          `This removes your ${blocks.length} read block${blocks.length === 1 ? "" : "s"} and polls only the ${pending.model} preset. Continue?`
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <PresetNote preset={pending} />
            <label style={{ display: "flex", gap: 8, alignItems: "center", fontSize: "var(--fs-sm)" }}>
              <input type="checkbox" checked={keyOnly} onChange={(e) => setKeyOnly(e.target.checked)} />
              Key values only ({counts.key} of {counts.all} registers)
            </label>
          </div>
        ))}
      </Dialog>
      {shown.map((p) => <PresetNote key={p.id} preset={p} />)}
    </div>
  );
}
