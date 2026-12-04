# Protocol-level capture ("small Wireshark") in Voltrus Tools

Status: draft spec, 2026-12-04. Source idea: "Candidate: protocol-level capture" in
`exports/strategy-2026-12-tools-subscription.md` (voltrus workspace). Nothing here is built yet.

## Summary

- Record **decoded protocol events**, not raw frames: transactions, value changes, notifications,
  errors and timing. Keep raw frames only within a window around an anomaly.
- **Measured on generated 1-hour captures** (section 3). A 20-device Modbus TCP poll is **276 MB as
  pcapng** and **46 MB as pcapng compressed with zstd -19**. As a change-only session that keeps every
  poll's timing it is **7.1 MB**: **39× smaller than the pcapng**, **6.5× smaller than the zstd'd
  pcapng**.
  - Adding raw frames ±2 s around every anomaly brings it to 9.2 MB.
  - A 4-count deadband on noisy analog points brings it to 4.3 MB (65×).
  - S7: 127 MB pcapng → 1.3 MB (100×).
  - MQTT: 116 MB → 0.4 MB (280×).
- Most of the gain comes from **decoding plus columnar layout plus zstd**. "Change-only" adds little
  on top (−14% for Modbus, ±0 for S7, worse for MQTT), because zstd already squeezes repeated
  values in a column. What is left is noisy analog values and poll timing.
- **File format:** a custom single-file, append-only, chunked columnar container (`.voltrus-session`)
  with zstd per column block. SQLite holding the compressed blocks is the runner-up. Parquet and Arrow
  IPC are rejected as the live container, but kept as export targets.
