// Which parts of the repository a change touches, so CI builds only those (.github/workflows/ci.yml).
//
//   bun scripts/ci/affected.ts <base> [--all]   # base: a commit; --all: everything is affected (main, full-ci)
//
// Crate dependencies come from `cargo metadata` of both Cargo workspaces (the root one and
// apps/voltrus-tools), frontend ones from the bun workspace's package.json files: a change to a
// crate or package affects everything that depends on it, directly or not. Files that no build
// reads (docs, Markdown, release notes, marketing) affect nothing; files this script does not
// know about affect everything.
//
// Writes key=value lines to $GITHUB_OUTPUT (stdout without it) and a summary to $GITHUB_STEP_SUMMARY.
import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

/** The Tauri apps CI builds (frontend, macOS bundle). */
export const BUNDLE_APPS = [
  "bacnet-explorer",
  "modbus-poll",
  "dnp3-explorer",
  "iec104-explorer",
  "s7-explorer",
  "ble-inspector",
  "enip-explorer",
  "serial-monitor",
  "nats-explorer",
  "mqtt-explorer",
  "opcua-explorer",
  "cnc-explorer",
  "secsgem-explorer",
  "can-explorer",
  "logic-analyzer",
  "mc-fins-explorer",
  "ethercat-explorer",
];

/** Crates whose tests run on Linux, and on macOS (the second list skips crates that need Linux-only hardware stacks, and mt-grpc, which needs protoc). */
export const LINUX_TESTS = [
  "mt-protocol", "mt-modbus", "mt-bacnet", "mt-dnp3", "mt-iec104", "mt-s7", "mt-ble", "mt-enip", "mt-serial", "mt-nats",
  "mt-mqtt", "mt-opcua", "mt-mtconnect", "focas-proto", "mt-secsgem", "mt-can", "mt-logic", "mt-melsec", "mt-fins",
  "mt-ethercat", "mt-store", "mt-update", "mt-connect-core", "mt-connect", "oee-edge", "mt-historian", "mt-cfx",
  "mt-plc-types", "mt-plc-runtime", "mt-grpc",
];
export const MACOS_TESTS = LINUX_TESTS.filter((c) => !["mt-ble", "oee-edge", "mt-grpc"].includes(c));
/** Crates the Windows builds link, tested on Windows (ci.yml test-windows). */
export const WINDOWS_TESTS = ["mt-protocol", "mt-modbus", "mt-store", "mt-connect-core", "mt-connect", "modbus_poll", "mt-mqtt", "mt-opcua", "mt-s7", "mt-serial", "mt-can"];
/**
 * Apps with a Windows build (apps/<app>/src-tauri/tauri.windows.conf.json): CI builds and smoke-tests their
 * installers when they are touched (affected.test.ts checks this list against the files).
 */
export const WINDOWS_APPS = ["modbus-poll", "mqtt-explorer", "opcua-explorer", "s7-explorer", "serial-monitor", "can-explorer"];

/** Changes no build reads. */
const IGNORED = [
  /\.md$/i,
  /^docs\//,
  /^changes\//,
  /^marketing\//,
  /^firmware\//,
  /^LICENSE$/,
  /^\.gitignore$/,
  /^\.github\/(?!workflows\/(ci|voltrus-tools)\.yml$)/,
  /^apps\/[^/]+\/docs\//,
  // Release tooling: the release-notes job checks it on every change.
  /^scripts\/release\//,
  /^scripts\/(publish-direct|publish-plc|ci-keychain|sync-focas-proto)\.sh$/,
  /^scripts\/asc-profile\.py$/,
];

/** Changes that affect everything: lockfiles, workspace manifests, toolchain, CI itself. */
const GLOBAL = [
  /^Cargo\.(toml|lock)$/,
  /^bun\.lock$/,
  /^package\.json$/,
  /^\.cargo\//,
  /^vendor\//,
  /^rust-toolchain/,
  /^\.github\/workflows\/ci\.yml$/,
  /^scripts\/ci\//,
  /^scripts\/build-macos\.sh$/,
];

/** Workspaces CI does not build at all (their own release workflows do). */
const UNBUILT_APPS = ["voltrus-plc", "voltrus-hmi", "voltrus-plc-cloud", "voltrus-plc-vscode", "oee-edge"];

export interface Crate {
  name: string;
  /** Directory of its Cargo.toml, relative to the repository root. */
  dir: string;
  /** Names of the workspace crates it depends on by path. */
  deps: string[];
  features: string[];
}

export interface Package {
  name: string;
  dir: string;
  deps: string[];
  test: boolean;
}

export interface Graph {
  crates: Crate[];
  packages: Package[];
}

export interface Affected {
  all: boolean;
  reasons: string[];
  crates: string[];
  apps: string[];
  voltrusTools: boolean;
  /** Voltrus Tools' packaging or screenshot scripts changed: its release builds, bundles and screenshots run too. */
  voltrusToolsPackaging: boolean;
  /** Some Windows build is touched (`windowsApps` is not empty). */
  windows: boolean;
  /** The apps of WINDOWS_APPS whose installers CI builds and smoke-tests. */
  windowsApps: string[];
  packages: string[];
}

