# Voltrus public test servers

Public Modbus TCP, OPC UA and MQTT endpoints anyone can point a client at: live values from the
Voltrus demo water treatment plant (the one behind https://demo.voltrus.id), read-only, plus a
sandbox that takes writes and resets every five minutes. S7 and EtherNet/IP endpoints show the
demo's packaging line (line 2) instead, read-only with no sandbox. Documented for users at
https://voltrus.id/test-servers/.

| Protocol | Endpoint | Notes |
|---|---|---|
| Modbus TCP | `demo-modbus.voltrus.id:502` | any unit id |
| OPC UA | `opc.tcp://demo-opcua.voltrus.id:4840` | Anonymous or `demo` / `voltrus-demo`; None, Basic256Sha256 (Sign, SignAndEncrypt), Aes256Sha256RsaPss |
| MQTT | `mqtt://demo-mqtt.voltrus.id:1883` | anonymous; MQTT 3.1.1 and 5 |
| MQTT over WebSocket | `wss://demo-mqtt-ws.voltrus.id/mqtt` (port 443) | through Cloudflare |
| S7 (ISO-on-TCP) | `demo-s7.voltrus.id:102` | rack 0, slot 1 (any rack/slot answers); read-only |
| EtherNet/IP | `demo-enip.voltrus.id:44818` | Logix-style tags, route path none or `1,0`; read-only; UDP ListIdentity |

One binary (`voltrus-test-servers`, this crate) serves Modbus and OPC UA and feeds MQTT; a separate
mosquitto instance (`deploy/mosquitto.conf`) is the broker. Nothing a visitor writes reaches the
plant: the binary only reads it (Modbus FC03 on 127.0.0.1:5030, S7 Read Var on 127.0.0.1:5102/5103,
CIP Read Tag on 127.0.0.1:5144) and keeps its own sandbox and its own copies of the line 2 values.
The public S7 and EtherNet/IP ports never reach the plant simulator: they are admission proxies
to loopback servers (the Explorers' own S7 and EtherNet/IP simulators, `mt-s7` and `mt-enip`, in
read-only mode) that this binary updates once a second.

## Modbus TCP map

Holding registers (FC03) and input registers (FC04) read the same image; any unit id answers.

| Address | Content | Access |
|---|---|---|
| 0–93 | the 47 plant tags below, float32 big-endian (high word first), tag *n* at 2·*n* | read-only |
| 100 | heartbeat, uint16, +1 per second | read-only |
| 101 | seconds until the sandbox resets, uint16 | read-only |
| 102–103 | Unix time, uint32 (high word first) | read-only |
| 104 | 1 = values from the demo plant, 0 = built-in simulation | read-only |
| 200–246 | the plant tags as int16 × 10 (saturating), tag *n* at 200 + *n* | read-only |
| 1000–1099 | sandbox registers (FC06, FC16) | read/write, reset to 0 every 5 min |
| coils 0–63 | sandbox coils (FC01, FC05, FC15) | read/write, reset every 5 min |
| discrete inputs 0–19 | the plant's on/off tags in tag order (FC02) | read-only |

Other addresses below 1100 read as 0; 1100 and up, and any write outside the sandbox, answer
exception 02 (Illegal Data Address). FC43/14 (Read Device Identification) answers vendor
`Voltrus`, product code `VOLTRUS-TEST-SERVER` and the version.

## Plant tags

| # | Tag | Name | Unit |
|---|---|---|---|
| 0 | intake_flow | Raw Water Intake Flow FT-101 | m³/h |
| 1 | raw_tank_level | Raw Water Tank T-101 Level | % |
| 2 | p101a_run | Intake Pump P-101A Running | on/off |
| 3 | p101b_run | Intake Pump P-101B Running | on/off |
| 4 | p101b_fault | Intake Pump P-101B Trip | on/off |
| 5 | xv101_open | Intake Valve XV-101 Open | on/off |
| 6 | raw_turbidity | Raw Water Turbidity AT-102 | NTU |
| 7 | raw_ph | Raw Water pH AT-101 | pH |
| 8 | coag_dose | Coagulant Dose | mg/L |
| 9 | coag_pump_run | Coagulant Dosing Pump P-201 Running | on/off |
| 10 | coag_tank_level | Coagulant Tank T-201 Level | % |
| 11 | flash_mixer_run | Flash Mixer M-202 Running | on/off |
| 12 | floc_speed | Flocculator Speed | rpm |
| 13 | clarifier_turbidity | Settled Water Turbidity AT-203 | NTU |
| 14 | sludge_pump_run | Sludge Pump P-204 Running | on/off |
| 15–17 | filter1..3_headloss | Filter F-301..303 Headloss | m |
| 18–20 | filter1..3_turbidity | Filter F-301..303 Effluent Turbidity | NTU |
| 21–23 | filter1..3_backwash | Filter F-301..303 Backwash | on/off |
| 24 | backwash_pump_run | Backwash Pump P-310 Running | on/off |
| 25 | air_blower_run | Air Scour Blower B-311 Running | on/off |
| 26 | filtered_flow | Filtered Water Flow FT-320 | m³/h |
| 27 | fcv201_pos | Filter Effluent Valve FCV-320 Position | % |
| 28 | cl2_dose | Chlorine Dose | mg/L |
| 29 | cl2_pump_run | Hypochlorite Dosing Pump P-401 Running | on/off |
| 30 | clearwell_level | Clearwell T-401 Level | % |
| 31 | chlorine_residual | Free Chlorine Residual AT-402 | mg/L |
| 32 | treated_ph | Treated Water pH AT-403 | pH |
| 33 | treated_turbidity | Treated Water Turbidity AT-404 | NTU |
| 34–36 | p301a..c_run | High-Lift Pump P-501A..C Running | on/off |
| 37 | p301a_speed | P-501A VFD Speed | Hz |
| 38 | distribution_pressure | Distribution Pressure PT-501 | bar |
| 39 | output_flow | Treated Water Output FT-501 | m³/h |
| 40 | power_kw | Plant Power Demand | kW |
| 41 | energy_kwh | Energy Import | kWh |
| 42 | bus_voltage | MCC Bus Voltage | V |
| 43 | power_factor | Power Factor | |
| 44 | flash_mix_level | Flash Mix Tank T-202 Level | % |
| 45 | clarifier_rake_run | Clarifier Rake Drive Running | on/off |
| 46 | cl2_dose_sp | Chlorine Dose Setpoint | mg/L |

The source of truth is `TAGS` in `src/plant.rs`.

## S7 data blocks (line 2: filler, case packer, drive)

One CPU image with four DBs, big-endian as on a Siemens CPU (snap7: `db_read(1, 0, 80)`).
Mirrored from the demo plant's S7-1500 filler (DB1) and S7-1200 case packer (DB1, DB20).

| DB | Offset | Type | Content |
|---|---|---|---|
| DB1 (M1 filler) | 0.0 / 1.0 | BOOL | running / fault |
| | 2 | INT | stop code |
| | 4, 8 | REAL | speed (bottles/min), cycle time (ms) |
| | 12, 16 | DINT | good count, reject count |
| | 20, 24, 28, 32 | REAL | OEE, availability, performance, quality (%) |
| | 36 | REAL | downtime (min) |
| | 40, 44 | REAL | filler bowl level (%), product temperature (°C) |
| | 48, 52, 56, 60 | REAL | line OEE (%), line output, shift plan, line rate |
| | 64, 68, 72, 76 | REAL | downtime by cause (min): jam, material, flow, other |
| DB2 (M4 case packer) | 0–39 | | same layout as DB1 bytes 0–39 |
| DB20 (G120 drive) | 100.0 / 101.0 | BOOL | running / fault |
| | 102, 106, 110, 114, 118 | REAL | frequency (Hz), speed (rpm), current (A), torque (%), power (kW) |
| DB100 (status) | 0 | DINT | heartbeat, +1 per second |
| | 4 | DINT | Unix time |
| | 8.0 | BOOL | 1 = values from the demo plant |

Bytes outside the table read as 0. Other DBs answer item
return code 0x0A (object does not exist). Every write is refused: Write Var items answer 0x03
(access not allowed); PLC stop/start and block delete answer 0xD241. SZL reads (CPU identity) and
block listing work.

## EtherNet/IP tags (line 2: Omron capper)

Controller tags, read with CIP Read Tag (unconnected or over a Forward Open; Multiple Service
Packet and tag listing through the Symbol object work, so pycomm3's `LogixDriver` connects):

| Tag | Type | Content |
|---|---|---|
| Capper_Running, Capper_Fault | BOOL | |
| Capper_StopCode | INT | |
| Capper_Speed_bpm, Capper_CycleTime_ms | REAL | |
| Capper_GoodCount, Capper_RejectCount | DINT | |
| Capper_OEE, Capper_Availability, Capper_Performance, Capper_Quality | REAL | % |
| Capper_Downtime_min, Capper_CapTorque_Ncm | REAL | |
| Heartbeat, UnixTime | DINT | +1 per second; Unix time |
| Live | BOOL | 1 = values from the demo plant |

Write Tag answers status 0x0E (attribute not settable) for every tag, as does a write to the
output assembly. UDP ListIdentity on 44818 is answered at most once per address every 2 s and
20 times a second in total (it cannot be used to amplify traffic).

When the plant cannot be read the line 2 values stop changing and DB100.DBX8.0 / `Live` are 0.

## OPC UA address space

Namespace `urn:voltrus:demo` (index 2; prefer `nsu=urn:voltrus:demo;s=…`).

- `WTP` (WaterTreatmentPlant object) with folders Intake, Clarification, Filtration, Disinfection,
  Distribution, Electrical; each tag is `ns=2;s=WTP.<tag>`: Double (AnalogItemType with EURange
  and EngineeringUnits) or Boolean, read-only. Example: `ns=2;s=WTP.intake_flow`.
- `Status`: `ns=2;s=Status.Heartbeat` (UInt32), `Status.SandboxResetIn` (UInt32 s),
  `Status.PlantLive` (Boolean).
- `Sandbox` object: `Sandbox.Setpoint` (Double), `Sandbox.Enabled` (Boolean), `Sandbox.Counter`
  (Int32), `Sandbox.Text` (String), writable, reset every 5 minutes; methods `Sandbox.Add(a, b)`
  → sum (Doubles) and `Sandbox.Reset()`.
- Events: a BaseEventType on the Server object (i=2253) whenever intake pump P-101B trips
  (severity 700) or clears (300), roughly every five minutes.

## MQTT topics

QoS 0, nothing retained (`retain_available false`: a retained publish disconnects the client).

- `voltrus/demo/wtp/<tag>`: the value as text (`12.5`, `1`/`0`), every 2 s. Read-only.
- `voltrus/demo/wtp/state`: all tags as one JSON object with `ts` (Unix ms) and `live`.
- `voltrus/demo/status`: `{"heartbeat":…, "live":…, "sandbox_reset_in":…}`.
- `voltrus/demo/wtp/events`: P-101B trip and clear events as JSON.
- `sandbox/#`: publish and subscribe freely (max 8 KB per message).

## Limits

- Modbus: 64 connections in total, 4 per address, 30 new per address per minute; 20 requests/s per
  connection (bursts of 40; faster clients are slowed, not cut); 60 s idle timeout; 30 min per
  connection.
- OPC UA: 40 sessions and 40 connections in total, 3 per address, 20 new per address per minute;
  4 subscriptions per session, 200 monitored items per subscription, 250 ms minimum sampling and
  publishing; sessions time out after at most 10 minutes; 1 MB messages. No node management.
- S7 and EtherNet/IP: 48 connections each in total, 4 per address, 30 new per address per minute;
  30 min per connection. S7 PDU 480 bytes.
- MQTT: 200 connections per listener, 8 KB packets, 100 queued messages per client, no retained
  messages, no persistence.
- systemd: `voltrus-test-servers` MemoryMax 96M, CPUQuota 30%; `voltrus-demo-mqtt` MemoryMax 48M,
  CPUQuota 25%.

## Run and deploy

```sh
cargo run -p voltrus-test-servers -- --modbus 127.0.0.1:1502 --opcua 127.0.0.1:4840 \
  --opcua-host localhost --plant 127.0.0.1:5030
```

Add `--s7 127.0.0.1:1102 --enip 127.0.0.1:44818` (and `--line-filler/--line-packer/--line-capper`
for a plant simulator on other ports) to try S7 and EtherNet/IP locally. Without a plant at
`--plant` the values come from a built-in simulation (register 104 = 0,
`Status.PlantLive` = false). Options are listed at the top of `src/main.rs`.

Production runs on voltrus-vps (shared host). Build a static binary and copy it over:

```sh
cargo zigbuild --release -p voltrus-test-servers --target x86_64-unknown-linux-musl
scp target/x86_64-unknown-linux-musl/release/voltrus-test-servers voltrus-vps:/tmp/
ssh voltrus-vps 'sudo install -m 0755 /tmp/voltrus-test-servers /opt/voltrus-test-servers/ && sudo systemctl restart voltrus-test-servers'
```

`deploy/` holds the two systemd units, the mosquitto config and ACL. The feeder password is in
`/etc/voltrus-test-servers/mqtt-feeder.password` (root, 0600, passed with LoadCredential) and
hashed in `/etc/voltrus-test-servers/mqtt/passwd`. MQTT over WebSocket reaches mosquitto's
loopback listener (127.0.0.1:9002) through the host's cloudflared tunnel
(`demo-mqtt-ws.voltrus.id` rule in /etc/cloudflared/config.yml).