- **Mac App Store:** live passive capture is impossible there (sandbox, root-only `/dev/bpf*`, App
  Review 2.4.5). Phases 1 and 2 (Tools' own traffic, pcap import) work inside the sandbox. Phase 3 is
  direct-download only.
- **Windows:** the Npcap OEM redistribution licence costs at least **$39,980 perpetual or $6,980 per
  quarter**. Do not bundle it: users install free Npcap themselves (free for up to 5 machines). The
  zero-install path is Windows' built-in `pktmon`, which writes pcapng that Tools imports.
- **Phase 1 (2027.1):** record and view Tools' own sessions for every protocol, raw-frame rings for
  Modbus and S7, flight-recorder triggers, and replay into the Modbus simulator. About **9
  developer-weeks**, or 6.5 with replay and value triggers moved to 2027.2.

---

## 1. Where recording hooks into Tools today

Tools (`apps/voltrus-tools`) is a GPUI app over an engine:

- `vt-engine` runs one tokio task per session.
- Every session reports through one `Emitter` (`crates/vt-engine/src/emit.rs`) onto one unbounded
  `async_channel` of `vt_protocol::Event`.
- `vt-protocol` is plain serde data, tested to round-trip, so it is already a serialisable event
  model.

What sessions emit today (`vt-protocol/src/message.rs`, `value.rs`):

| Event | Content | Use for capture |
|---|---|---|
| `Points` / `PointsAdded` | `PointInfo` (name, address, type, unit, states) | the point dictionary |
| `Values(ValueFrame)` | `at_ms`, `latency_us`, one `Reading` per point (`value: f64`, `raw: [u16;4]`, `quality`) | one transaction per poll; the change detector runs here |
| `Traffic(Vec<TrafficFrame>)` | `at_ms`, direction, `summary` ("FC03 Read Holding @0"), `detail`, `bytes` | the transaction log, but **no raw bytes** |
| `Payloads` | text behind a value (MQTT payload, DNP3 flags) | payload store, de-duplicated |
| `State`, `Log`, `Stats`, `Written`, `Locked` | connection life-cycle, errors, counters, write results | life-cycle and anomaly events |
| Protocol events (`Opcua`, `Nats`, `CipReply`, `Dnp3Done`, `S7Plc`, `SerialData`, …) | request answers | kept as typed "service" events |

Gaps to close:

1. **Raw bytes are not passed up.** The protocol crates summarise frames before the engine sees them:
   - `mt-modbus` `TrafficLogEntry` has `function_code`, `address`, a `data: String` and `length`.
   - `mt-s7` `S7Frame` has `summary`, `detail` and `bytes: usize`.
   - OPC UA (`async-opcua`) and MQTT (`rumqttc`) expose no wire bytes at all.

   For the anomaly windows, add an optional `raw: Option<Bytes>` to the traffic entries of `mt-modbus`
   (ADU incl. MBAP or RTU CRC) and `mt-s7` (TPKT/COTP/S7 PDU), plus the raw `SerialChunk`s that
   already exist. It is behind a flag, so the cost is zero when not recording. OPC UA and MQTT get
   service-level events only in phase 1. The MQTT simulator's broker is our own code on rumqttc's
   codec (`vt-engine/src/mqtt/broker.rs`), so it can see bytes there.
2. **Commands are not events.** User writes (`Command::Write`, `Publish`, `CipRequest`, …) go through
   `EngineHandle::send`. The recorder wraps `send` and stores them as `Write` events with the outcome
   (`Written`, `Published`).
3. **Recording must survive the window.** Put the recorder in the engine, not the app: a `Recorder`
   task gets a clone of every `Event` from the `Emitter` (a tee) and of every command. This matches
   the architecture note that the engine may later run in the background.

```
 vt-app ──Command──► EngineHandle ──► session task ──► Emitter ──Event──► app (draws)
                         │                                 │
                         └────── tee (commands) ──────────►│ tee (events)
                                                           ▼
                                                     vt-capture::Recorder
                                     change detector ─ ring buffer ─ trigger engine
                                                           │
                                                    .voltrus-session writer
```

New crates, in the Tools workspace architecture table:

- `vt-capture`: event model, change detector, ring buffer, triggers, recorder. Depends on
  `vt-protocol`.
- `voltrus-session`: the file format reader and writer. It goes in the root `crates/`, with no GPUI
  and no tokio, so it is usable from the CLI/MCP, the pcap importer, a WASM "shrink your pcap" web
  tool and the Tauri Explorers.
- `vt-pcap` (phase 2): pcapng/pcap reader, TCP reassembly, protocol decoders that emit the same
  events.

---

## 2. Event model

### 2.1 Common envelope

Every record belongs to a **stream**. A stream is one conversation:

| Source | Stream |
|---|---|
| Tools session | `SessionId` |
| pcap | TCP connection or UDP 5-tuple, plus the decoded protocol |
| serial | one serial port |

A stream has a device (endpoint, unit id or station, vendor identity when known) and a protocol.

| Record type | Fields (beyond `stream`, `t_us`) | Note |
|---|---|---|
| `Transaction` | request kind (FC / service), address range id, latency µs, status (ok / exception code / timeout / malformed), bytes req/resp | one per request-response pair |
| `Value` | point id, value (typed: raw words or bytes plus the decoded f64), quality | **only when it changed** (default) or every reading ("all values" mode) |
| `Notification` | point id or topic id, payload ref, flags (retain, QoS, sequence) | unsolicited data: MQTT publish, OPC UA data change, BACnet COV, ENIP I/O |
| `Write` | point, value, who (Tools user / observed master), result | writes are never dropped by change-only |
| `Lifecycle` | connect, disconnect, reconnect attempt, session state, secure channel open/renew | |
| `Anomaly` | kind (exception, timeout, slow, malformed, retransmit, sequence gap, decode error, value out of range), ref to transaction | also the trigger input |
| `RawFrame` | direction, bytes (redacted), link type | only inside anomaly windows or "keep raw" mode |
| `Log` | level, text | the engine's existing `Log` |
| `TimingSummary` | per stream per second: polls, min / median / max latency | optional compact timing (section 3) |

Dictionaries, written once per stream and appended when they grow:

- points: protocol address and name, from `PointInfo` or from decoding;
- address ranges (e.g. "holding 0..49 unit 1");
- topics and strings.

**Values keep the wire representation.** The decoded number stays reinterpretable: a Modbus value
is stored as its 16-bit words, so changing the word order or data type later re-decodes the whole
history. This directly serves "value diagnosis" (why 25,600 instead of 25.6).

**Change detection** is per point, against the last stored value, on the raw representation (bit
exact):

- Optional deadband per point (absolute counts or % of span). It is **off by default** because it is
  lossy; turning it on is what makes noisy analog cheap (section 3).
- A heartbeat value every N minutes (default 10) even if unchanged, so a viewer can seek without
  scanning back to the start.
- A failed or bad reading is a quality change; the next good reading is always stored.

### 2.2 Per protocol

**Modbus TCP** (port 502)

- *Transaction*: MBAP transaction id, unit id, function code, start address, quantity, latency;
  status = ok, exception code (01 to 0B), timeout (no response within the client timeout) or
  malformed.
- *Points*: (unit, table, address), table = coil / discrete input / input register / holding
  register. Reads of overlapping ranges map onto the same points.
- *Values*: the 16-bit word or bit, change-only.
- *Writes*: FC05/06/15/16/22/23 always kept with their values.
- *Anomalies*: exception responses, timeouts, TCP retransmissions, duplicate or unknown
  transaction id, length mismatch, slow (> threshold).
- *Raw*: MBAP ADU (plus TCP/IP headers in pcap import) within ±N s of an anomaly.

**Modbus RTU** (serial, also RTU-over-TCP)

- Same as Modbus TCP, keyed by slave address. There is no transaction id: pair by order and slave
  address.
- Extra anomalies: CRC error, frame gap violation (t3.5), no answer, answer from the wrong slave,
  broadcast (address 0, no answer expected).
- Passive RS-485 sniffing (phase 3) splits frames by inter-character gap. USB adapters smear timing
  (FTDI latency timer: set it to 1 ms), so frame splitting falls back to CRC-validated parsing.

**S7comm** (ISO-on-TCP, port 102)

- *Transaction*: PDU reference, ROSCTR (job / ack-data / userdata), function (Read Var, Write Var,
  Setup Communication, SZL read, block up/download, PLC control/stop, cyclic data), per-item return
  code, latency.
- *Points*: one per item address: area (DB, M, I, Q, T, C), DB number, byte offset, bit, transport
  size and length.
- *Values*: item bytes, change-only, decoded by the declared type (REAL, INT, DINT, BOOL, STRING).
- *Setup Communication*: negotiated PDU size and max AmQ, stored once.
- *Anomalies*: item return code ≠ 0xFF, error class/code in ack-data, timeouts, "PLC stop" and
  "block download" functions (always flagged as notable), COTP disconnect.
- *S7comm-plus* (S7-1200/1500 optimised access, port 102 with a different protocol id): only stream
  metadata and timing. Newer firmware protects the session integrity, and decoding values is not
  reliable.

**OPC UA binary** (opc.tcp, usually 4840)

- *Transaction*: a service request/response pair matched by RequestHandle. Covers Read, Write,
  Browse, Call, CreateSubscription, CreateMonitoredItems and Publish, with ServiceResult and the
  per-item StatusCodes and latency.
- *Points*: NodeId plus AttributeId (DisplayName when seen in Browse or Read).
- *Notifications*: DataChangeNotification per MonitoredItem, with value, StatusCode, source and
  server timestamp (the source timestamp is kept: it shows device-side staleness).
- *Publish cadence*: KeepAlive vs data publishes, sequence numbers. Missing sequence numbers are an
  anomaly; so is a republish.
- *Life-cycle*: Hello/Ack, OpenSecureChannel and renewals, CreateSession and ActivateSession (the
  identity token type only, **never the token**), CloseSession.
- *Security*: with SecurityMode `None`, everything above decodes. With `Sign`, payloads decode
  (signed, not encrypted). With `SignAndEncrypt`, passive capture keeps only the chunk header,
  timing and sizes. Tools' own sessions decode everything, because the recorder sits above the
  crypto layer, at the service level.

**MQTT** (1883, 8883 TLS; 3.1.1 and 5)

- *Notifications*: PUBLISH with topic id, QoS, retain, dup, packet id and payload.
- Payloads are stored de-duplicated (hash → payload table), so a repeated identical payload costs a
  reference.
- JSON payloads are decoded into fields (one point per JSON path), so change-only works on the
  value inside the payload, not on the whole text. Otherwise a `"ts"` field changes every message.
- Sparkplug B payloads (protobuf) are decoded with the alias map from NBIRTH/DBIRTH, with the
  `seq` gaps as anomalies.
- *Transactions*: QoS 1/2 handshakes (PUBACK, PUBREC/PUBREL/PUBCOMP latency), SUBSCRIBE/SUBACK with
  granted QoS or failure, PINGREQ/PINGRESP.
- *Life-cycle*: CONNECT (client id, keep-alive, clean start, will topic; **username and password
  dropped**), CONNACK return code, DISCONNECT reason, keep-alive expiry.
- *Anomalies*: refused CONNACK, a sequence of retained/dup redeliveries, a QoS handshake not
  completed, a keep-alive breach.
- Over TLS (8883), passive capture gets only flow timing. Tools' own client decodes everything.

**EtherNet/IP and CIP** (TCP 44818 explicit, UDP 2222 implicit)

- *Explicit*: encapsulation command (RegisterSession, SendRRData, SendUnitData, ListIdentity),
  session handle, then CIP service, request path (class/instance/attribute or symbolic tag), general
  and extended status, latency.
- Logix Read/Write Tag (0x4C/0x4D) and fragmented reads become points keyed by the tag name, with
  values change-only. Generic Get/Set Attribute become points keyed by class/instance/attribute.
- *Implicit I/O*: per connection id, the sequence count and an RPI timing histogram (summarised per
  second: count, min/median/max interval).
- I/O data is change-only on the byte image. Gaps in the sequence count are anomalies, as are an
  interval > 4×RPI (connection timeout territory), ForwardOpen errors and connection close.
- *Identity*: ListIdentity answers (vendor, product code, name, revision) label the device.

**BACnet/IP** (UDP 47808)

- *Transaction*: the confirmed request/response pair by invoke id: ReadProperty(Multiple),
  WriteProperty(Multiple) with priority, ReadRange, SubscribeCOV, AtomicRead/WriteFile and
  ReinitializeDevice. Includes Error/Reject/Abort with class and code, segmentation and latency.
- *Points*: (device instance, object type, object instance, property, array index).
- *Values*: change-only, typed by the application tag.
- *Notifications*: Confirmed/UnconfirmedCOVNotification, event notifications.
- *Discovery*: Who-Is/I-Am, Who-Has/I-Have, plus the BVLC function (forwarded NPDU and BBMD
  registration) as life-cycle events.
- *Anomalies*: Error/Reject/Abort, segment timeouts, retries (same invoke id resent),
  priority-array writes from unknown sources.
- *Redaction*: the password in ReinitializeDevice and DeviceCommunicationControl.

**Generic** (everything else: DNP3, NATS, MTConnect, FANUC FOCAS, SECS/GEM, FINS, MC, BLE, CAN,
serial and unknown TCP/UDP)

- For Tools' own sessions, the engine already produces `Points`, `Values`, `Traffic` (summary and
  detail), `Payloads`, `Log` and the protocol events. The generic model stores exactly those:
  values change-only, traffic frames as transactions with their summary interned as a string id,
  and the payload store.
