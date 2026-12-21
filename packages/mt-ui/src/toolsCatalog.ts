/**
 * "Only in Voltrus Tools": what each Explorer shows about Voltrus Tools, the all-protocol app, and the
 * "Open in Voltrus Tools" link. Pure data and functions (no Tauri, no React) so they can be tested; the components are
 * in `ToolsUpsell.tsx` and the rules in `docs/tools-upsell.md`.
 *
 * Every capability here was checked against apps/voltrus-tools (release notes in changes/released/voltrus-tools/).
 * `status: "next"` is merged but not released yet; `status: "coming"` is planned. Neither may be described as
 * available.
 */

/** The Explorer, by its folder under apps/ (also its bundle id's last label and its UTM source). */
export type ExplorerApp =
  | "modbus-poll"
  | "bacnet-explorer"
  | "mqtt-explorer"
  | "s7-explorer"
  | "opcua-explorer"
  | "dnp3-explorer"
  | "enip-explorer"
  | "serial-monitor"
  | "nats-explorer"
  | "ble-inspector"
  | "can-explorer"
  | "cnc-explorer"
  | "secsgem-explorer"
  | "mc-fins-explorer"
  | "ethercat-explorer"
  | "logic-analyzer";

/** Mirrors mt-store `tools::Channel`. */
export type Channel = "app_store" | "ms_store" | "direct" | "source";

/** Mirrors mt-store `tools::ToolsInfo`. */
export interface ToolsInfo {
  channel: Channel;
  os: "macos" | "ios" | "windows" | "linux";
  /** "Open in Voltrus Tools" is offered (Voltrus Tools runs on this system). */
  handoff: boolean;
}

/** Mirrors mt-store `tools::OpenOutcome`. */
export type OpenOutcome = "opened" | "missing" | "unknown";

export type Visual = "panes" | "pair" | "historian" | "sync" | "serial" | "can" | "terminal" | "checklist";

export type Status = "available" | "next" | "coming";

export interface Capability {
  id: string;
  title: string;
  body: string;
  visual: Visual;
  status: Status;
  /** Plan that has it, shown in direct-download builds only (App Store builds name no plans). */
  plan?: string;
  /** Labels drawn in the visual, e.g. the two protocols of a pair. */
  labels?: [string, string];
}

/** Voltrus Tools on the Mac App Store. */
export const TOOLS_APP_STORE_ID = "6827042077";
export const TOOLS_PAGE = "https://voltrus.id/voltrus-tools/";

const ALL_PROTOCOLS =
  "Modbus, MQTT, OPC UA, BACnet, S7, EtherNet/IP, DNP3, CAN, SECS/GEM, NATS, BLE, MTConnect, FANUC FOCAS and serial";

const workspace = (labels: [string, string]): Capability => ({
  id: "workspace",
  title: "Every protocol in one window",
  body: `${ALL_PROTOCOLS} in one app. Each connection opens in its own tab or split pane, so you can watch several devices at once.`,
  visual: "panes",
  status: "available",
  labels,
});

const pair = (title: string, body: string, labels: [string, string]): Capability => ({
  id: "pair",
  title,
  body,
  visual: "pair",
  status: "available",
  labels,
});

const historian = (protocol: string): Capability => ({
  id: "historian",
  title: "Live values next to the historian",
  body: `Read stored tag history from an Ignition SQL historian or TimescaleDB (read-only), and put a live ${protocol} point on the same chart to see the lag and the gaps.`,
  visual: "historian",
  status: "available",
});

const sync: Capability = {
  id: "sync",
  title: "Your connections on every computer",
  body: "Saved connections follow you to each computer you sign in on, and you can share one with your team. Passwords stay on the computer they were typed on.",
  visual: "sync",
  status: "available",
  plan: "Pro · sharing needs Team",
};

/** Modbus Poll and BACnet Explorer already sync their own connections. */
const syncAll = (protocol: string): Capability => ({
  id: "sync-all",
  title: "One synced list for every protocol",
  body: `This app syncs your ${protocol} connections. Voltrus Tools syncs and shares the connections of every protocol it speaks in one list, including the ones your team shares.`,
  visual: "sync",
  status: "available",
  plan: "Pro",
});

