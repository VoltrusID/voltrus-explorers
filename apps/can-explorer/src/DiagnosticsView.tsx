import { Badge, ReportProblemButton, Segmented } from "@mactools/ui";
import { useState, type ComponentProps } from "react";
import ObdView from "./ObdView";
import UdsView from "./UdsView";
import { hint } from "./ui";

/** Both parts stay mounted, so that values keep coming in while another tab is open. */
export default function DiagnosticsView({ visible, ...props }: ComponentProps<typeof ObdView>) {
  const [part, setPart] = useState<"obd" | "uds">("obd");
  return (
    <>
      {visible && (
        <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
          <Segmented label="Diagnostics" value={part} onChange={setPart} options={[{ value: "obd", label: "OBD-II" }, { value: "uds", label: "UDS" }]} />
          <Badge tone="warn" title="Tested with simulated vehicles, not yet on many real ones">Beta</Badge>
          <span style={hint}>New, and tested with simulated vehicles so far. Something odd with yours?</span>
          <ReportProblemButton />
        </div>
      )}
      <ObdView visible={visible && part === "obd"} {...props} />
      <UdsView visible={visible && part === "uds"} {...props} />
    </>
  );
}
