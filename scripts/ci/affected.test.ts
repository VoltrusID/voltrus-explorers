import { describe, expect, it } from "bun:test";
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { affected, type Graph, outputs, WINDOWS_APPS } from "./affected.ts";

const crate = (name: string, dir: string, deps: string[] = [], features: string[] = []) => ({ name, dir, deps, features });
const graph: Graph = {
  crates: [
    crate("mt-protocol", "crates/mt-protocol"),
    crate("mt-modbus", "crates/mt-modbus", ["mt-protocol"]),
    crate("mt-can", "crates/mt-can"),
    crate("mt-logic", "crates/mt-logic", ["mt-can"]),
    crate("mt-store", "crates/mt-store"),
    crate("mt-stc", "crates/mt-stc"),
    crate("modbus_poll", "apps/modbus-poll/src-tauri", ["mt-modbus", "mt-store"], ["store", "keys"]),
    crate("logic_analyzer", "apps/logic-analyzer/src-tauri", ["mt-logic", "mt-store"], ["store", "license"]),
    crate("can_explorer", "apps/can-explorer/src-tauri", ["mt-can", "mt-store"], ["store", "license"]),
    crate("voltrus_plc", "apps/voltrus-plc/src-tauri", ["mt-stc"]),
    crate("vt-engine", "apps/voltrus-tools/crates/vt-engine", ["mt-modbus"]),
  ],
  packages: [
    { name: "@mactools/export", dir: "packages/mt-export", deps: [], test: true },
    { name: "@mactools/ui", dir: "packages/mt-ui", deps: ["@mactools/export"], test: false },
    { name: "@mactools/symbol-engine", dir: "packages/symbol-engine", deps: [], test: true },
    { name: "modbus-poll", dir: "apps/modbus-poll", deps: ["@mactools/ui"], test: true },
    { name: "can-explorer", dir: "apps/can-explorer", deps: ["@mactools/ui"], test: true },
    { name: "logic-analyzer", dir: "apps/logic-analyzer", deps: ["@mactools/ui"], test: true },
    { name: "voltrus-hmi", dir: "apps/voltrus-hmi", deps: ["@mactools/symbol-engine"], test: true },
  ],
};
const run = (...changed: string[]) => affected(changed, graph, false);

describe("affected", () => {
  it("builds nothing for docs, release notes and other workflows", () => {
    const a = run("docs/x.md", "changes/a.md", "apps/voltrus-tools/docs/historian.md", ".github/workflows/release.yml", "README.md");
    expect(a).toMatchObject({ all: false, crates: [], apps: [], voltrusTools: false, windows: false });
    expect(outputs(a, graph)).toMatchObject({ linux: "false", macos: "false" });
  });

  it("builds only the app a change is in", () => {
    const a = run("apps/can-explorer/src/App.tsx");
    expect(a).toMatchObject({ all: false, crates: [], apps: ["can-explorer"], voltrusTools: false, windows: true, windowsApps: ["can-explorer"] });
    // A frontend-only change: no cargo check on the Mac.
    expect(outputs(a, graph)).toMatchObject({ frontends: "can-explorer", frontend_tests: "apps/can-explorer", macos: "false" });
  });

  it("checks an app's Rust side with its features", () => {
    const o = outputs(run("apps/can-explorer/src-tauri/src/lib.rs"), graph);
    expect(o.macos_check_license).toBe("-p can_explorer --features can_explorer/license");
    expect(o.macos_check_store).toBe("-p can_explorer --features can_explorer/store");
    expect(o.linux_tests).toBe("");
  });

  it("fans a crate change out to everything that depends on it", () => {
    const a = run("crates/mt-can/src/lib.rs");
    expect(a.crates.sort()).toEqual(["can_explorer", "logic_analyzer", "mt-can", "mt-logic"]);
    expect(a.apps).toEqual(["can-explorer", "logic-analyzer"]);
    expect(outputs(a, graph).linux_tests).toBe("-p mt-can -p mt-logic");
    const p = run("crates/mt-protocol/Cargo.toml");
    expect(p).toMatchObject({ apps: ["modbus-poll"], voltrusTools: true, windows: true, windowsApps: ["modbus-poll"] });
  });

  it("builds the Windows installers of the touched Windows apps", () => {
    expect(run("apps/logic-analyzer/src/App.tsx").windowsApps).toEqual([]);
    expect(outputs(run("apps/modbus-poll/src/App.tsx"), graph).windows_apps).toBe('["modbus-poll"]');
    // The build and smoke scripts are every Windows app's.
    expect(run("scripts/smoke-windows.ps1")).toMatchObject({ windows: true, windowsApps: WINDOWS_APPS });
    expect(affected([], graph, true).windowsApps).toEqual(WINDOWS_APPS);
  });

  it("lists exactly the apps that have tauri.windows.conf.json", () => {
    const root = join(import.meta.dir, "../..");
    const apps = readdirSync(join(root, "apps")).filter((a) => existsSync(join(root, "apps", a, "src-tauri/tauri.windows.conf.json")));
    expect([...WINDOWS_APPS].sort()).toEqual(apps.sort());
  });

  it("fans a shared frontend package out to the apps using it", () => {
    const a = run("packages/mt-export/src/csv.ts");
    expect(a.apps).toEqual(["modbus-poll", "can-explorer", "logic-analyzer"]);
    expect(outputs(a, graph).frontend_tests.split(" ")).toContain("packages/mt-export");
    // A package only unbuilt apps use.
    expect(run("packages/symbol-engine/src/x.ts").apps).toEqual([]);
  });

  it("skips what CI does not build", () => {
    expect(run("crates/mt-stc/src/lib.rs", "apps/voltrus-plc/src/main.ts")).toMatchObject({ all: false, apps: [], voltrusTools: false });
  });

  it("builds everything for lockfiles, CI and unknown files", () => {
    for (const f of ["Cargo.lock", "bun.lock", ".github/workflows/ci.yml", "scripts/build-macos.sh", "somewhere/new.txt"]) {
      expect(run(f).all).toBe(true);
    }
    expect(affected([], graph, true)).toMatchObject({ all: true, voltrusTools: true, windows: true });
  });

  it("runs Voltrus Tools for its own files", () => {
    expect(run("apps/voltrus-tools/Cargo.lock").voltrusTools).toBe(true);
    expect(run("apps/voltrus-tools/crates/vt-engine/src/lib.rs")).toMatchObject({ voltrusTools: true, voltrusToolsPackaging: false, apps: [] });
    // Its packaging and screenshot scripts bring the release builds along.
    expect(run("apps/voltrus-tools/scripts/build-msix.ps1")).toMatchObject({ voltrusTools: true, voltrusToolsPackaging: true });
    expect(run("apps/voltrus-tools/packaging/windows/AppxManifest.xml").voltrusToolsPackaging).toBe(true);
    expect(run(".github/workflows/voltrus-tools.yml").voltrusToolsPackaging).toBe(true);
  });
});
