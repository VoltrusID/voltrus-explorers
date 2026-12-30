import { Segmented } from "@mactools/ui";
import { useState, type ComponentProps } from "react";
import ObdView from "./ObdView";
import UdsView from "./UdsView";

/** Both parts stay mounted, so that values keep coming in while another tab is open. */
export default function DiagnosticsView({ visible, ...props }: ComponentProps<typeof ObdView>) {
  const [part, setPart] = useState<"obd" | "uds">("obd");
  return (
    <>
      {visible && (
        <div>
          <Segmented label="Diagnostics" value={part} onChange={setPart} options={[{ value: "obd", label: "OBD-II" }, { value: "uds", label: "UDS" }]} />
        </div>
      )}
      <ObdView visible={visible && part === "obd"} {...props} />
      <UdsView visible={visible && part === "uds"} {...props} />
    </>
  );
}
