import {
  BUILTIN_PROFILES,
  numRegisters,
} from "../templates";
import { Button, Section, SheetSelect } from "@mactools/ui";
import { Pause, Play, Plus } from "lucide-react";
import { useStore } from "../store";
import { PRESETS, findPreset, formatScaled, type DevicePreset } from "../presets";
import { PresetNote } from "./PresetNote";

interface Props {
  applyProfile: (profile: import("../templates").DeviceProfile) => void;
  applyPresetSim: (preset: DevicePreset) => void;
  toggleSimulation: () => void;
  saveCustomTemplate: () => void;
}

export function TemplatePanel({ applyProfile, applyPresetSim, toggleSimulation, saveCustomTemplate }: Props) {
  const {
    activeProfile, simValues, simRunning, simSpeed, setSimSpeed,
    customTemplates, showCustomDialog, setShowCustomDialog,
    customName, setCustomName, customRegs, setCustomRegs,
    presetSim, presetSimRunning, setPresetSimRunning, slaveRunning,
  } = useStore();

  return (
    <>
      <Section title="Simulated device preset">
        <div style={{ fontSize: "var(--fs-xs)", color: "var(--text-muted)", lineHeight: 1.5 }}>
          Answers a real device's register map with generated values, so a master can read named, scaled values without hardware.
        </div>
        <SheetSelect
          sheetTitle="Device preset"
          aria-label="Simulate device preset"
          value={presetSim?.preset.id ?? ""}
          onChange={(id) => { const p = findPreset(id); if (p) applyPresetSim(p); }}
          options={[
            { value: "", label: "Select device preset…" },
            ...PRESETS.map((p) => ({ value: p.id, label: `${p.vendor} ${p.model}`, hint: p.confidence === "inferred" ? "inferred map" : p.category, group: p.vendor })),
          ]}
        />
        {presetSim && (
          <>
            <div role="status" data-testid="sim-banner" style={{ fontSize: "var(--fs-xs)", fontWeight: 700, letterSpacing: 0.4, textTransform: "uppercase", color: "var(--warn, #b45309)", border: "1px solid currentColor", borderRadius: 4, padding: "4px 8px" }}>
              Simulated device: {presetSim.preset.model}. Values are generated, not read from hardware.
            </div>
            {slaveRunning ? (
              <Button
                size="sm"
                variant={presetSimRunning ? "danger" : "primary"}
                onClick={() => setPresetSimRunning(!presetSimRunning)}
                icon={presetSimRunning ? <Pause size={14} strokeWidth={1.75} /> : <Play size={14} strokeWidth={1.75} />}
              >
                {presetSimRunning ? "Pause" : "Resume"}
              </Button>
            ) : (
              <div style={{ fontSize: "var(--fs-xs)", color: "var(--text-muted)" }}>Start the server to answer reads.</div>
            )}
            <PresetNote preset={presetSim.preset} />
            <div>
              <div style={{ fontSize: "var(--fs-xs)", fontWeight: 600, color: "var(--text)", marginBottom: 6, paddingBottom: 4, borderBottom: "1px solid var(--border)" }}>
                Live values ({presetSim.items.length}, simulated)
              </div>
              {presetSim.items.map((it) => (
                <div key={`${it.wire.address}-${it.wire.reg.name}`} style={{ display: "flex", justifyContent: "space-between", gap: 8, padding: "3px 0", borderBottom: "1px solid var(--border)", fontSize: "var(--fs-xs)" }}>
                  <span style={{ color: "var(--text-dim)" }} title={`${it.wire.reg.label ?? ""} (${it.wire.type} @ ${it.wire.address})`}>{it.wire.reg.name}</span>
                  <span style={{ color: "var(--text)", fontFamily: "var(--font-mono)" }}>
                    {formatScaled(it.value / (it.wire.reg.scale ?? 1), it.wire.type, { name: it.wire.reg.name, unit: it.wire.reg.unit, scale: it.wire.reg.scale })}
                  </span>
                </div>
              ))}
            </div>
          </>
        )}
      </Section>
      <Section title="Device template">
      <SheetSelect
        sheetTitle="Device template"
        value={activeProfile?.id ?? ""}
        onChange={(id) => {
          if (id === "__custom__") { setShowCustomDialog(true); return; }
          const all = [...BUILTIN_PROFILES, ...customTemplates];
          const p = all.find((t) => t.id === id);
          if (p) applyProfile(p);
        }}
        options={[
          { value: "", label: "Select device…" },
          ...BUILTIN_PROFILES.map((p) => ({ value: p.id, label: `${p.manufacturer} ${p.model}`, hint: p.description, group: "Built-in" })),
          ...customTemplates.map((p) => ({ value: p.id, label: p.model, hint: p.description, group: "Custom" })),
          { value: "__custom__", label: "New custom…" },
        ]}
      />

      {activeProfile && (
        <div style={{ fontSize: "var(--fs-xs)", color: "var(--text-muted)", lineHeight: 1.5 }}>
          {activeProfile.description}
          <br />Base address: {activeProfile.baseAddress} | {activeProfile.registers.length} params, {numRegisters(activeProfile)} u16 regs
        </div>
      )}

      {activeProfile && useStore.getState().slaveRunning && (
        <div style={{ display: "flex", gap: 4, alignItems: "center" }}>
          <Button
            onClick={toggleSimulation}
            variant={simRunning ? "danger" : "primary"}
            size="sm"
            style={{ flex: 1 }}
            icon={simRunning ? <Pause size={14} strokeWidth={1.75} /> : <Play size={14} strokeWidth={1.75} />}
          >
            {simRunning ? "Pause" : "Simulate"}
          </Button>
          <SheetSelect
            sheetTitle="Update speed"
            className="vt-select vt-select--narrow"
            style={{ width: 70 }}
            value={simSpeed}
            onChange={setSimSpeed}
            options={[{ value: 500, label: "0.5s" }, { value: 1000, label: "1s" }, { value: 2000, label: "2s" }, { value: 5000, label: "5s" }]}
          />
        </div>
      )}

      {activeProfile && simValues.length > 0 && (
        <div style={{ marginTop: 4 }}>
          <div style={{ fontSize: "var(--fs-xs)", fontWeight: 600, color: "var(--text)", marginBottom: 6, paddingBottom: 4, borderBottom: "1px solid var(--border)" }}>
            Live values
          </div>
          {activeProfile.registers.map((r, i) => (
            <div key={i} style={{ display: "flex", justifyContent: "space-between", padding: "3px 0", borderBottom: "1px solid var(--border)", fontSize: "var(--fs-xs)" }}>
              <span style={{ color: "var(--text-dim)" }}>{r.name}</span>
              <span style={{ color: "var(--text)", fontFamily: "var(--font-mono)" }}>
                {r.isCounter
                  ? simValues[i].toLocaleString(undefined, { maximumFractionDigits: 3 })
                  : simValues[i].toFixed(r.drift < 0.01 ? 3 : r.drift < 0.1 ? 2 : 1)}
                {r.unit ? ` ${r.unit}` : ""}
              </span>
            </div>
          ))}
        </div>
      )}
      </Section>
    </>
  );
}