/** Everything that depends on `start`, `start` included. */
function closure<T extends { name: string; deps: string[] }>(nodes: T[], start: Iterable<string>): Set<string> {
  const users = new Map<string, string[]>();
  for (const n of nodes) for (const d of n.deps) users.set(d, [...(users.get(d) ?? []), n.name]);
  const seen = new Set<string>();
  const queue = [...start];
  while (queue.length) {
    const n = queue.pop()!;
    if (seen.has(n)) continue;
    seen.add(n);
    queue.push(...(users.get(n) ?? []));
  }
  return seen;
}

const under = (path: string, dir: string) => dir === "" || path === dir || path.startsWith(`${dir}/`);

/** The innermost of `nodes` whose directory contains `path`. */
function owner<T extends { dir: string }>(nodes: T[], path: string): T | undefined {
  let best: T | undefined;
  for (const n of nodes) if (under(path, n.dir) && (!best || n.dir.length > best.dir.length)) best = n;
  return best;
}

export function affected(changed: string[], graph: Graph, all: boolean): Affected {
  const reasons: string[] = [];
  const crateSeeds = new Set<string>();
  const packageSeeds = new Set<string>();
  const apps = new Set<string>();
  let voltrusTools = false;
  let voltrusToolsPackaging = false;
  let windows = false;

  for (const path of changed) {
    if (IGNORED.some((r) => r.test(path))) continue;
    if (/^apps\/voltrus-tools\/(scripts|packaging)\/|^\.github\/workflows\/voltrus-tools\.yml$/.test(path)) {
      voltrusToolsPackaging = true;
    }
    if (GLOBAL.some((r) => r.test(path))) {
      all = true;
      reasons.push(path);
      continue;
    }
    if (/^scripts\/(build|smoke|sign)-windows\.ps1$/.test(path)) {
      windows = true;
      continue;
    }
    const crate = owner(graph.crates, path);
    if (crate) {
      crateSeeds.add(crate.name);
      // Non-crate files of an app (its frontend, Tauri config next to src-tauri) are handled below too.
    }
    const pkg = owner(graph.packages, path);
    if (pkg) packageSeeds.add(pkg.name);
    const app = path.match(/^apps\/([^/]+)\//)?.[1];
    if (app && BUNDLE_APPS.includes(app)) apps.add(app);
    else if (app === "voltrus-tools") voltrusTools = true;
    else if (!crate && !pkg && !(app && UNBUILT_APPS.includes(app))) {
      // Not a crate, a package or an app this script knows: build everything rather than miss it.
      all = true;
      reasons.push(path);
    }
  }

  const crates = closure(graph.crates, crateSeeds);
  for (const c of graph.crates) {
    if (!crates.has(c.name)) continue;
    const app = c.dir.match(/^apps\/([^/]+)\//)?.[1];
    if (app && BUNDLE_APPS.includes(app)) apps.add(app);
    if (app === "voltrus-tools") voltrusTools = true;
  }
  const packages = closure(graph.packages, packageSeeds);
  for (const p of graph.packages) {
    const app = p.dir.match(/^apps\/([^/]+)$/)?.[1];
    if (packages.has(p.name) && app && BUNDLE_APPS.includes(app)) apps.add(app);
  }
  const windowsApps = WINDOWS_APPS.filter((a) => windows || apps.has(a));

  if (all) {
    return {
      all,
      reasons,
      crates: graph.crates.map((c) => c.name),
      apps: [...BUNDLE_APPS],
      voltrusTools: true,
      voltrusToolsPackaging,
      windows: true,
      windowsApps: [...WINDOWS_APPS],
      packages: graph.packages.map((p) => p.name),
    };
  }
  const rootCrates = graph.crates.filter((c) => crates.has(c.name) && !c.dir.startsWith("apps/voltrus-tools/"));
  return {
    all,
    reasons,
    crates: rootCrates.map((c) => c.name),
    apps: BUNDLE_APPS.filter((a) => apps.has(a)),
    voltrusTools,
    voltrusToolsPackaging,
    windows: windowsApps.length > 0,
    windowsApps,
    packages: graph.packages.filter((p) => packages.has(p.name)).map((p) => p.name),
  };
}

const crateOf = (app: string) => app.replaceAll("-", "_");

/** The values the workflow's jobs read. */
export function outputs(a: Affected, graph: Graph): Record<string, string> {
  const has = (c: string) => a.crates.includes(c);
  const pick = (list: string[]) => list.filter(has).map((c) => `-p ${c}`).join(" ");
  // Apps whose Rust side changed (a frontend-only change needs no cargo check).
  const withFeature = (feature: string) =>
    a.apps.filter((app) => has(crateOf(app)) && graph.crates.find((c) => c.name === crateOf(app))?.features.includes(feature));
  const check = (feature: string) => {
    const apps = withFeature(feature);
    return apps.length
      ? `${apps.map((x) => `-p ${crateOf(x)}`).join(" ")} --features ${apps.map((x) => `${crateOf(x)}/${feature}`).join(",")}`
      : "";
  };
  // Shared packages the built apps use, directly or not (not the ones only unbuilt apps use).
  const used = new Set<string>();
  const queue = graph.packages.filter((p) => BUNDLE_APPS.includes(p.dir.slice("apps/".length))).flatMap((p) => p.deps);
  while (queue.length) {
    const n = queue.pop()!;
    if (used.has(n)) continue;
    used.add(n);
    queue.push(...(graph.packages.find((p) => p.name === n)?.deps ?? []));
  }
  const frontendTests = graph.packages
    .filter((p) => p.test && a.packages.includes(p.name))
    .filter((p) => (p.dir.startsWith("packages/") ? used.has(p.name) : a.apps.includes(p.dir.slice("apps/".length))))
    .map((p) => p.dir);
  const linuxTests = pick(LINUX_TESTS);
  const macosTests = pick(MACOS_TESTS);
  const checkLicense = check("license");
  const checkStore = check("store");
  return {
    all: String(a.all),
    apps: JSON.stringify(a.apps),
    frontends: a.apps.join(" "),
    frontend_tests: frontendTests.join(" "),
    linux_tests: linuxTests,
    macos_tests: macosTests,
    macos_check_license: checkLicense,
    macos_check_store: checkStore,
    mt_store: String(has("mt-store")),
    oee_edge: String(has("oee-edge")),
    windows: String(a.windows),
    windows_apps: JSON.stringify(a.windowsApps),
    voltrus_tools: String(a.voltrusTools),
    voltrus_tools_packaging: String(a.voltrusToolsPackaging),
    linux: String(!!linuxTests || a.apps.length > 0 || frontendTests.length > 0),
    macos: String(!!(macosTests || checkLicense || checkStore)),
  };
}

function cargoCrates(root: string, manifestDir: string): Crate[] {
  const json = execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: join(root, manifestDir),
    encoding: "utf8",
    maxBuffer: 64 << 20,
    // The installed stable toolchain reads manifests as well as a pinned one, without installing it.
    env: { ...process.env, RUSTUP_TOOLCHAIN: process.env.RUSTUP_TOOLCHAIN ?? "stable" },
  });
  const meta = JSON.parse(json) as {
    packages: { name: string; manifest_path: string; dependencies: { name: string; path?: string }[]; features: Record<string, string[]> }[];
  };
  return meta.packages.map((p) => ({
    name: p.name,
    dir: relative(root, dirname(p.manifest_path)),
    deps: p.dependencies.filter((d) => d.path).map((d) => d.name),
    features: Object.keys(p.features),
  }));
}

