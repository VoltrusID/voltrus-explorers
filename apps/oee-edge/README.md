# oee-edge

Reads run, shot, reject and fault signals from PLCs and sends them to
[Voltrus OEE Line](https://oee.voltrus.id/line/) as ingest events. One small binary for a plant PC,
a Raspberry Pi or a gateway. The same binary feeds the cloud (`https://oee.voltrus.id`) and a
self-hosted OEE Line (your server's address, or its MQTT broker).

| Protocol | Device `protocol` | Tag `address` |
|---|---|---|
| Modbus TCP | `modbus_tcp` | `hr:100`, `ir:5`, `coil:3`, `di:7` (0-based), `type`: `uint16` (default), `int16`, `uint32`, `int32`, `float32` |
| Modbus RTU | `modbus_rtu` | as Modbus TCP |
| Siemens S7 | `s7` | `DB10.DBX0.0`, `DB10.DBD2`, `M10.0`, `I0.1`, `MW20` (TIA Portal notation) |
| EtherNet/IP (Logix) | `enip` | tag name, `type`: `bool`, `int`, `dint` (default), `real`, ... |
| OPC UA | `opcua` | node id, e.g. `ns=3;s="DB_OEE"."Shots"` |

The protocol code is the `mt-*` crates of this repository (`mt-modbus`, `mt-s7`, `mt-enip`, `mt-opcua`).
Mitsubishi MC and Omron FINS are not wired in yet.

## What it sends

For each machine, on every poll:

- **Run signal** (`run`): true or false, from a bit or a word (`above`, `equals`, `invert`).
- **Shot counter** (`shots_total`): the PLC's running total of machine cycles. OEE Line multiplies by
  the cavities of the loaded job (or the machine's), and turns totals into counts, counter resets included.
- **Reject counter** (`reject_total`): rejected parts out of that output.
- **Fault** (`state: "down"` + `reason`): a fault word mapped to OEE Line reason codes; 0 = no fault.
  While a fault is active the run signal is held back; when it clears, the run signal follows.

An event goes out when something changes, and as a heartbeat with every value every `heartbeat_sec`
(and at start). Each event has a `uid`, so a resend is ignored by OEE Line. The ingest contract is in
`voltrus-oee-line/docs/api.md`, "HTTP ingest".

**Delivery.** `output.kind: http` posts up to 200 events per request to `<url>/line/api/ingest` with the
ingest key (Setup, Connect a PLC). `output.kind: mqtt` publishes each event to
`voltrus/oee/<machine>/event` (QoS 1) for a self-hosted OEE Line that subscribes (`MQTT_URL` there).

**Outbox.** Events wait in memory, in order, while OEE Line or the broker cannot be reached, and are
retried with backoff (0.5 s doubling to 30 s; 5 min after 401/402/403, so a wrong key does not hammer the
server). The outbox holds `outbox.max_events` (default 50 000); when full the oldest go first. Nothing
survives a restart. Neither loses parts: counters are totals, and the first reading after a start is a
full report.

## Configure

`oee-edge.example.yaml` is a complete example: two injection moulding machines on a Modbus TCP PLC (run
coil, 32-bit shot and reject counters, alarm word mapped to reasons; a state word where 3 = automatic)
and a press on an S7-1200. The parts in short:

```yaml
output: { kind: http, url: https://oee.voltrus.id, api_key: vlk_... }
heartbeat_sec: 60
devices:
  - { name: moulding-plc, protocol: modbus_tcp, host: 192.168.10.20, unit_id: 1 }
machines:
  - code: IMM-01                     # the machine code in OEE Line
    device: moulding-plc
    poll_ms: 500
    run: { address: "coil:0" }
    shots_total: { address: "hr:100", type: uint32 }
    reject_total: { address: "hr:102", type: uint32 }
    fault: { address: "hr:110", reasons: { "12": breakdown, "31": material }, other: breakdown }
```

Check the addresses before running: `oee-edge --config oee-edge.yaml --check` connects to every device,
reads every machine once and prints the values.

## Run

Linux builds for x86_64 and ARM64 are on the GitHub Releases page (`oee-edge-v<version>`, made by
`.github/workflows/release-oee-edge.yml`). Or build it:

```
cargo build --release -p oee-edge          # target/release/oee-edge
oee-edge --config /etc/oee-edge.yaml       # RUST_LOG=debug for more detail
```

As a service: `deploy/oee-edge.service` (systemd; the header says how to install it).

## Test

`cargo test -p oee-edge`: unit tests for change detection, fault mapping, counters, the outbox and tag
parsing, and an end-to-end test where an `mt-modbus` slave stands in for the PLC and a small HTTP server
for OEE Line (its first answer is 503, so the retry and the order are checked).
