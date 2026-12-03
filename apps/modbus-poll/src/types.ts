export interface ModbusConfig {
  host: string;
  port: number;
  unit_id: number;
  timeout_ms: number;
  poll_interval_ms: number;
  endianness?: string;
}

/** What a device preset knows about one value of a block: its register name, unit and scale. */
export interface ValueMeta {
  name: string;
  unit?: string;
  /** Multiply the polled number by this to get engineering units (default 1). */
  scale?: number;
}

export interface ReadBlock {
  name: string;
  address: number;
  quantity: number;
  type: string;
  area: string;
  register_area?: string;
  scale?: number;
  /** Id of the device preset (presets.ts) this block came from. */
  preset?: string;
  /** Per-value metadata, one entry per value of the block, set by a device preset. */
  meta?: ValueMeta[];
}

export interface SlaveLogEvent {
  timestamp: number;
  function_code: number;
  address: number;
  quantity: number;
  message: string;
}

export type DisplayFormat = "dec" | "hex" | "bin" | "ascii" | "bcd";

export interface ConnProfile {
  name: string;
  transport: "tcp" | "rtu";
  tcp: { host: string; port: number; unitId: number; pollInterval: number };
  rtu: { port: string; baudRate: number; dataBits: number; stopBits: number; parity: string; unitId: number };
  blocks: ReadBlock[];
}

export type ScanResult = { ip: string; port_open: boolean; hostname: string | null };