- Protocol-specific decoding can be added later without changing the file format (new record
  kinds are skippable blocks, section 2.4 of the format).
- In pcap import, unknown flows get conversation statistics only: endpoints, packet and byte counts
  per second, TCP RTT, retransmissions, resets, plus the raw frames if the user ticks "keep raw".

### 2.3 What is *not* kept by default

- Every repeated value; every pure TCP ACK; IP, TCP and Ethernet headers outside anomaly windows.
  The flow is kept once: MACs, IPs, ports, VLAN.
- Credentials, in any mode (section 4.5).
- Per-poll timing is **kept by default** (it costs about a third of the file, section 3) because:
  - it lets "slow responses" and jitter be explored;
  - it lets pcapng export rebuild every poll.

  "Compact timing" (per-second summary plus every anomaly kept whole) is an option for multi-day
  flight recorder runs.

---

## 3. Compression experiment (measured 2026-12-04)

### 3.1 Method

There were no real client captures at hand, and the Wireshark sample captures are a few KB each (too
small for ratios). So a generator wrote realistic **1-hour pcapng** files:

- Ethernet/IPv4/TCP frames with valid checksums, verified with scapy.
- A delayed TCP ACK per transaction, as Linux masters send.
- Lognormal latency around 4 ms; 0.1% slow replies (50 to 300 ms); 0.01% Modbus exceptions;
  0.005% timeouts with two TCP retransmissions.

The scripts and raw results are in [`protocol-capture/`](protocol-capture/): `gen.py`, `measure.py`
and `results-2026-12-04.json`. They need Python 3 with `numpy`, `pyarrow` and `zstandard` and
the `zstd` command. They ran in about 15 minutes on the Linux box.

| Capture | Shape | pcapng |
|---|---|---|
| Modbus TCP | 20 devices × 50 holding registers, FC03 at 10 Hz, 1 h: 720 000 transactions, 36 M register values, 2.16 M packets | 276.5 MB |
| S7comm | 5 PLCs × 20 DB items (REAL/DINT), Read Var at 10 Hz: 180 000 transactions | 126.7 MB |
| MQTT | 20 gateways × 10 topics, JSON `{"ts","v","q"}`, QoS 0, 1 Hz: 720 000 publishes | 115.8 MB |

**Value mix per device** (the assumption that drives the result):

| Share of points | Kind | Behaviour |
|---|---|---|
| 20% | static (configuration) | never changes |
| 30% | slow analog | changes about every 5 s |
| 20% | noisy analog | ±2 LSB noise, changes on almost every poll |
| 20% | counters | +1 about every 2 s |
| 10% | status words | rare bit flips |

Overall 18.9% of Modbus readings differ from the previous poll. The MQTT values follow the same mix
at 1 Hz.

Every encoding was **decoded back from the pcapng** by `measure.py`, not taken from the generator's
memory, so it is the real import path in miniature. Columns are compressed one at a time, as a
columnar file stores them.

### 3.2 Results (bytes on disk, 1 hour)

| Encoding | Modbus TCP | S7comm | MQTT |
|---|---:|---:|---:|
| Raw pcapng | 276.5 MB | 126.7 MB | 115.8 MB |
| pcapng + zstd -3 | 65.9 MB (4.2×) | 15.2 MB (8.3×) | 15.8 MB (7.3×) |
| pcapng + zstd -19 (`--long` adds nothing) | 46.3 MB (6.0×) | 11.1 MB (11.4×) | 13.1 MB (8.8×) |
| Decoded, all events, JSON lines + zstd -19 | 14.1 MB (20×) | 2.83 MB (45×) | 3.85 MB (30×) |
| Decoded, all events, columnar + zstd -19 | 8.30 MB (33×) | 1.31 MB (97×) | **0.41 MB (279×)** |
| Change-only values + full per-poll timing, zstd -19 | **7.15 MB (39×)** (4.45 values + 2.70 timing) | **1.27 MB (100×)** (0.58 + 0.69) | 0.70 MB (165×) |
| Change-only + compact timing (per-second summary, anomalies whole) | 6.61 MB (42×) | 0.85 MB (149×) | 0.52 MB (222×) |
| Change-only, 4-count deadband on noisy points (lossy), full timing | 4.26 MB (65×) | – | – |
| Raw frames ±2 s around every anomaly, zstd -19 | 2.03 MB (1 411 anomalies) | 0.36 MB (250) | – |

