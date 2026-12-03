import { useState } from "react";
import { Callout } from "@mactools/ui";
import type { DevicePreset } from "../presets";

const small = { fontSize: "var(--fs-xs)", lineHeight: 1.5 } as const;

/**
 * Where a device preset's register map comes from and how far to trust it. An inferred map (DSE7320 MKII) is shown as a
 * warning and never as a verified table.
 */
export function PresetNote({ preset, skipped = 0 }: { preset: DevicePreset; skipped?: number }) {
  const [open, setOpen] = useState(false);
  const inferred = preset.confidence === "inferred";
  return (
    <Callout tone={inferred ? "warn" : "info"}>
      <div style={small}>
        <strong>{preset.vendor} {preset.model}: {inferred ? "inferred register map" : "map from vendor document"}</strong>
        <br />{preset.confidenceNote}
        <br />Source: {preset.source.url ? <a href={preset.source.url} target="_blank" rel="noreferrer">{preset.source.title}</a> : preset.source.title}
        {preset.source.fetched ? ` (read ${preset.source.fetched})` : ""}.
        {skipped > 0 && <><br />{skipped} register{skipped === 1 ? "" : "s"} (text, 64-bit or other types) can not be polled and are left out.</>}
        {" "}
        <button type="button" className="vt-btn vt-btn--sm vt-btn--ghost" onClick={() => setOpen(!open)}>{open ? "Less" : "Details"}</button>
        {open && (
          <>
            <br />{preset.summary}
            {preset.addressing.note && <><br /><em>Addressing:</em> {preset.addressing.note}</>}
            {preset.wordOrderNote && <><br /><em>Word order:</em> {preset.wordOrderNote}</>}
            {preset.defaults && <><br /><em>Defaults:</em> {preset.defaults}</>}
          </>
        )}
      </div>
    </Callout>
  );
}
