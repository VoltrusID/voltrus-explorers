import { EmptyState, ProBadge, Segmented } from "@mactools/ui";
import { useState, type ComponentProps } from "react";
import FuzzView from "./FuzzView";
import RulesView from "./RulesView";
import ScriptView from "./ScriptView";
import TransmitView from "./TransmitView";
import type { RequirePro } from "./ui";

export interface SendProps { visible: boolean; connected: boolean; canSend: boolean; requirePro: RequirePro }

type Part = "frames" | "rules" | "fuzz" | "scripts";

/** Rules, fuzzing and scripts stay mounted: they keep running while another tab is open. */
export default function SendTools({ visible, connected, transmit }: { visible: boolean; connected: boolean; transmit: ComponentProps<typeof TransmitView> }) {
  const [part, setPart] = useState<Part>("frames");
  const shared = { connected, canSend: transmit.canSend, requirePro: transmit.requirePro };
  return (
    <>
      {visible && (
        <div>
          <Segmented label="Send" value={part} onChange={setPart} options={[
            { value: "frames", label: "Frames" }, { value: "rules", label: <>Rules <ProBadge /></> }, { value: "fuzz", label: <>Fuzzing <ProBadge /></> }, { value: "scripts", label: <>Scripts <ProBadge /></> },
          ]} />
        </div>
      )}
      {visible && part === "frames" && (connected ? <TransmitView {...transmit} /> : <EmptyState title="Not connected" description="Connect to a bus to send frames." />)}
      <RulesView visible={visible && part === "rules"} {...shared} />
      <FuzzView visible={visible && part === "fuzz"} {...shared} />
      <ScriptView visible={visible && part === "scripts"} {...shared} />
    </>
  );
}