Ratios are against raw pcapng.

**Against the zstd'd pcapng** (the fair comparison, since anyone can zip a capture):

| | Modbus | S7 | MQTT |
|---|---:|---:|---:|
| Change-only session, full timing | **6.5×** smaller | **8.7×** smaller | 19× smaller |
| Columnar all events | 5.6× | 8.5× | **32×** |

**Per day** (Modbus, 20 devices):

| Encoding | Per day |
|---|---:|
| pcapng | 6.6 GB |
| pcapng + zstd | 1.1 GB |
| Change-only session with anomaly windows | ≈ 220 MB |
| With deadband | ≈ 150 MB |

Per device that is about 330 MB per day as pcapng against about 11 MB per day as a session. The
strategy doc's "~200 MB/day per device" estimate was right for pcap. Its "KB to low MB per day" holds
only for quiet devices: **noisy analog points set the floor**, and timing is about a third of what
remains.

### 3.3 Container and block-size comparison (Modbus change-only values, 6.76 M rows)

| Store | Size |
|---|---:|
| Custom columns, whole-column zstd -19 | 4.45 MB |
| Custom columns in independent **64 KB blocks**, zstd -19 (random access) | 4.97 MB (+12%) |
| Custom, 64 KB blocks + trained 16 KB dictionary | 5.25 MB (dictionary does not pay) |
| Custom, 4 KB blocks | 6.33 MB (+42%) |
| Custom, 4 KB blocks + dictionary | 6.52 MB (Modbus); S7 −15%, MQTT ±0 |
| Parquet (pyarrow, zstd 9, plain encoding) | 6.06 MB |
| Arrow IPC file (zstd 9) | 6.01 MB |
| SQLite table of the same rows | **73.1 MB** |
| SQLite file then zstd -19 | 20.5 MB |

### 3.4 What the numbers say

1. **Decode and lay out in columns: that is the 30× to 280×.** JSON lines of decoded events are 1.7×
   to 9× bigger than the same events in columns.
2. **Change-only is a query feature more than a storage feature.**
   - Polled protocols: −14% (Modbus), ≈ 0 (S7).
   - MQTT: worse. The irregular gaps between changes cost more than regular arrivals of repeated
     values, which zstd stores almost free.
   - Keep change-only for polled values, because it makes "only changes", seeking and the change
     list cheap.
   - Store message protocols (MQTT, OPC UA data changes, COV) as every message, decoded into
     columns.
3. **The deadband is the real lever** for noisy plants (−40% total). Offer it per point or per
   device, off by default, and label it lossy.
4. **Full per-poll timing costs about 40% of a Modbus session.** Keep it by default (slow-reply
   filter, pcapng export). "Compact timing" is for multi-day runs.
5. **Block size matters more than dictionaries.**
   - 64 KB column blocks cost +12% over whole-file compression.
   - 4 KB blocks cost +42%. Dictionaries win back at most 15%, and only on some protocols.
   - So the live writer flushes small blocks for crash safety, and compaction rewrites them as large
     column blocks (section 4).
6. **SQLite rows are 16× the custom size.** Parquet and Arrow are within 20% of custom. Size does not
   pick between custom and Parquet/Arrow; append and crash behaviour does (section 4).

Caveats:

- The data are synthetic, and the noisy-point share is an assumption.
- Real captures have irregular polls, many function codes and more TCP noise. These favour the
  session even more against pcap, but make the session itself somewhat bigger.
- The anomaly-window figures are an upper bound: the generator sent slow replies out of order, which
  the decoder counted as retransmissions.
- **Re-measure on two real client captures before quoting any ratio publicly.**

---

## 4. File format: `.voltrus-session`

### 4.1 Options compared

| | Custom chunked (recommended) | SQLite (blocks as BLOBs) | Parquet | Arrow IPC | zip/tar of parts |
|---|---|---|---|---|---|
| Append while recording | yes, append-only | yes (WAL) | no: footer at close; needs rolling files | stream format yes; file format footer at close | no: central directory at end (zip); tar appends but has no index |
| Crash safety | CRC per block, truncate the torn tail; loses ≤ 1 flush | excellent (journal) | file unusable without footer | stream readable up to the last whole message | partial |
| Random-access seek | index in checkpoints and footer | SQL index | row-group stats | footer only (file format) | per part |
| Size (section 3.3) | 4.97 MB at 64 KB blocks | ≈ custom if it stores compressed blocks; 16× if it stores rows | 6.06 MB | 6.01 MB | as custom |
| Dependencies | `zstd`, `crc32c` | `rusqlite` + bundled C SQLite (~1.5 MB) | `parquet` + `arrow` (large compile, ~5 MB) | `arrow-ipc` | `zip` |
| WASM reader (browser "shrink your pcap" tool) | trivial | sql.js (~1 MB) | heavy | moderate | easy |
| Open in other tools | no (export instead) | any SQLite browser | pandas, DuckDB | pandas, DuckDB | unzip |

**Recommendation: custom single-file chunked columnar format with zstd.**

- It is the only option that is append-only, crash-safe and seekable while small and
  dependency-light.
- The same crate (`voltrus-session`) compiles to WASM for the web tool and is used by the CLI/MCP.
- **Runner-up: SQLite as a block store** (a table of compressed column blocks plus an index table).
  It gives crash safety and indexing for free at the cost of a C dependency. Choose it if the custom
  writer's recovery code proves fiddly in the phase 1 spike.
- Parquet and CSV are **export** targets for data people (DuckDB and pandas read them), not the
  container.
- `arrow2` is unmaintained (last release 0.18, September 2023). If Arrow is ever needed, use
  `arrow-rs` (`arrow-ipc` / `parquet` 60.x).

### 4.2 Layout

```
FileHeader (64 B)
  magic "VOLTSESS" | major u16 | minor u16 | flags u32 | created_unix_us i64
  writer (app + version) string ref | session uuid (16 B) | reserved | crc32c of header
Block*
  BlockHeader (40 B): type u16 | flags u16 (bit0 = critical) | codec u8 (0 none, 1 zstd, 2 zstd+dict)
                      | stream u32 | t_first_us i64 | t_last_us i64 | raw_len u32 | stored_len u32
                      | crc32c(payload) u32 | crc32c(header) u32
  payload (stored_len)
Footer (written on clean close)
  full index | stats | "VOLTEND!" | footer_offset u64
```

**Block types**

