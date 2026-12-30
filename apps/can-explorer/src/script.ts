/**
 * User scripts run in a Web Worker: they cannot freeze the window, Stop always works, and they reach the bus only through
 * `can`, `uds` and `host`. The functions are those of SavvyCAN's scripting window, plus `await uds.request(...)`.
 */

/** Messages from a script. */
export interface FromScript {
  log?: string;
  error?: string;
  send?: { id: number; ext: boolean; fd: boolean; brs: boolean; data: number[] };
  /** Number of the request, its two identifiers and the bytes. */
  uds?: [number, number, number, number[]];
  params?: Record<string, unknown>;
}

export const WORKER_SOURCE = String.raw`(() => {
  const post = self.postMessage.bind(self);
  const run = (0, eval);
  // A script talks to the bus, not to the internet.
  for (const n of ["fetch", "XMLHttpRequest", "WebSocket", "WebTransport", "EventSource", "importScripts", "indexedDB", "caches", "Worker", "BroadcastChannel"]) {
    try { Object.defineProperty(self, n, { value: undefined, configurable: false, writable: false }); } catch { /* not there */ }
  }
  let filters = [], timer = null, seq = 0;
  const params = [], waiting = new Map();
  const fail = (e) => post({ error: e && e.message ? (e.name || "Error") + ": " + e.message : String(e) });
  const fn = (n) => run("typeof " + n + " === 'function' ? " + n + " : null");
  const call = (n, ...a) => { try { const f = fn(n); if (f) Promise.resolve(f(...a)).catch(fail); return !!f; } catch (e) { fail(e); return true; } };
  const num = (v, what) => { const n = Number(v); if (!Number.isInteger(n) || n < 0) throw new Error(what + " must be a whole number, not " + v); return n; };
  const FD = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];
  const oneBus = (b) => { if (b !== undefined && b !== null && Number(b) > 0) throw new Error("there is one bus here: use bus 0"); };
  const frame = (bus, id, len, data, fd, brs) => {
    oneBus(bus);
    const n = num(id, "The identifier"), max = fd ? 64 : 8;
    let l = num(len, "The length");
    if (l > max) throw new Error("the length is at most " + max);
    if (fd) l = FD.find((x) => x >= l);
    const d = Array.from(data || [], (b) => Number(b) & 255).slice(0, l);
    while (d.length < l) d.push(0);
    post({ send: { id: n, ext: n > 0x7ff, fd, brs, data: d } });
  };
  const missing = (what) => () => { throw new Error(what + " is not available here. Use: const answer = await uds.request(0x7E4, 0x7EC, [0x22, 0x01, 0x01])"); };
  self.host = {
    log: (t) => post({ log: String(t) }),
    setTickInterval: (ms) => { clearInterval(timer); timer = ms > 0 ? setInterval(() => call("tick"), Math.max(1, Number(ms))) : null; },
    addParameter: (n) => { if (!/^[A-Za-z_$][\w$]*$/.test(n)) throw new Error("addParameter takes the name of a variable, in quotes"); if (!params.includes(n)) params.push(n); },
  };
  self.can = {
    setFilter: (id, mask, bus) => { oneBus(bus); filters.push([id >>> 0, mask >>> 0]); },
    clearFilters: () => { filters = []; },
    sendFrame: (bus, id, len, data) => frame(bus, id, len, data, false, false),
    sendFDFrame: (bus, id, len, data, brs) => frame(bus, id, len, data, true, !!brs),
  };
  self.isotp = { setFilter: missing("isotp"), clearFilters: missing("isotp"), sendISOTP: missing("isotp") };
  self.uds = {
    request: (tx, rx, bytes) => new Promise((ok, no) => {
      const n = ++seq;
      waiting.set(n, [ok, no]);
      post({ uds: [n, num(tx, "The request ID"), num(rx, "The answer ID"), Array.from(bytes, (b) => Number(b) & 255)] });
    }),
    setFilter: missing("uds.setFilter"), clearFilter: missing("uds.clearFilter"), clearFilters: missing("uds.clearFilters"), sendUDS: missing("uds.sendUDS"),
  };
  const tell = () => {
    if (!params.length) return;
    const out = {};
    for (const n of params) { try { const v = run(n); out[n] = typeof v === "number" || typeof v === "boolean" ? v : String(v); } catch { out[n] = "?"; } }
    post({ params: out });
  };
  self.addEventListener("unhandledrejection", (e) => { e.preventDefault(); fail(e.reason); });
  self.onmessage = ({ data: m }) => {
    if (m.start !== undefined) {
      try { run(m.start); } catch (e) { fail(e); return; }
      call("setup");
      tell();
      setInterval(tell, 250);
    } else if (m.frames) {
      for (const [id, data] of m.frames) {
        if (filters.some(([want, mask]) => (id & mask) >>> 0 === want)) call(fn("gotCommFrame") ? "gotCommFrame" : "gotCANFrame", 0, id, data.length, data);
      }
    } else if (m.set) {
      if (params.includes(m.set[0])) { try { run(m.set[0] + " = " + JSON.stringify(m.set[1])); } catch (e) { fail(e); } }
    } else if (m.answer) {
      const w = waiting.get(m.answer[0]);
      waiting.delete(m.answer[0]);
      if (w) { if (m.answer[2] === null) w[0](m.answer[1]); else w[1](new Error(m.answer[2])); }
    }
  };
})();`;

