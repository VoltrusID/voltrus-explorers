import type { ToolsHandoff } from "@mactools/ui";
import { VIRTUAL_PORT } from "./constants";
import { useStore } from "./store";

const PARITY: Record<string, "N" | "E" | "O"> = { none: "N", even: "E", odd: "O" };

/** The active master connection, for "Open in Voltrus Tools" (address only, never a secret). */
export function useToolsHandoff(): ToolsHandoff | null {
  const mode = useStore((s) => s.mode);
  const transport = useStore((s) => s.transport);
  const tcp = useStore((s) => s.tcpFormValues);
  const name = useStore((s) => s.activeConnProfile) ?? undefined;
  const rtuPort = useStore((s) => s.rtuPort);
  const rtuBaud = useStore((s) => s.rtuBaud);
  const rtuParity = useStore((s) => s.rtuParity);
  const rtuStopBits = useStore((s) => s.rtuStopBits);
  const rtuUnitId = useStore((s) => s.rtuUnitId);
  const platform = useStore((s) => s.platform);
  if (mode !== "master") return null;
  if (transport === "rtu" && platform !== "ios") {
    if (!rtuPort || rtuPort === VIRTUAL_PORT) return null;
    return { kind: "modbus-rtu", name, serial: rtuPort, baud: rtuBaud, parity: PARITY[rtuParity], stop: rtuStopBits, unit: rtuUnitId };
  }
  const host = String(tcp.host ?? "").trim();
  if (!host) return null;
  return { kind: "modbus-tcp", name, host, port: Number(tcp.port) || 502, unit: Number(tcp.unitId) || 1 };
}