| Id | Block | Content |
|---|---|---|
| 0x01 | `Meta` | JSON: session name, time zone, app version, the `SessionSpec`s **after redaction**, the redaction log, the capture source (Tools / pcap file name and hash / interface), notes |
| 0x02 | `Dictionary` | additions to the point, address-range, topic and string tables of a stream |
| 0x10 | `Segment` | a columnar segment: one record type of one stream over a time range. Holds a column directory (name, type, encoding, offset), then the columns. Encodings: `plain`, `delta`, `delta-zigzag`, `rle`, `dict`. Each value segment starts with a keyframe: every point's value at `t_first`. |
| 0x11 | `HotRows` | row-oriented records from one flush of the live tail, zstd -3. Superseded by later segments. |
| 0x20 | `RawFrames` | pcapng EPB-compatible frame records with link type, inside an anomaly window, already redacted (with the list of redacted byte ranges) |
| 0x30 | `Checkpoint` | index of blocks since the previous checkpoint (offset, type, stream, time range), the superseded `HotRows` ranges, and the offset of the previous checkpoint |
| 0x31 | `Marker` | trigger fired, user bookmark, annotation text |
| 0x7F | `Footer` | see above |

### 4.3 Writing, crash safety, compaction

- **Live**:
  - The recorder writes a `HotRows` block per stream every second (configurable).
  - It calls `fdatasync` every 5 s. On macOS it uses `F_BARRIERFSYNC`; `F_FULLFSYNC` is too slow
    to run that often.
  - Every 5 minutes, or when a column reaches about 64 KB, it writes a `Segment` (zstd -9) and a
    `Checkpoint` that marks the replaced `HotRows` as superseded.
  - A crash loses at most the unflushed second.
- **Recovery on open** (no valid footer):
  1. Read the header.
  2. Walk blocks from the last checkpoint found (scan backward for a checkpoint header with a valid
     CRC; otherwise forward from the start).
  3. Accept every block whose CRCs match. Stop at the first torn block and offer to truncate there.
  4. `HotRows` not marked superseded are still read.
- **Close / Save / Share**:
  - Compaction streams the session into a new file: segments only, zstd -19, a full footer index.
  - It then renames that file over the old one atomically. A clean file is the size measured in
    section 3.
