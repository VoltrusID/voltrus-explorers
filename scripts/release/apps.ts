// The apps that ship to customers, and where each one's release is recorded:
// its version file, its download worker and its row in the Voltrus console
// (app_releases, shown on console.voltrus.id/app/whats-new and the Licenses page).

export type Source = "dl" | "github" | "appstore";

export interface App {
  /** Folder under apps/. */
  dir: string;
  product: string;
  /** voltrus-console apps.slug. */
  consoleSlug: string;
  /** Download worker base; the console's download links fall back to <dl>/latest. */
  dl: string;
  /** Where `console.ts publish` reads the files and date by default. */
  source: Source;
  /** GitHub release tag for source "github"; {v} is the version. */
  tag?: string;
}

const dl = (name: string) => `https://dl-${name}.voltrus.id`;

export const APPS: Record<string, App> = {
  "bacnet-explorer": { dir: "bacnet-explorer", product: "BACnet Explorer", consoleSlug: "bacnet-explorer", dl: dl("bacnet-explorer"), source: "appstore" },
  "ble-inspector": { dir: "ble-inspector", product: "BLE Inspector", consoleSlug: "ble-inspector", dl: dl("ble-inspector"), source: "dl" },
  "can-explorer": { dir: "can-explorer", product: "CAN Explorer", consoleSlug: "can-explorer", dl: dl("can-explorer"), source: "dl" },
  "cnc-explorer": { dir: "cnc-explorer", product: "CNC Explorer", consoleSlug: "cnc-explorer", dl: dl("cnc-explorer"), source: "dl" },
  "dnp3-explorer": { dir: "dnp3-explorer", product: "DNP3 Explorer", consoleSlug: "dnp3-explorer", dl: dl("dnp3-explorer"), source: "appstore" },
  // New in 2027: download worker and console product not set up yet; the owner decides App Store vs direct.
  "iec104-explorer": { dir: "iec104-explorer", product: "IEC 104 Explorer", consoleSlug: "iec104-explorer", dl: dl("iec104-explorer"), source: "dl" },
  "enip-explorer": { dir: "enip-explorer", product: "EtherNet/IP Explorer", consoleSlug: "enip-explorer", dl: dl("enip-explorer"), source: "appstore" },
  "ethercat-explorer": { dir: "ethercat-explorer", product: "EtherCAT Explorer", consoleSlug: "ethercat-explorer", dl: dl("ethercat-explorer"), source: "dl" },
  "logic-analyzer": { dir: "logic-analyzer", product: "Voltrus Logic Analyzer", consoleSlug: "logic-analyzer", dl: dl("logic-analyzer"), source: "dl" },
  "mc-fins-explorer": { dir: "mc-fins-explorer", product: "MC & FINS Explorer", consoleSlug: "mc-fins-explorer", dl: dl("mc-fins-explorer"), source: "dl" },
  "modbus-poll": { dir: "modbus-poll", product: "Modbus Poll", consoleSlug: "modbus-poll", dl: dl("modbus-poll"), source: "github", tag: "modbus-poll-v{v}" },
  "mqtt-explorer": { dir: "mqtt-explorer", product: "MQTT Explorer", consoleSlug: "mqtt-explorer", dl: dl("mqtt-explorer"), source: "dl" },
  "nats-explorer": { dir: "nats-explorer", product: "NATS Explorer", consoleSlug: "nats-explorer", dl: dl("nats-explorer"), source: "dl" },
  "opcua-explorer": { dir: "opcua-explorer", product: "OPC UA Explorer", consoleSlug: "opcua-explorer", dl: dl("opcua-explorer"), source: "dl" },
  "s7-explorer": { dir: "s7-explorer", product: "S7 Explorer", consoleSlug: "s7-explorer", dl: dl("s7-explorer"), source: "dl" },
  "secsgem-explorer": { dir: "secsgem-explorer", product: "SECS/GEM Explorer", consoleSlug: "secsgem-explorer", dl: dl("secsgem-explorer"), source: "dl" },
  "serial-monitor": { dir: "serial-monitor", product: "Serial Monitor", consoleSlug: "serial-terminal", dl: dl("serial-monitor"), source: "dl" },
  "voltrus-hmi": { dir: "voltrus-hmi", product: "Voltrus HMI", consoleSlug: "hmi", dl: dl("voltrus-hmi"), source: "dl" },
  "voltrus-plc": { dir: "voltrus-plc", product: "Voltrus PLC", consoleSlug: "plc", dl: dl("voltrus-plc"), source: "dl" },
  "voltrus-tools": { dir: "voltrus-tools", product: "Voltrus Tools", consoleSlug: "voltrus-tools", dl: dl("voltrus-tools"), source: "dl" },
};

/**
 * Release targets that are not an app of their own: the same notes, another
 * console product. `console.ts publish modbus-poll-windows <v>` records the
 * Windows GitHub release with Modbus Poll's notes.
 */
export const TARGETS: Record<string, App & { notesApp: string }> = {
  "modbus-poll-windows": {
    ...APPS["modbus-poll"]!,
    product: "Modbus Poll for Windows",
    consoleSlug: "modbus-poll-windows",
    tag: "modbus-poll-windows-v{v}",
    notesApp: "modbus-poll",
  },
};

export const APP_NAMES = Object.keys(APPS);

/** The file that holds an app's version, relative to the repo root. */
export function versionFile(app: string): string {
  const a = APPS[app];
  if (!a) throw new Error(`unknown app ${app}`);
  return a.dir === "voltrus-tools"
    ? "apps/voltrus-tools/Cargo.toml"
    : `apps/${a.dir}/src-tauri/tauri.conf.json`;
}

/** Reads the version out of a version file's text (tauri.conf.json or Cargo.toml). */
export function readVersion(path: string, text: string): string | null {
  if (path.endsWith(".json")) {
    try {
      const v = (JSON.parse(text) as { version?: unknown }).version;
      return typeof v === "string" ? v : null;
    } catch {
      return null;
    }
  }
  const m = /^\[(?:workspace\.)?package\]\n(?:(?!\[)[^\n]*\n)*?version\s*=\s*"([^"]+)"/m.exec(text);
  return m ? m[1]! : null;
}

/** The app an apps/<dir>/… path belongs to, or null. */
export function appOfPath(path: string): string | null {
  const m = /^apps\/([^/]+)\//.exec(path);
  if (!m) return null;
  return APP_NAMES.find((a) => APPS[a]!.dir === m[1]) ?? null;
}
