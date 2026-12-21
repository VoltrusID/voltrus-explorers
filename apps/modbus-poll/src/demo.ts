// Store screenshot scenarios (`--demo <scenario>`, see src-tauri/src/system.rs): a simulated power meter on loopback
// and the master polling it, so every screenshot shows live values without hardware. Only builds that sell nothing in
// the app answer `demo_scenario` (the Microsoft Store build and source builds); elsewhere this does nothing.
import { useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { useStore } from "./store";
import { PM5560, initialValues, numRegisters, templateBlocks, type DeviceProfile } from "./templates";
import type { ReadBlock } from "./types";

export type DemoScenario = "polling" | "trend" | "traffic" | "slave";

/** Port of the demo slave: not 502, which needs no privileges on Windows but may be taken. */
export const DEMO_PORT = 1502;
/** Store screenshots are at least 1366 x 768; this leaves room for the window frame on a 1920 x 1080 desktop. */
export const DEMO_SIZE = { width: 1440, height: 900 };
/** Values plotted in the trend scenario: one scale, so all three lines move visibly. */
const TREND_VALUES = ["Voltage_L1N", "Voltage_L2N", "Voltage_L3N"];

/** The template's read blocks, each value named and given its unit as the template defines it. */
export function demoBlocks(profile: DeviceProfile): ReadBlock[] {
  let next = 0;
  return templateBlocks(profile).map((block) => {
    const regs = profile.registers.slice(next, next + block.quantity);
    next += block.quantity;
    return { ...block, meta: regs.map((r) => (r.unit ? { name: r.name, unit: r.unit } : { name: r.name })) };
  });
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** Starts the simulated meter: the slave on 127.0.0.1 with the template loaded and its values drifting. */
async function startSlave(profile: DeviceProfile) {
  const s = useStore.getState();
  const registerCount = profile.baseAddress + numRegisters(profile);
  s.setSlavePort(DEMO_PORT);
  s.setSlaveUnitId(1);
  s.setSlaveRegCount(registerCount);
  s.setActiveProfile(profile);
  s.setSimValues(initialValues(profile));
  await invoke("slave_start", { config: { port: DEMO_PORT, unit_id: 1, register_count: registerCount, bind_addr: "127.0.0.1" } });
  s.setSlaveRunning(true);
  s.addLog("info", `Slave TCP server (unit 1) started on port ${DEMO_PORT} (${registerCount} registers)`);
  await invoke("sim_load_profile", { profile });
  await invoke("sim_start", { profile, intervalMs: s.simSpeed });
  s.setSimRunning(true);
  s.addLog("info", `Simulating ${profile.manufacturer} ${profile.model}`);
}

/**
 * Runs the scenario once the app is up. `connect` is the master's TCP connect handler; `rowNames` the names of the
 * table rows, for the trend.
 */
export function useDemo(connect: (values: Record<string, string | number>) => Promise<void>, rowNames: () => string[]) {
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    (async () => {
      const scenario = await invoke<DemoScenario | null>("demo_scenario").catch(() => null);
      if (!scenario) return;
      await sleep(500); // after the window init has sized the window
      const win = getCurrentWindow();
      await win.setSize(new LogicalSize(DEMO_SIZE.width, DEMO_SIZE.height));
      await win.center();

      const s = useStore.getState();
      s.setTheme("dark");
      // The slave view refreshes its register table only when the server starts in slave mode.
      s.setMode(scenario === "slave" ? "slave" : "master");
      await startSlave(PM5560);
      if (scenario === "slave") return;
      s.setBlocks(demoBlocks(PM5560));
      const values = { host: "127.0.0.1", port: DEMO_PORT, unitId: 1, pollInterval: 500 };
      s.setTcpFormValues(values);
      s.setFormKey(useStore.getState().formKey + 1);
      await connect(values);
      if (scenario === "traffic") useStore.getState().setBottomTab("traffic");
      if (scenario === "trend") {
        await sleep(1500);
        const names = rowNames().filter((n) => TREND_VALUES.includes(n));
        const colors = ["#3b82f6", "#ef4444", "#22c55e"];
        useStore.getState().setTrendSeries(new Map(names.map((name, i) => [name, { name, color: colors[i % colors.length], points: [] }])));
        useStore.getState().setBottomTab("trend");
      }
    })().catch((e) => useStore.getState().addLog("error", `Demo failed: ${String(e)}`));
  }, [connect, rowNames]);
}