const rtuSlave: Capability = {
  id: "rtu-slave",
  title: "Modbus RTU slave on a real serial port",
  body: "Answer a PLC or HMI on the RS-485 bus through a USB adapter: choose the port, baud rate, parity and unit ID, and see every frame on the line.",
  visual: "serial",
  status: "next",
  plan: "Pro",
};

const canHardware: Capability = {
  id: "can-hardware-sim",
  title: "Genset simulator on a real CAN bus",
  body: "Play a genset's ECUs through an SLCAN or gs_usb adapter, or SocketCAN on Linux. Real nodes' throttle and pump commands drive it.",
  visual: "can",
  status: "next",
  plan: "Pro",
};

const cli: Capability = {
  id: "cli",
  title: "Command line and MCP server",
  body: "Script reads and writes from a terminal, and let an AI assistant query your devices through an MCP server.",
  visual: "terminal",
  status: "coming",
};

const commissioning: Capability = {
  id: "commissioning",
  title: "Live loop checks into Voltrus Commissioning",
  body: "Check each I/O point against the live device and record the result straight into the project's loop-check sheet.",
  visual: "checklist",
  status: "coming",
};

export interface ExplorerUpsell {
  /** The app's name, e.g. "Modbus Poll". */
  name: string;
  /** The protocol, as used in copy. */
  protocol: string;
  /** Voltrus Tools speaks this app's protocol (else the handoff only opens the app). */
  inTools: boolean;
  capabilities: Capability[];
  hint: { id: string; text: string };
}