- **Flight-recorder runs** over days write **hourly files** in a recording folder
  (`<name>/2026-12-04T13.voltrus-session`). Retention deletes whole old files ("keep 7 days / max
  2 GB"), because an append-only file cannot drop its head. The viewer opens a folder as one
  timeline.

### 4.4 Seeking

- The footer (or the latest checkpoints) indexes each (stream, record type) as a sorted list of
  `(t_first, t_last, offset)`. Finding time T is a binary search plus decompressing one ~64 KB block
  (well under a millisecond).
- The value of any point at T = the segment's keyframe plus the changes up to T.
- The viewer keeps an overview (per-second counts of transactions, changes and anomalies per
  stream) in the footer, so the timeline density strip draws without reading segments.

### 4.5 Versioning

- `major` changes only for incompatible layout changes. A reader refuses a higher major with "made
  by a newer Voltrus Tools, update to open it".
- `minor` adds block types, record types, columns or encodings:
  - Unknown block types are skipped by length unless flagged critical.
  - Unknown columns are ignored.
  - Unknown encodings of a needed column make that segment unreadable but not the file.
- Each record type's schema is named and versioned in `Meta` (`modbus.transaction@1`), so decoders
  can evolve per protocol.
- Golden files of each released version are kept in the repo, and CI opens them with the current
  reader.

### 4.6 Redaction of credentials

Credentials are **never written**, in any mode. This is enforced in three places:

1. **Session specs** in `Meta`: a `Redact` trait on every spec type in `vt-protocol` blanks secret
   fields: `MqttClientSpec.password`, OPC UA user passwords and private-key paths, NATS
   credentials/tokens/nkeys, licence keys. A test fails if a new spec field named like a secret is
   not covered.
2. **Decoded events** never carry secrets:
   - MQTT: CONNECT password is dropped; username is kept as a hash unless the user opts in.
   - OPC UA: only the identity token type of ActivateSession is kept, never the token itself.
     Certificates are kept as their thumbprint, never private keys.
   - BACnet: the password of ReinitializeDevice and DeviceCommunicationControl is dropped.
   - S7: the password of the protection-level functions is dropped.
   - MTConnect and other HTTP: `Authorization` and cookie headers are dropped.
3. **Raw frames**:
   - A protocol-aware scrubber overwrites the secret byte ranges with zeros of the same length and
     records `(offset, length, reason)` in the block. pcapng export adds a frame comment "redacted
     by Voltrus".
   - Frames of an authentication exchange the scrubber cannot parse are not kept raw at all.

"Share session" adds **optional** pseudonymisation for sending a session to a vendor: consistent
IP/MAC/host renaming, tag names replaced by addresses, log text dropped. A regression test plants
known secrets in sessions and captures and asserts that their bytes appear nowhere in the written
file.

---

## 5. Rust crates and licences

The app is GPL-3.0-or-later. The CLA (`CLA.md`) lets JoyoDigitama relicense, including proprietary
and App Store terms, so every dependency must be **permissive** (MIT / Apache-2.0 / BSD): compatible
with both the GPL build and a closed build.

| Need | Crate | Version (crates.io, 2026-12-04) | Licence | Verdict |
|---|---|---|---|---|
| pcap/pcapng reading (import, streaming, GB files) | `pcap-parser` (rusticata) | 0.17.0 | MIT / Apache-2.0 | **use**: streaming, zero-copy, pcap + pcapng |
| pcapng writing (export) | `pcap-file` | 3.0.0 | MIT | **use** for the writer (also reads) |
| Ethernet/VLAN/IP/TCP/UDP slicing | `etherparse` | 0.21.1 | MIT / Apache-2.0 | **use** |
| TCP reassembly | own module (~400 lines: in-order delivery, retransmit and overlap handling, gap marking) | – | – | build; the existing crates are either heavy or unmaintained |
| Live capture (macOS / Linux libpcap, Windows Npcap) | `pcap` | 2.5.0 | MIT / Apache-2.0 | **use** (phase 3) |
| Live capture without libpcap | `pnet_datalink` | 0.35.0 (May 2024) | MIT / Apache-2.0 | not chosen: stale; libpcap is on every Mac |
| Compression | `zstd` (+ `zstd-safe`; the C library is BSD/GPLv2 dual) | 0.14.5 | BSD-3-Clause | **use** |
| Block checksums | `crc32c` | 0.6.9 | MIT / Apache-2.0 | **use** |
| Optional mmap reader | `memmap2` | 0.9.12 | MIT / Apache-2.0 | optional |
| SQLite (runner-up only) | `rusqlite` (bundled SQLite: public domain) | 0.43.0 | MIT | only if the custom container is dropped |
| Parquet export | `parquet` / `arrow-ipc` (arrow-rs) | 60.2.0 | Apache-2.0 | later, feature-gated |
| Arrow, old fork | `arrow2` | 0.18.0 (2023) | Apache-2.0 | **do not use**: unmaintained |
| Sparkplug B | `mt-sparkplug` (in repo) | – | ours | reuse |

Notes:

- The workspace denies `unsafe_code`. The new crates need none: `zstd` and `pcap` keep their
  unsafe inside.
- **Npcap is proprietary, not a crate.** Load `wpcap.dll` at run time (the `pcap` crate with
  Npcap's DLL in `System32\Npcap`, or `libloading`) so Tools starts without Npcap and offers live
  capture only when it is present.
- A GPL-3.0 program calling a proprietary DLL that is not a system library needs an explicit
  **additional permission** (GPL-3.0 section 7) for Npcap/WinPcap. The owner can grant it through
  the CLA. Add it to `LICENSE` before shipping Windows live capture.

---

## 6. Live capture: macOS BPF, Windows Npcap, the App Store

### 6.1 Mac App Store: no live capture (confirmed)

- A sandboxed app cannot open `/dev/bpf*`: `pcap_open_live` fails with "Operation not permitted",
  and succeeds with the sandbox off.
- Apple DTS (Quinn) lists two independent blockers:
  1. the dev node is root-only, and changing that from an App Store app is privilege escalation,
     which App Review guideline 2.4.5(v) forbids;
  2. the sandbox itself, for which only a temporary-exception entitlement might help, and "App
     Review is very reluctant" to allow those.

  Source: <https://developer.apple.com/forums/thread/128528>.
- Precedent: Etherdump Lite on the Mac App Store only opens pcap/pcapng files. The full Etherdump
  captures and is sold outside the store.
- A Network Extension packet tunnel sees only traffic routed through it (VPN-style), not a mirror
  port. It does not solve passive plant capture.

**Verdict:**

| Build | Phases |
|---|---|
| Mac App Store | 1 (own traffic) and 2 (import pcap/pcapng through the open panel, which the existing `files.user-selected.read-write` entitlement covers) |
| Direct-download DMG (Developer ID, no sandbox) and the Windows / Linux builds | also phase 3 (live capture) |

The App Store listing says so, and the in-app capture sheet links the direct download.

### 6.2 macOS BPF permission (direct build)

Wireshark's ChmodBPF:

- The installer package creates an `access_bpf` group in Open Directory and adds the installing
  user to it.
- It installs a LaunchDaemon (`/Library/LaunchDaemons/org.wireshark.ChmodBPF.plist`, `RunAtLoad`)
  that runs `/Library/Application Support/Wireshark/ChmodBPF/ChmodBPF` at every boot. That script
  does `chgrp access_bpf /dev/bpf*; chmod g+rw /dev/bpf*`. macOS recreates the device nodes at
  boot, hence the daemon.
- After a re-login (for the group) the user captures without sudo. Homebrew ships the same as the
  `wireshark-chmodbpf` cask.

Plan for Tools:

1. If `/dev/bpf0` is already readable (Wireshark's ChmodBPF is installed), capture works: no setup.
2. Otherwise offer "Install capture permission".
   - This is a small signed and notarised `.pkg` doing exactly what ChmodBPF does, **using the same
     `access_bpf` group** so it coexists with Wireshark.
   - Its daemon is `id.voltrus.ChmodBPF`; it also runs the chmod once at install, so no reboot is
     needed, only a re-login for the group.
   - An uninstaller removes the daemon and leaves the group when Wireshark's daemon is present.
3. Not chosen: an SMAppService root helper passing the BPF descriptor over XPC. It is more code and
   more review surface for no user benefit.

Linux: `setcap cap_net_raw,cap_net_admin+eip` on the binary, or the `pcap` group of the
distribution. The docs explain it; the app does not escalate.

### 6.3 Windows: Npcap

From npcap.com, checked 2026-12-04:

- **Free licence**: up to **5 installs** per user or organisation (VMs count). Use with Nmap,
  Wireshark and Microsoft Defender for Identity is exempt from the count. No silent installer.
  Npcap "may not be redistributed or used in other software without special permission". The
  Nmap project's own advice to other software authors is to "ask your users to download and
  install Npcap themselves".
- **OEM Redistribution licence** (bundle and install silently, unlimited copies, all company
  products for the small tier). Prices in USD:

  | Tier | Perpetual | Annual maintenance | Quarterly term |
  |---|---:|---:|---:|
  | Small/Startup (≤ 50 staff, ≤ $10 M revenue) | $39,980 | $11,980 | $6,980 |
  | Mid-sized | $59,980 | $14,980 | $8,980 |
  | Enterprise | $79,980 | $19,980 | $11,980 |

  Source: <https://npcap.com/oem/redist>.
- **Internal-use OEM** (from 100 seats) is for a company deploying Npcap on its own machines. The
  page publishes no price.

**Recommendation: do not buy OEM.** The small tier costs about 400 Pro yearly subscriptions just to
bundle a driver.

- Tools detects Npcap. If it is missing, the capture sheet explains: "Install Npcap (free for up
  to 5 PCs, and already installed if you have Wireshark)", with a link to npcap.com.
- Most automation engineers who capture already have Wireshark, and therefore Npcap.
- Each user is bound by Npcap's free licence: our docs say so plainly. A site needing more than 5
  installs buys Npcap's internal-use licence from Nmap, not from us.

**Zero-install alternative: `pktmon`**

- Built into Windows 10 2004 (build 19041) and later and Windows Server 2022 and later. It needs
  an admin prompt.
- It captures to ETL, and `pktmon etl2pcap` converts to pcapng.
- Tools gives a "Capture with Windows' built-in tool" recipe (two commands, or a button that runs
  them elevated through `ShellExecute runas`), then imports the pcapng.
- It is a phase 2 feature, because it is just import. It does not decode in real time, and
  promiscuous capture on a mirror port needs checking in the Windows spike.

**Not chosen:** raw sockets with `SIO_RCVALL`. They are IP-only, unreliable for outbound traffic,
and need admin.

### 6.4 Physical access

The capture sheet must say plainly:

- On a switched network, passive capture sees only the PC's own traffic and broadcasts unless the
  PC sits on a **mirror/SPAN port** or a **tap**.
- RS-485 sniffing needs a **listen-only USB adapter** in parallel on the bus (A/B, common ground).

Tools' own sessions (phase 1) need none of this.

---

## 7. UX

### 7.1 Recording (phase 1)

- A record button sits in each pane header and in the status bar (record all open sessions into one
  session file).
- Recording shows a red dot, the elapsed time and the file size, so the user sees "2 h 13 m ·
  14.2 MB" growing slowly.

```
┌ Modbus · Boiler PLC 10.0.1.10 ───────────────────────── ● REC 00:42:10 · 3.1 MB  ⏹ ┐
│ Points │ Trend │ Traffic │ Log │                                                     │
```

**Record sheet** (first time, or via ⌥⌘R):

```
Record session
  Sessions      [x] Boiler PLC (Modbus)  [x] Line 2 broker (MQTT)  [ ] OPC UA sim
  Keep          (•) Changes only   ( ) Every reading
  Timing        (•) Every poll     ( ) Per-second summary (long runs)
  Deadband      [ ] Ignore changes smaller than [ 4 ] counts on analog points   (lossy)
  Raw frames    [x] Keep raw frames ±[ 5 ] s around errors and slow replies
  Save to       ~/Documents/Voltrus Sessions/Boiler 2026-12-04.voltrus-session   [Change…]
                                                        [Cancel]  [Start recording]
```

### 7.2 Flight recorder and triggers (Pro)

```
Flight recorder                                      Status: armed · ring 10 min · 0 clips
  Keep the last  [ 10 ] minutes in memory; record changes-only to disk for [ 7 ] days (max [2 GB])
  Save a clip when                       pre    post
   [x] Exception or error reply          10 min  2 min
   [x] Timeout / no reply                10 min  2 min
   [x] Reply slower than [ 500 ] ms       2 min  1 min
   [x] Reconnect / connection lost       10 min  5 min
   [ ] Value out of range   [Boiler PLC ▾] [HR 40012 Temp ▾]  outside [ 20 ] … [ 95 ]
   [ ] Value changes to     [Line 2 ▾] [alarm/active ▾] = [ 1 ]
   [x] Manual (⌘⇧M "mark now")
  Notify  [x] macOS notification   [ ] Play sound
                                                          [Disarm]  [Arm]
```

- A clip is a `Marker` plus a full-fidelity window (every reading and raw frames) inside the
  session.
- Background change-only recording runs between clips. The status bar shows "Armed · 3 clips".

### 7.3 Session viewer

One window tab per opened session (`.voltrus-session`, or a pcap/pcapng file, which is imported
first).

```
┌ Boiler 2026-12-04 · 7 h 12 m · 2 devices · 1 412 changes/min · 9 anomalies ───────── Replay ▸  Export ▾ ┐
│ FILTER                 │ TIMELINE  08:00 ─────────────────────────────────────────────── 15:12      │
│ ▾ 10.0.1.10 Boiler PLC │ density ▁▂▂▃▂▁▁▂▂▃▅▂▁▁▂▂▃▂▁▁▂▂▂▁▁▂▃▂▁ (drag to select a range)            │
│   ▾ Modbus TCP          │ anomalies    ▲        ▲▲              ▲                ▲   (click to jump) │
│     ☑ HR 0–49 (50)      │──────────────────────────────────────────────────────────────────────────│
│       ☑ 40012 Temp      │ [Only changes ●] [Only errors ○] [Slow > 200 ms ○] [Writes ○]  🔍 40012   │
│       ☐ 40013 Press     │ TIME          DEVICE   POINT           OLD     NEW     Δt     LATENCY     │
│ ▸ 10.0.3.1 Line 2 broker│ 10:41:02.113  Boiler   40012 Temp      71.2    71.4    4.8s   3.9 ms      │
│   ▸ MQTT · 200 topics   │ 10:41:02.113  Boiler   40020 Count     1033    1034    2.1s   3.9 ms      │
│                         │ 10:41:03.507  Boiler   FC03 0..49      ⚠ exception 0B gateway target      │
│ Bookmarks / clips       │ 10:41:03.611  Boiler   ↳ raw frames (24) ▸                                │
│   ⚑ 10:41 exception     │ …                                                                         │
│   ⚑ 13:02 timeout       │──────────────────────────────────────────────────────────────────────────│
│                         │ POINT 40012 Temp  ▁▂▃▃▄▅▅▆▆▅▄▃ trend (vt-ui chart) · 1 213 changes · min 64.0 │
└─────────────────────────┴──────────────────────────────────────────────────────────────────────────┘
```

**Filter without a filter language**

- The tree on the left runs device → protocol → range → point.
- Ticking narrows every view; clicking any device, point or function in a row adds it as a filter
  chip. ⌘-click excludes.
- Toggles: *only changes*, *only errors*, *slow > X ms* (X editable), *writes*.
- The search box matches point names, addresses, topics and values (`=1`, `>95`).
- The current filter shows as removable chips under the toolbar. Nothing to type.

**Other views**

- *Timeline*: the density strip comes from the footer overview. Anomaly markers are colour-coded
  (exception, timeout, slow, reconnect, trigger, bookmark). Hover shows a summary; a click seeks
  the table; dragging selects a range for export or replay.
- *Value-change view*: the table above.
  - Rows are changes, or transactions with "every reading".
  - Selecting a point shows its trend (existing `vt-ui` chart) and statistics: changes, min, max,
    stale periods, quality drops.
  - "Interpret as…" re-decodes the stored words as float32 / int32 / other word order across the
    whole history (value diagnosis).
- *Frame detail*: for anomalies with raw frames, a hex view with the decoded fields (re-using the
  traffic view's summaries), plus "Open window in Wireshark" (exports ±N s as pcapng and opens it).

### 7.4 Opening, importing, replaying, exporting

**Open**

- File → Open, or drag-drop. `.voltrus-session` opens directly, crash-recovered if needed, with a
  one-line notice "Recovered after an unclean stop; the last second may be missing".
- `.pcap` / `.pcapng` import with progress:

  ```
  Importing site-capture.pcapng (2.4 GB) ███████████░░ 78% · 41 devices · Modbus TCP, S7, MQTT, 3 unknown flows
  Result: 2.4 GB → 61 MB session (39× smaller). Raw frames kept around 112 anomalies.  [Open]  [Save as…]
  ```

  That line is the marketing hook. Make it shareable as text.

**Replay into the simulator** (Pro)

```
Replay "Boiler 2026-12-04" 10:30–11:30
  Into        (•) New Modbus slave simulator on port [ 1502 ]  ( ) Running simulator [Boiler sim ▾]
  Devices     [x] Boiler PLC (unit 1 → unit 1)
  Speed       [ 1× ▾ ]  (0.5×, 1×, 2×, 10×, 60×, step by change)
  Also replay [ ] exceptions and timeouts (fault injection)   [x] loop
                                                       [Cancel]  [Start replay]
```

- Replay builds the simulator's register map from the recorded points.
- It drives values through the existing `Command::Lock` + `Command::Write` on the simulator
  session, at the recorded times, so a SCADA, gateway or the user's own code under test sees the
  plant's day.
- Fault injection needs simulator hooks (an `Inject` command) and comes after phase 1.

**Export**

- pcapng (Pro):
  - Retained raw frames are written as captured.
  - Elsewhere, frames are *synthesised* from the events, the way the measurement generator does,
    with a section comment "synthesised from decoded events by Voltrus Tools".
  - Only possible with every-poll timing, which is why that is the default.
- CSV: values and transactions of the current filter.
- Parquet, later.
- "Share session…":
  - Compacts to a clean file.
  - Applies the optional pseudonymisation.
  - Writes a one-page summary text (devices, anomalies, time range) for the email.

---

## 8. Community vs Pro

From the strategy doc, with the owner's decisions of 2026-12-04: Community can import pcap files up
to 50 MB and can open sessions that Pro users share. Rows still marked *proposal* are not decided yet.

| Capability | Community (free) | Pro / Team |
|---|---|---|
| Record Tools' own sessions | Modbus, MQTT, OPC UA (the free protocols) | all protocols |
| Open and view any `.voltrus-session` | yes, **including sessions recorded by Pro users** (decided: every shared session is an ad for Pro) | yes |
| Filter, timeline, value-change view, CSV export | yes | yes |
| Flight-recorder triggers and clips, multi-day folders | – | yes |
| pcap/pcapng import | up to **50 MB** per file (decided: enough to try the shrink on a small capture, and the web tool's limit) | any size |
| pcapng export | – | yes |
| Replay into simulator | – (*proposal*) | yes |
| Live passive capture (direct build) | – | yes |
| Share session (pseudonymisation, summary) | – | yes; **Team** gets a shared session library through Connect (*proposal*) |
| CLI/MCP: `voltrus session info / export / shrink` | `info` and `shrink` up to 50 MB | all |

---

## 9. Phased plan and effort

Effort is in developer-weeks for one developer working with coding agents, at the pace of recent
Tools releases. It includes tests and docs, but not the release train overhead.

### Phase 1: Tools' own traffic, shippable as 2027.1

| Work | Weeks |
|---|---:|
| `voltrus-session` crate: header, blocks, segments, checkpoints, footer, recovery, compaction, golden files, fuzzing of the reader | 2.0 |
| `vt-capture`: event tee in `Emitter` and `EngineHandle::send`, change detector with keyframes, ring buffer, redaction trait and test | 1.5 |
| Raw-byte hooks in `mt-modbus` (TCP and RTU) and `mt-s7`; serial chunks; anomaly windows | 1.0 |
| Viewer: filter tree, chips, toggles, timeline with density and markers, value-change table, point trend, "interpret as" | 2.5 |
| Record sheet, status bar state; flight-recorder triggers (exception, timeout, slow, reconnect, manual) and clips | 1.0 |
| Replay into the Modbus simulator (1×–60×, loop) | 0.5 |
| CSV export, Community/Pro gating, docs page, a voltrus.id page "record a Modbus session" | 0.5 |
| **Total** | **≈ 9** |

**Scope cut if 2027.1 is tight** (≈ 6.5 weeks):

- Ship recording, the viewer and CSV.
- Move replay and the value triggers to 2027.2.
- Keep the error, timeout and slow triggers: they are the Pro reason.

**Not in phase 1**: pcap import, pcapng export, live capture, OPC UA and MQTT raw frames.

**Scheduling risk**: the 90-day plan already holds the subscription, AI mapping, Windows and
CLI/MCP. Phase 1 fits 2027.1 only if 2027.1 ships about mid-March 2027, or if it follows the CLI
work (weeks 7 to 10), which it complements: `voltrus session` commands share the crate.

### Phase 2: pcap/pcapng import and export (2027.2)

| Work | Weeks |
|---|---:|
| `vt-pcap`: streaming reader (`pcap-parser`), `etherparse`, own TCP reassembly, flow table, generic flow stats | 1.5 |
| Decoders: Modbus TCP and RTU-over-TCP, S7comm, MQTT 3.1.1/5 + JSON + Sparkplug B | 2.0 |
| Decoders: OPC UA binary (None/Sign security; chunk reassembly), EtherNet/IP explicit and implicit, BACnet/IP | 3.0 |
| pcapng export with synthesised frames (`pcap-file`); `pktmon` recipe on Windows | 1.0 |
| Web tool "Shrink and read your industrial pcap" (`voltrus-session` + decoders in WASM, in the browser, nothing uploaded) | 1.5 |
| Re-measure ratios on two real anonymised client captures; publish them | 0.5 |
| **Total** | **≈ 9.5** |

### Phase 3: live passive capture (2027.3, direct-download builds only)

| Work | Weeks |
|---|---:|
| Live source on `pcap` (libpcap) feeding the phase 2 decoders in real time; capture filter generated from the device list | 1.5 |
| macOS `access_bpf` helper `.pkg` (signed and notarised), detection, uninstaller | 1.0 |
| Windows: Npcap detection and run-time loading, GPL additional permission, Npcap guidance; Linux `setcap` docs | 1.0 |
| RS-485 passive sniffing through a listen-only adapter (gap and CRC framing), Modbus RTU | 1.5 |
| Interface picker, SPAN/tap guidance, performance work for 100 Mbit mirror ports (decode off the UI thread, back-pressure, drop counters) | 1.0 |
| **Total** | **≈ 6** |

### Decisions (owner, 2026-12-04)

1. Community can import pcap/pcapng files up to 50 MB; larger files are Pro.
2. Community can open and view sessions that Pro users share.
3. The deadband ("ignore changes smaller than N counts") is **off by default**: sessions are lossless
   unless the user turns it on per point or per device, and the UI labels it lossy.

### Open items

1. **Validate the ratios in section 3 before quoting any of them publicly.** No real client captures
   are available for now. Instead, re-measure against simulated but realistic traffic:
   - generate it with Tools' own simulators, not the synthetic generator in `protocol-capture/gen.py`;
   - use realistic polling patterns: mixed poll rates, block reads and single-register reads,
     retries and timeouts;
   - add realistic noise: analog jitter, slow drifts, counters, step changes;
   - mix devices and protocols on one capture (Modbus TCP and RTU, S7, OPC UA, MQTT).

   If real anonymised captures turn up later, measure those too.