function bunPackages(root: string): Package[] {
  const dirs = ["packages", "apps"].flatMap((top) =>
    readdirSync(join(root, top))
      .map((d) => `${top}/${d}`)
      .filter((d) => existsSync(join(root, d, "package.json"))),
  );
  return dirs.map((dir) => {
    const pkg = JSON.parse(readFileSync(join(root, dir, "package.json"), "utf8"));
    const deps = { ...pkg.dependencies, ...pkg.devDependencies } as Record<string, string>;
    return {
      name: pkg.name ?? dir,
      dir,
      deps: Object.entries(deps)
        .filter(([, v]) => v.startsWith("workspace:"))
        .map(([k]) => k),
      test: !!pkg.scripts?.test,
    };
  });
}

export function loadGraph(root: string): Graph {
  const crates = new Map<string, Crate>();
  for (const ws of [".", "apps/voltrus-tools"]) for (const c of cargoCrates(root, ws)) crates.set(c.dir, c);
  return { crates: [...crates.values()], packages: bunPackages(root) };
}

if (import.meta.main) {
  const root = resolve(import.meta.dirname, "../..");
  const [base, flag] = process.argv.slice(2);
  const all = flag === "--all" || !base;
  const changed = base
    ? execFileSync("git", ["diff", "--name-only", "--no-renames", base, "HEAD"], { cwd: root, encoding: "utf8" })
        .split("\n")
        .filter(Boolean)
    : [];
  const graph = loadGraph(root);
  const a = affected(changed, graph, all);
  const out = outputs(a, graph);
  const lines = Object.entries(out).map(([k, v]) => `${k}=${v}`);
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `${lines.join("\n")}\n`);
  else console.log(lines.join("\n"));
  const summary = [
    `### What this change builds`,
    a.all ? `Everything${a.reasons.length ? ` (${a.reasons.slice(0, 5).map((r) => `\`${r}\``).join(", ")})` : ""}.` : "",
    `- Changed files: ${changed.length}`,
    `- Crates: ${a.all ? "all" : a.crates.join(", ") || "none"}`,
    `- Apps: ${a.apps.join(", ") || "none"}`,
    `- Voltrus Tools: ${a.voltrusTools ? "yes" : "no"}; Windows: ${a.windowsApps.join(", ") || "none"}`,
  ].filter(Boolean);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary.join("\n")}\n`);
  console.error(summary.join("\n"));
}