export const EXPLORERS: Record<ExplorerApp, ExplorerUpsell> = {
  "modbus-poll": {
    name: "Modbus Poll",
    protocol: "Modbus",
    inTools: true,
    capabilities: [
      pair(
        "The Modbus device and the system it feeds",
        "Poll the device in one pane and watch the MQTT topic, OPC UA server or BACnet object it feeds in the next one.",
        ["Modbus", "MQTT"],
      ),
      rtuSlave,
      historian("Modbus"),
      syncAll("Modbus"),
      commissioning,
    ],
    hint: {
      id: "modbus-feeds",
      text: "Does this device feed MQTT, OPC UA or BACnet? Voltrus Tools shows both sides in split panes.",
    },
  },
  "bacnet-explorer": {
    name: "BACnet Explorer",
    protocol: "BACnet",
    inTools: true,
    capabilities: [
      pair(
        "BACnet next to the Modbus meters",
        "Browse the BACnet device in one pane and poll the Modbus meters or MQTT gateway beside it in the next one.",
        ["BACnet", "Modbus"],
      ),
      workspace(["BACnet", "MQTT"]),
      historian("BACnet"),
      syncAll("BACnet"),
      commissioning,
    ],
    hint: {
      id: "bacnet-modbus",
      text: "Modbus meters or an MQTT gateway on this site too? Voltrus Tools opens them beside this device.",
    },
  },
  "mqtt-explorer": {
    name: "MQTT Explorer",
    protocol: "MQTT",
    inTools: true,
    capabilities: [
      pair(
        "The device behind the topic",
        "Open the Modbus or OPC UA device that publishes to this broker beside the topic itself, and watch both update.",
        ["Modbus", "MQTT"],
      ),
      workspace(["MQTT", "OPC UA"]),
      historian("MQTT"),
      sync,
      cli,
    ],
    hint: {
      id: "mqtt-device",
      text: "Values coming from a Modbus or OPC UA device? Voltrus Tools opens it beside this broker.",
    },
  },
  "s7-explorer": {
    name: "S7 Explorer",
    protocol: "S7",
    inTools: true,
    capabilities: [
      historian("S7"),
      pair(
        "The CPU and the systems around it",
        "Read the S7 CPU in one pane and the OPC UA server, Modbus drives or MQTT broker around it in the next one.",
        ["S7", "OPC UA"],
      ),
      workspace(["S7", "Modbus"]),
      sync,
      commissioning,
    ],
    hint: {
      id: "s7-history",
      text: "Want this CPU's history beside its live tags? Voltrus Tools charts both from an Ignition or TimescaleDB historian.",
    },
  },
  "opcua-explorer": {
    name: "OPC UA Explorer",
    protocol: "OPC UA",
    inTools: true,
    capabilities: [
      historian("OPC UA"),
      workspace(["OPC UA", "Modbus"]),
      sync,
      commissioning,
      cli,
    ],
    hint: {
      id: "opcua-history",
      text: "Comparing these values with what the historian stored? Voltrus Tools charts live and history together.",
    },
  },
  "dnp3-explorer": {
    name: "DNP3 Explorer",
    protocol: "DNP3",
    inTools: true,
    capabilities: [historian("DNP3"), workspace(["DNP3", "Modbus"]), sync, commissioning],
    hint: {
      id: "dnp3-history",
      text: "Comparing this outstation with the historian? Voltrus Tools charts live points and stored history together.",
    },
  },
  "enip-explorer": {
    name: "EtherNet/IP Explorer",
    protocol: "EtherNet/IP",
    inTools: true,
    capabilities: [
      pair(
        "Logix tags and the other side",
        "Read the controller's tags in one pane and the Modbus, OPC UA or MQTT system they feed in the next one.",
        ["EtherNet/IP", "OPC UA"],
      ),
      historian("EtherNet/IP"),
      sync,
      commissioning,
    ],
    hint: {
      id: "enip-feeds",
      text: "Do these tags feed Modbus, OPC UA or MQTT too? Voltrus Tools opens each side in its own pane.",
    },
  },
  "serial-monitor": {
    name: "Serial Monitor",
    protocol: "serial",
    inTools: true,
    capabilities: [
      {
        id: "rtu-master",
        title: "Modbus RTU, decoded",
        body: "If the line speaks Modbus RTU, poll it as a Modbus master and read registers as named, scaled values instead of hex.",
        visual: "serial",
        status: "available",
      },
      rtuSlave,
      workspace(["Serial", "Modbus"]),
      sync,
    ],
    hint: {
      id: "serial-modbus",
      text: "Is this a Modbus RTU line? Voltrus Tools polls it as a Modbus master, registers decoded.",
    },
  },
  "nats-explorer": {
    name: "NATS Explorer",
    protocol: "NATS",
    inTools: true,
    capabilities: [
      pair(
        "NATS next to MQTT and the devices",
        "Watch a NATS subject in one pane and the MQTT broker or Modbus device the data comes from in the next one.",
        ["NATS", "MQTT"],
      ),
      workspace(["NATS", "Modbus"]),
      sync,
      cli,
    ],
    hint: {
      id: "nats-sources",
      text: "Data reaching NATS from MQTT or Modbus devices? Voltrus Tools opens each side in one window.",
    },
  },
  "ble-inspector": {
    name: "BLE Inspector",
    protocol: "BLE",
    inTools: true,
    capabilities: [workspace(["BLE", "MQTT"]), sync, cli],
    hint: {
      id: "ble-beside",
      text: "This sensor next to a PLC or a broker? Voltrus Tools opens BLE and the rest in one window.",
    },
  },
  "can-explorer": {
    name: "CAN Explorer",
    protocol: "CAN",
    inTools: true,
    capabilities: [
      canHardware,
      pair(
        "The CAN bus and its gateway",
        "Watch the bus in one pane and the Modbus or MQTT side of the gateway that forwards it in the next one.",
        ["CAN", "Modbus"],
      ),
      sync,
      cli,
    ],
    hint: {
      id: "can-gateway",
      text: "A gateway forwards this bus to Modbus or MQTT? Voltrus Tools shows both sides in split panes.",
    },
  },
  "cnc-explorer": {
    name: "CNC Explorer",
    protocol: "FOCAS and MTConnect",
    inTools: true,
    capabilities: [workspace(["FOCAS", "MTConnect"]), sync, cli],
    hint: {
      id: "cnc-floor",
      text: "PLCs and brokers on the shop floor too? Voltrus Tools opens FOCAS, MTConnect, Modbus and MQTT in one window.",
    },
  },
  "secsgem-explorer": {
    name: "SECS/GEM Explorer",
    protocol: "SECS/GEM",
    inTools: true,
    capabilities: [workspace(["SECS/GEM", "MQTT"]), sync, cli],
    hint: {
      id: "secsgem-beside",
      text: "Equipment next to PLCs or an MQTT broker? Voltrus Tools opens SECS/GEM and the rest in one window.",
    },
  },
  "mc-fins-explorer": {
    name: "MC & FINS Explorer",
    protocol: "MELSEC MC and FINS",
    inTools: false,
    capabilities: [workspace(["S7", "Modbus"]), historian("PLC"), sync],
    hint: {
      id: "mcfins-others",
      text: "Modbus, S7 or EtherNet/IP devices on this line as well? Voltrus Tools opens them in one window.",
    },
  },
  "ethercat-explorer": {
    name: "EtherCAT Explorer",
    protocol: "EtherCAT",
    inTools: false,
    capabilities: [workspace(["Modbus", "OPC UA"]), sync, cli],
    hint: {
      id: "ethercat-others",
      text: "The machine also talks Modbus, OPC UA or EtherNet/IP? Voltrus Tools opens those in one window.",
    },
  },
  "logic-analyzer": {
    name: "Logic Analyzer",
    protocol: "decoded bus",
    inTools: false,
    capabilities: [
      {
        id: "talk-to-it",
        title: "Talk to the device you decoded",
        body: "Seen Modbus RTU, CAN or serial frames here? Voltrus Tools polls the same bus as a Modbus master, CAN client or serial terminal.",
        visual: "serial",
        status: "available",
      },
      rtuSlave,
      canHardware,
    ],
    hint: {
      id: "logic-talk",
      text: "Decoded Modbus RTU or CAN? Voltrus Tools talks to the device on the same bus.",
    },
  },
};