export const EXAMPLE = `// Counts the frames of one identifier and answers each tenth one.
var seen = 0;

function setup() {
  host.log("Started");
  host.addParameter("seen");
  can.setFilter(0x410, 0x7FF, 0);   // identifier, mask, bus
}

function gotCommFrame(bus, id, len, data) {
  seen++;
  if (seen % 10 === 0) can.sendFrame(0, 0x123, 2, [seen & 0xFF, data[0]]);
}
`;

export interface Script { key: string; name: string; code: string }
const KEY = "can-explorer-scripts";

export function loadScripts(storage: Pick<Storage, "getItem"> = localStorage): Script[] {
  try {
    const raw: unknown = JSON.parse(storage.getItem(KEY) ?? "null");
    if (!Array.isArray(raw)) return [{ key: "example", name: "Example", code: EXAMPLE }];
    return raw.filter((s): s is Script => !!s && typeof s.key === "string" && typeof s.name === "string" && typeof s.code === "string").map(({ key, name, code }) => ({ key, name, code }));
  } catch { return []; }
}
export function saveScripts(list: Script[], storage: Pick<Storage, "setItem"> = localStorage) {
  try { storage.setItem(KEY, JSON.stringify(list)); } catch { /* full or private */ }
}

/** Frames a script may have waiting to go out; more means it sends faster than the bus takes them. */
export const QUEUE_MAX = 2000;
const ERRORS_MAX = 20;

export interface Host {
  send: (f: NonNullable<FromScript["send"]>) => Promise<unknown>;
  uds: (tx: number, rx: number, bytes: number[]) => Promise<number[]>;
  log: (text: string, error?: boolean) => void;
  params: (p: Record<string, unknown>) => void;
  ended: () => void;
}

/** One running script. */
export class Runner {
  private queue: NonNullable<FromScript["send"]>[] = [];
  private sending = false;
  private errors = 0;
  private over = false;
  constructor(private worker: Pick<Worker, "postMessage" | "terminate"> & { onmessage: Worker["onmessage"]; onerror?: Worker["onerror"] }, private host: Host, code: string) {
    worker.onmessage = (e: MessageEvent<FromScript>) => this.got(e.data);
    worker.onerror = (e: ErrorEvent) => { this.fail(e.message); };
    worker.postMessage({ start: code });
  }
  frames(list: [number, number[]][]) { if (!this.over && list.length) this.worker.postMessage({ frames: list }); }
  set(name: string, value: unknown) { if (!this.over) this.worker.postMessage({ set: [name, value] }); }
  stop() {
    if (this.over) return;
    this.over = true;
    this.queue = [];
    this.worker.terminate();
    this.host.ended();
  }
  private fail(text: string) {
    if (this.over) return;
    this.host.log(text, true);
    if (++this.errors >= ERRORS_MAX) { this.host.log("Stopped after too many errors.", true); this.stop(); }
  }
  private got(m: FromScript) {
    if (this.over) return;
    if (m.log !== undefined) this.host.log(m.log);
    if (m.error !== undefined) this.fail(m.error);
    if (m.params) this.host.params(m.params);
    if (m.uds) {
      const [n, tx, rx, bytes] = m.uds;
      this.host.uds(tx, rx, bytes).then((d) => this.answer(n, d, null), (e) => this.answer(n, [], String(e)));
    }
    if (m.send) {
      if (this.queue.length >= QUEUE_MAX) { this.host.log("Stopped: the script sends faster than the bus takes the frames.", true); this.stop(); return; }
      this.queue.push(m.send);
      void this.pump();
    }
  }
  private answer(n: number, data: number[], error: string | null) { if (!this.over) this.worker.postMessage({ answer: [n, data, error] }); }
  private async pump() {
    if (this.sending) return;
    this.sending = true;
    for (let f = this.queue.shift(); f && !this.over; f = this.queue.shift()) {
      try { await this.host.send(f); } catch (e) { this.fail(String(e)); }
    }
    this.sending = false;
  }
}

export function startScript(code: string, host: Host): Runner {
  const url = URL.createObjectURL(new Blob([WORKER_SOURCE], { type: "text/javascript" }));
  const worker = new Worker(url);
  URL.revokeObjectURL(url);
  return new Runner(worker, host, code);
}
