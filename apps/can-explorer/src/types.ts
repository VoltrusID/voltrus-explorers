export type Dir = "rx" | "tx";

/** A frame as the Rust side sends it (`can-frames`). */
export interface FrameView {
  /** Microseconds since the Unix epoch. */
  ts: number;
  dir: Dir;
  id: number;
  ext: boolean;
  rtr: boolean;
  fd: boolean;
  brs: boolean;
  /** CAN FD error state indicator; only present when set. */
  esi?: boolean;
  dlc: number;
  data: number[];
  /** Set on FlexRay frames: `id` is the slot. */
  flexray?: { cycle: number; null: boolean; crcError: boolean };
  msg?: string;
  /** `[name, value, unit, label]` */
  sigs?: [string, number, string, string | null][];
  label?: string;
}

export interface Stats {
  rx: number;
  tx: number;
  errors: number;
  dropped: number;
  rxPerSec: number;
  txPerSec: number;
  load: number | null;
  /** Controller error state and counters, once the adapter has reported them. */
  busState?: BusStatus | null;
}

export interface BusStatus {
  state: "error-active" | "error-warning" | "error-passive" | "bus-off";
  txErrors: number | null;
  rxErrors: number | null;
}

export interface ConnInfo {
  description: string;
  logName: string;
  canSend: boolean;
}

export interface PortInfo {
  name: string;
  description: string;
  likelyCan: boolean;
}

export type InterfaceKind = "slcan" | "gsusb" | "pcan" | "gvret" | "socketcand" | "mqtt" | "flexray" | "socketcan" | "virtual";

export type InterfaceConfig =
  | { kind: "slcan"; port: string; bitrate: number; dataBitrate: number | null; serialBaud: number; listenOnly: boolean }
  | { kind: "gsusb"; device: string | null; channel: number; bitrate: number; dataBitrate: number | null; listenOnly: boolean }
  | { kind: "pcan"; channel: number; bitrate: number; listenOnly: boolean }
  | { kind: "gvret"; port: string; tcp: boolean; bus: number; bitrate: number; listenOnly: boolean }
  | { kind: "socketcand"; address: string; bus: string }
  | { kind: "mqtt"; address: string; tls: boolean; topic: string; user: string; password: string }
  | { kind: "flexray"; device: string | null; channel: number }
  | { kind: "socketcan"; ifname: string }
  | { kind: "virtual" };

/** Result of `can_find_bitrate`: the adapter listened at each rate without sending or acknowledging. */
export interface BitrateSearch {
  bitrate: number | null;
  /** Errors were seen at some rate: there may be traffic none of the rates fits. */
  errors: boolean;
  tried: number[];
}

/** A PEAK PCAN channel (Windows, through PCANBasic.dll). */
export interface PcanChannel {
  /** PCAN-Basic channel handle, e.g. 0x51 for PCAN-USB 1. */
  handle: number;
  name: string;
  /** Another program (PCAN-View) has it open. */
  occupied: boolean;
}

export interface GsUsbDevice {
  id: string;
  description: string;
  vid: number;
  pid: number;
}

export interface DbcSignalView {
  name: string;
  startBit: number;
  length: number;
  byteOrder: "intel" | "motorola";
  valueType: "unsigned" | "signed" | "float" | "double";
  factor: number;
  offset: number;
  min: number;
  max: number;
  unit: string;
  multiplex: string | null;
  /** Multiplexing as the DBC line has it (`M`, `m3`), for editing. */
  mux?: string | null;
  comment: string;
  values: [number, string][];
}

export interface DbcMessageView {
  id: number;
  ext: boolean;
  name: string;
  size: number;
  transmitter: string;
  cycleMs: number | null;
  /** Sent as CAN FD (DBC VFrameFormat, or longer than 8 bytes), with bit rate switch when `brs`. */
  fd: boolean;
  brs: boolean;
  comment: string;
  signals: DbcSignalView[];
  /** Number of the file it is in. */
  file?: number;
}

export interface DbcView {
  name: string;
  version: string;
  nodes: string[];
  messages: DbcMessageView[];
  skipped: number;
  files?: { name: string; messages: number; hidden: number; dirty: boolean }[];
}

export type Layer = "none" | "j1939" | "canopen" | "obd2";

export interface SimState {
  running: boolean;
  throttle: number;
  breakerClosed: boolean;
  pumpEnabled: boolean;
  pumpSetpoint: number;
  fault: boolean;
  rate: number;
  sent: number;
  rpm: number;
  coolant: number;
  oilPressure: number;
  loadKw: number;
  frequency: number;
  pumpSpeed: number;
  hours: number;
  fdBattery: boolean;
  soc: number;
  packCurrent: number;
  packVoltage: number;
  packTemp: number;
}

export type SimAction =
  | { action: "setRunning"; running: boolean }
  | { action: "setThrottle"; value: number }
  | { action: "setBreaker"; closed: boolean }
  | { action: "setPump"; enabled: boolean; setpoint: number }
  | { action: "setFault"; active: boolean }
  | { action: "setRate"; rate: number }
  | { action: "setFdBattery"; enabled: boolean };

/** A frame to send, as the Rust side takes it. */
export interface FrameIn {
  id: number;
  ext: boolean;
  rtr: boolean;
  fd: boolean;
  brs: boolean;
  /** Hex bytes. */
  data: string;
  rtrLen: number;
}

export interface ReplayInfo {
  frames: number;
  durationS: number;
  /** What was skipped or made up while reading the log. */
  notes?: string[];
}

/** A trace file opened in the backend (`trace_open`); its frames come a page at a time (`trace_page`). */
export interface TraceInfo {
  name: string;
  frames: number;
  format: string;
  firstTs: number;
  lastTs: number;
  notes: string[];
  /** Moments marked while it was recorded. */
  markers?: { ts: number; text: string }[];
}

/** One identifier of an opened trace (`trace_ids`), for the Monitor. */
export interface TraceIdView {
  last: FrameView;
  count: number;
  firstTs: number;
  periodMs: number | null;
  changedAt: number[];
}

/** `can-record`: a recording ended. */
export interface RecordEvent {
  state: "stopped";
  path: string;
  frames: number;
  /** "stopped" (asked), "disconnected", "closed" (the bus went away), "error", "restarted". */
  reason: string | null;
  error: string | null;
}