/* ── Channel rules ───────────────────────────────────────────────────────── */

/**
 * App Store builds (guidelines 3.1.1 and 3.1.3, see docs/tools-upsell.md): no prices, no plan names, no "buy" or
 * "subscribe", no links outside the App Store. Voltrus Tools may be described and opened, and its own App Store page
 * linked.
 */
export function showsPlans(channel: Channel): boolean {
  // The Microsoft Store build is bought in the Store: it shows no plans or prices either.
  return channel !== "app_store" && channel !== "ms_store";
}

/** Where "Get Voltrus Tools" goes: the Mac App Store page in App Store builds, voltrus.id (tagged) elsewhere. */
export function getToolsUrl(info: Pick<ToolsInfo, "channel" | "os">, app: ExplorerApp, surface: string): string {
  if (info.channel === "app_store") {
    return info.os === "macos"
      ? `macappstore://apps.apple.com/app/id${TOOLS_APP_STORE_ID}`
      : `https://apps.apple.com/app/id${TOOLS_APP_STORE_ID}`;
  }
  return utmUrl(TOOLS_PAGE, app, surface);
}

/** `utm_source=<app>&utm_medium=in-app&utm_campaign=tools-upsell&utm_content=<surface>` on a voltrus.id link. */
export function utmUrl(url: string, app: ExplorerApp, surface: string): string {
  const u = new URL(url);
  u.searchParams.set("utm_source", app);
  u.searchParams.set("utm_medium", "in-app");
  u.searchParams.set("utm_campaign", "tools-upsell");
  u.searchParams.set("utm_content", surface);
  return u.toString();
}

/** The line under the panel: what it costs to try, in words the channel allows. */
export function footerText(info: Pick<ToolsInfo, "channel" | "os">, app: ExplorerApp): string {
  const e = EXPLORERS[app];
  const where =
    info.channel === "app_store"
      ? info.os === "ios"
        ? "Voltrus Tools is a separate desktop app, free to download from the Mac App Store."
        : "Voltrus Tools is a separate app, free to download from the Mac App Store."
      : info.channel === "ms_store"
        ? "Voltrus Tools is a separate app, free to download."
        : "Voltrus Tools is a free download. Community includes the Modbus, MQTT and OPC UA clients and a historian viewer; the other protocols, simulators and sync are in Pro, with a 14-day trial.";
  const speaks = e.inTools ? "" : ` It does not speak ${e.protocol} yet.`;
  return `${where}${speaks} This app keeps working as it does today.`;
}

/* ── Handoff link ────────────────────────────────────────────────────────── */

/** The connection to carry into Voltrus Tools. Never put a password, token, key or user name here. */
export type ToolsHandoff =
  | { kind: "modbus-tcp"; name?: string; host: string; port?: number; unit?: number }
  | { kind: "modbus-rtu"; name?: string; serial: string; baud?: number; parity?: "N" | "E" | "O"; stop?: number; unit?: number }
  | { kind: "mqtt"; name?: string; host: string; port?: number; tls?: boolean; topic?: string }
  | { kind: "opcua"; name?: string; url: string }
  | { kind: "bacnet"; name?: string; host: string; port?: number; device?: number }
  | { kind: "s7"; name?: string; host: string; port?: number; rack?: number; slot?: number }
  | { kind: "dnp3"; name?: string; host: string; port?: number; master?: number; outstation?: number }
  | { kind: "enip"; name?: string; host: string; port?: number; path?: string }
  | { kind: "nats"; name?: string; host: string; port?: number; tls?: boolean; subject?: string }
  | { kind: "secsgem"; name?: string; host: string; port?: number; device?: number }
  | { kind: "serial"; name?: string; serial: string; baud?: number; parity?: "N" | "E" | "O"; stop?: number }
  | { kind: "mtconnect"; name?: string; url: string }
  | { kind: "focas"; name?: string; host: string; port?: number }
  | { kind: "can"; name?: string; bitrate?: number };

/** Fields Voltrus Tools reads per kind (apps/voltrus-tools/crates/vt-app-core/src/handoff.rs); anything else is dropped. */
const FIELDS: Record<ToolsHandoff["kind"], string[]> = {
  "modbus-tcp": ["host", "port", "unit"],
  "modbus-rtu": ["serial", "baud", "parity", "stop", "unit"],
  mqtt: ["host", "port", "tls", "topic"],
  opcua: ["url"],
  bacnet: ["host", "port", "device"],
  s7: ["host", "port", "rack", "slot"],
  dnp3: ["host", "port", "master", "outstation"],
  enip: ["host", "port", "path"],
  nats: ["host", "port", "tls", "subject"],
  secsgem: ["host", "port", "device"],
  serial: ["serial", "baud", "parity", "stop"],
  mtconnect: ["url"],
  focas: ["host", "port"],
  can: ["bitrate"],
};

export const TOOLS_SCHEME = "voltrus-voltrus-tools";

/**
 * `voltrus-voltrus-tools://open?v=1&from=<app>&kind=…`: Voltrus Tools adds the connection and opens it (it does not
 * connect on its own). Without a handoff, or for an app whose protocol Voltrus Tools does not speak, the link only
 * opens the app.
 */
export function handoffLink(app: ExplorerApp, handoff: ToolsHandoff | null | undefined): string {
  const params: [string, string][] = [
    ["v", "1"],
    ["from", app],
  ];
  if (handoff && EXPLORERS[app].inTools) {
    params.push(["kind", handoff.kind]);
    const name = handoff.name?.trim();
    if (name) params.push(["name", name.slice(0, 64)]);
    const values = handoff as unknown as Record<string, unknown>;
    for (const key of FIELDS[handoff.kind]) {
      const v = values[key];
      if (v === undefined || v === null || v === "") continue;
      if (typeof v === "boolean") params.push([key, v ? "1" : "0"]);
      else if (typeof v === "number") {
        if (Number.isFinite(v)) params.push([key, String(Math.trunc(v))]);
      } else params.push([key, String(v).trim()]);
    }
  }
  const query = params.map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join("&");
  return `${TOOLS_SCHEME}://open?${query}`;
}

/* ── Hints: dismissed per hint, or all at once ───────────────────────────── */

export const HINTS_KEY = "mt-tools-upsell";

export interface HintState {
  /** Hint ids dismissed for good. */
  dismissed: string[];
  /** "Don't show Voltrus Tools tips": every hint off. */
  off: boolean;
}

export function readHintState(storage: Pick<Storage, "getItem"> | undefined = globalThis.localStorage): HintState {
  try {
    const v = JSON.parse(storage?.getItem(HINTS_KEY) ?? "null") as Partial<HintState> | null;
    return {
      dismissed: Array.isArray(v?.dismissed) ? v.dismissed.filter((x): x is string => typeof x === "string") : [],
      off: v?.off === true,
    };
  } catch {
    return { dismissed: [], off: false };
  }
}

export function writeHintState(state: HintState, storage: Pick<Storage, "setItem"> | undefined = globalThis.localStorage) {
  try {
    storage?.setItem(HINTS_KEY, JSON.stringify(state));
  } catch {
    // Storage full or unavailable: the hint comes back next launch, nothing worse.
  }
}

export function dismissHint(state: HintState, id: string): HintState {
  return state.dismissed.includes(id) ? state : { ...state, dismissed: [...state.dismissed, id] };
}

export function hintVisible(state: HintState, id: string): boolean {
  return !state.off && !state.dismissed.includes(id);
}
