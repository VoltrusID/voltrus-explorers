# Voltrus Tools

Industrial protocol tools in one native window, built with Rust and
[GPUI](https://gpui.rs) (Zed's GPU UI framework). Every frame is drawn on the
GPU, so live trends scroll at your display's refresh rate.

It shares the protocol crates in [`../../crates`](../../crates) with the
standalone Tauri apps in this repository.

## What it does

- **Modbus master**, TCP or RTU: register blocks of any area and type, word
  order, polling with automatic reconnect, writes to coils and holding
  registers, latency and error counters.
- **AI register mapping** (Pro, with a Voltrus sign-in): name a Modbus
  device and AI finds its register map in the manual; you review every block
  and where it came from before it is added. **Find register map…** is in a
  Modbus device's points toolbar and editor (which suggests it while the
  connection has no blocks), the **New connection** menu and the palette
  (**Map registers with AI…**). Community and the trial see it with a Pro
  badge, a lapsed subscription with "Renew to use", Pro from the App Store
  before signing in with "Sign in to use".
- **Modbus simulator**: serves a device template (SMA inverter, Schneider
  PM5560, Endress+Hauser flowmeter, ABB analyser, Emerson Daniel flow
  computer, Raritan PDU) or a plain register image of up to 2000 registers,
  over TCP or as a Modbus RTU slave on a real serial port (a USB-RS485
  adapter on the bus a PLC or HMI polls: port, baud, parity, stop bits and
  unit ID). Template values drift realistically; a value set from the app or
  written by any master is held until released. On RTU it frames by length
  and CRC with the 3.5-character silence as the frame boundary, answers only
  its unit (broadcast writes are applied, other units' requests and replies
  are passed over), waits t3.5 before replying and ignores an adapter's echo;
  the traffic view shows every frame on the line in hex.
- **MQTT client** (on `mt-mqtt`): host and port, client id, username and
  password, TLS against the system's trust store, keep-alive, wildcard
  subscriptions with QoS. Every concrete topic becomes a point: a number,
  true/false, each numeric field of a JSON payload (or only the one at a JSON
  path such as `phases[0].v`), or each Sparkplug B metric with its unit (a
  missed birth is re-requested). Raw messages go to traffic, broker events to
  the log; the inspector shows the last message and publishes any payload with
  QoS and retain, and writing a point publishes to its topic.
- **MQTT broker simulator**: a broker on this computer that publishes a
  device template as retained numbers at `<prefix>/<value>`, a JSON nameplate
  at `<prefix>/status` and optionally a Sparkplug B edge node. A number
  published to a value's topic (or `<topic>/set`) by any client is held.
- **BACnet/IP client**: a device picker that sends Who-Is (broadcast on the
  BACnet port, and directed at an address and at the simulators on this
  computer) and lists the devices that answer with their instance, vendor and
  address. The client reads the device's object list and shows every analog,
  binary and multi-state input, output and value with its object name and
  units, subscribes to change-of-value notifications where the device takes
  them and polls the rest with ReadPropertyMultiple (ReadProperty for devices
  without it). A fault status flag marks the value bad; alarm and override
  flags are logged. Writes are WriteProperty commands at the connection's
  priority, and **Relinquish** writes NULL to give the command up. The local
  address and UDP port are configurable (0.0.0.0:47808 to receive
  broadcasts).
- **BACnet device simulator**: plays an air handler, a chiller or a VAV box
  on any UDP port, on this computer only or on the network. It answers Who-Is, ReadProperty(Multiple), WriteProperty
  with a 16-level priority array, and SubscribeCOV. A value set from the app
  or commanded by any client is held until released or relinquished.
- **OPC UA client**: GetEndpoints lists the security policies, modes and
  sign-in a server offers; connect with None, Basic256Sha256 or the Aes
  policies (Sign or Sign & Encrypt), anonymously, with a user name or with an
  X.509 user certificate chosen in an open panel. An address-space browser
  beside the points reads the tree a level at a time and walks it from the
  keyboard (↑↓ move, →← open and close, Enter adds a variable, ⌘⇧B jumps in);
  the inspector shows a picked node's attributes and calls methods with typed
  arguments. Variables are monitored in one subscription with the publishing
  and sampling intervals you set, keep their units, and take typed writes
  (Boolean, integers, floats, text, times); OPC UA statuses and source times
  ride with each value.
- **OPC UA server simulator**: a process plant (batch reactor, steam boiler,
  utilities) with units, ranges and the StartBatch and ResetAlarms methods,
  on None, Basic256Sha256 and Aes256 RsaPss endpoints, for anonymous clients,
  a user and a generated user certificate. Writes from any client hold a
  measured value or change a setpoint.
- **DNP3 master** (on `mt-dnp3`): TCP to an outstation with its link
  addresses; an integrity poll on connect and every integrity period, class
  1-3 event polls between them, and class polls, time sync, counter freeze
  and warm or cold restart on demand (inspector or palette). Every point the
  outstation reports is listed (binary and double-bit inputs, binary outputs,
  counters, analog inputs and outputs), named ones first; its flags decide
  its quality (offline, restart, comm lost, over range read bad) and the
  inspector shows them with the object variation and the last event's time
  stamp. Binary events are logged as a sequence of events. Outputs take CROBs
  (latch, pulse, trip, close) or analog output blocks by select-before-operate
  or direct operate, and the outstation's echo decides success. The master
  acts on the internal indications: it writes the time when asked, clears a
  restart and polls everything again, and recovers from an event overflow.
- **DNP3 outstation simulator**: plays a 13.8 kV feeder, a transformer bay or
  a solar plant on any TCP port, for any master. Values move, every change is
  a time-stamped event, outputs answer select-before-operate and direct
  operate, and inputs follow them (trip the breaker and its status opens, the
  currents fall to zero, the energy counter stops). A point can be taken
  offline (COMM_LOST); inputs set from the app are held until released.
- **EtherNet/IP client** (on `mt-enip`): a device picker that sends
  ListIdentity (broadcast, and directed at an address and at the simulators
  on this computer) and lists each device once with its product, vendor,
  device type, revision and serial number. Logix tags are read by name
  (`Program:Main.Speed`, `Recipe[3]`, `Status.5`) in Multiple_Service_Packet
  batches, with their type as the controller reports it; a tag the controller
  refuses costs only its own point. Any CIP attribute is a point too, e.g.
  `@0x04/100/3+4:REAL` for a REAL at byte 4 of input assembly 100. With no
  points the client browses every controller and program tag (arrays by their
  first elements, structures by their members). Writes go to tags by name and
  to attributes with Set_Attribute_Single, range-checked against the type. An
  optional route path (`1,0`) reaches a ControlLogix through its Ethernet
  module. The points table shows each tag's program (or `Ctrl`) and the
  inspector its whole address. The inspector sends any explicit message
  (service, class, instance, attribute, data) and shows the reply as hex and
  as the values it may hold.
- **EtherNet/IP adapter simulator**: plays a motor drive, a tank farm or a
  packaging line on any port, as a Logix-style target: tag browse, Read/Write
  Tag, the Identity object, input assembly 100 (every tag's value) and output
  assembly 150, Forward_Open and class 1 I/O, and ListIdentity on the same UDP
  port. A value set from the app or written by any client is held until
  released.
- **Serial monitor** (on `mt-serial`): a port picker that lists USB, Bluetooth
  and built-in ports and updates as devices come and go (the same picker fills
  a Modbus RTU master's port), baud with presets, 5 to 8 data bits, parity,
  stop bits and RTS/CTS or XON/XOFF flow control. A missing or busy port is
  retried every second, so a device plugged in later is picked up. The
  terminal shows what crosses the port as text lines (CR, LF or CR LF;
  control bytes as ␂-style pictures) or a hex dump, with timestamps, pause and
  clear. The send bar sends text (with `\r`, `\n`, `\xNN` escapes and the
  connection's line ending) or hex, keeps a history (↑ ↓), and runs saved
  macros (⌃1 … ⌃9, the inspector or ⌘K). **Log to file…** writes every byte in
  and out to a CSV file you pick. Received lines become points that trend:
  `name=value` pairs with their units, CSV columns (named by a header line or
  the form), or a regular expression's capture groups. Modbus RTU stays a
  Modbus connection: **Poll as Modbus RTU** carries the port settings over.
- **Serial device simulator**: plays any device template on a virtual serial
  port (a pseudo-terminal with a stable link in the temporary folder; on
  Windows an in-app port, or a com0com COM port, see
  [docs/windows.md](docs/windows.md#serial-simulator-and-demo)),
  printing its drifting values as `key=value` or CSV lines. It answers
  `HELP`, `READ`, `SET <name> <value>` (held until `RELEASE`) and
  `RATE <ms>`; a value set from the app is held too. A device that speaks
  Modbus RTU on a real port is the Modbus simulator's RTU option.
- **CAN client** (on `mt-can`): watches a CAN or CAN FD bus through an SLCAN
  adapter on a serial port (CANable, CANUSB, USBtin), a gs_usb/candleLight USB
  adapter (driven from user space, no driver needed) or, on Linux, a SocketCAN
  interface; the picker lists what is plugged in and updates as adapters come
  and go. Bit rate from 10 kbit/s to 1 Mbit/s, a CAN FD data rate of 2 or
  5 Mbit/s, and listen-only mode (no acknowledging or sending). A missing or
  unplugged adapter is retried. With a DBC file each signal becomes a point,
  named and with its unit, as its message first arrives (multiplexed signals
  as their page does, J1939 messages by parameter group); without one each
  identifier is a point whose value is how many frames a second it arrives
  (it falls when the identifier goes quiet), with its last data, DLC and
  period in the inspector. The traffic view is the frame trace: time,
  direction, identifier, 11 or 29-bit, FD, DLC, the DBC message and the data
  bytes. The inspector's **Send** card sends any frame (hex identifier, hex
  data, 29-bit, CAN FD) or a DBC message from `Signal=value` pairs, with the
  DBC's commands one click away; writing a signal point encodes its message
  (the other signals keep their last values) and sends it.
- **CAN bus simulator** (`mt-can`'s): plays a diesel genset on a virtual bus
  inside the app, or on a real bus through an SLCAN or gs_usb adapter (bit
  rate and CAN FD data rate selectable) or, on Linux, a SocketCAN interface:
  a J1939 engine ECU (EEC1, ET1, oil pressure, engine hours, DM1), a
  generator controller, a cooling pump drive, a CANopen I/O node with
  heartbeat and SDO answers, OBD-II answers on 7E8 and a 64-byte CAN FD
  battery pack frame (on an adapter only with a CAN FD data rate). Its DBC is
  bundled, so a client decodes it in one click. Its controls (engine running,
  throttle, breaker, pump, a coolant fault, message rate, the FD frame) act at
  once, and `ThrottleCommand` or `PumpCommand` frames from a client or a real
  node move it too; its traffic view shows every frame it sends and receives.
  On a real bus it is a node like any ECU: never listen-only, so it
  acknowledges frames; a missing or unplugged adapter is retried and the
  controls carry over.
- **Siemens S7 client** (on `mt-s7`, ISO-on-TCP): host and port, rack and
  slot (with S7-1200/1500, S7-300 and S7-400 presets) and the PDU size to
  ask for. Tags are addresses as engineers write them (`DB1.DBD0`,
  `DB1.DBX4.0`, `MW20`, `I0.3`, `QB2`, `T5`, `C10`, `%`-prefixed or German
  `E`/`A`/`Z` too), validated as you type, read as Bool, Byte, Word, Int,
  DWord, DInt, Real, String, Timer (ms) or Counter, packed into as few
  requests as the negotiated PDU allows. A tag the CPU refuses (a missing DB)
  goes bad on its own and is logged; the rest keep reading. Writes are checked
  against the type before they go out. The **PLC** view (⌘5) shows the CPU's
  identity (module, order number, firmware, serial, station), its operating
  mode, the diagnostic buffer newest first and every block by type; ⌘R reads
  it again.
- **S7 PLC simulator** (`mt-s7`'s server): plays an S7-1500 motor drive, an
  S7-300 reactor or an S7-1200 packaging line on any TCP port, with data
  blocks, inputs, outputs, markers, timers, counters and strings, a CPU
  identity, diagnostic buffer and block list. A value set from the app or
  written by any client is held until released.
- **NATS client** (on `mt-nats`, the official `async-nats` client): host and
  port, TLS against the built-in web trust roots, and a token, user and
  password, user NKey seed or `.creds` file (chosen in an open panel and kept
  with the connection). Subscriptions take `*` and `>` wildcards and an
  optional queue group; every concrete subject becomes a point (a number,
  true/false, each numeric field of a JSON message or only the one at a JSON
  path), with its unit when the message has a `Unit` header. The inspector
  publishes any payload with headers, sends a request and shows the reply
  with its round trip, and browses JetStream: streams with their subjects,
  size and sequences, each stream's consumers and newest messages, and a
  fetch (with acknowledgement) from a pull consumer. Writing a point
  publishes to its subject. A dropped connection is retried and reported.
- **NATS server simulator**: `mt-nats`'s embedded server (core protocol,
  wildcards, queue groups, user/password login and an in-memory JetStream) on
  any port, publishing a device template at `<prefix>.<value>` with a JSON
  nameplate at `<prefix>.status`, all kept in a JetStream stream with a
  durable consumer. A service on it answers requests: `<prefix>.get` with
  every value, `<prefix>.<value>.set` takes a value and holds it.
- **Bluetooth LE client** (on `mt-ble`): a scan that lists advertising
  peripherals with their signal (dBm and bars), advertised services,
  manufacturer and service data and transmit power. Connecting browses the
  GATT services and makes every characteristic a point, named by its
  Bluetooth SIG number: readable ones are read and re-read, notifying and
  indicating ones subscribed. Standard characteristics decode themselves
  (heart rate, battery, temperature and IEEE 11073 thermometer readings,
  humidity, pressure, elevation, device information text); any other can be
  decoded as an integer or float of any width and byte order at an offset
  with a scale, as UTF-8 or as hex, and the choice is kept with the
  connection. The inspector shows the service, UUID and properties, reads
  on demand, turns notifications on and off, and writes a number in the
  characteristic's layout or raw bytes or text. A lost link reconnects.
  A **Simulated** adapter (a heart rate monitor, an environment sensor with a
  writable setpoint and a UART that echoes, and a beacon) runs the same
  session without hardware. The app asks for Bluetooth access the first time
  it scans.
- **MTConnect client** (on `mt-mtconnect`): the agent's address (a bare host
  and port is taken as `http://`) and optionally one device. The probe turns
  every data item of every device into a point, named by its component path
  (`Axes/X/Xact`), with its type, sub-type and unit; the live stream (the
  agent's `multipart` stream, polling `/sample` when it does not stream) keeps
  them current. Samples are numbers, events are numbers or text (shown in the
  value column and the inspector), conditions are Normal, Warning or Fault with
  the controller's code and message, and `UNAVAILABLE` is shown as such rather
  than as an error. An agent restart (a new instance id) probes again and an
  `OUT_OF_RANGE` stream resynchronises from `current`; both are logged. The
  traffic view lists the requests and the sequence numbers of each document,
  and the log the assets the agent holds. An agent is read-only.
- **MTConnect agent simulator** (`mt-mtconnect`'s): plays a 3-axis machining
  centre or a 2-axis lathe behind `/probe`, `/current`, `/sample` and
  `/assets` on any port (default 5100: macOS's AirPlay Receiver holds 5000),
  and optionally an SHDR adapter port that streams the same observations.
  Samples can be forced to a value (and held until released), conditions
  raised (2 warning, 3 fault) and cleared (1), and the emergency stop pressed.
- **FANUC CNC client** (beta, on `focas-proto`): FOCAS/Ethernet on port 8193,
  for FANUC CNCs. Points are the controller's identity, mode, run state,
  motion, cycle, emergency and alarm flags, feed rate, spindle speed, running
  program, sequence number, executing block, alarm messages, four positions
  per axis (absolute, machine, relative, distance to go) and the macro
  variables you list (`500, 501` or `500-503`), which can be written from the
  inspector. A refused item goes bad on its own and is logged; the rest keep
  reading, and a lost link reconnects. The crate has been tested only against
  its simulator and a third-party client, not a real controller, so the
  connection is labelled Beta in the app; please report your controller model
  to support@voltrus.id. The traffic view describes each exchange (no wire
  bytes) because the session does not record frames; `focas-proto` can, and
  CNC Explorer's Save capture uses it for field tests.
- **FANUC CNC simulator** (`focas-proto`'s): plays a 31i-B or 0i-F mill running a
  demo program. Its control points act as an operator would: cycle start and
  hold, emergency stop, a P/S 100 alarm, and the part counter.
- **Historian** (on `mt-historian`): reads stored tag history, read-only,
  from the Ignition SQL historian (8.1 and 8.3) on PostgreSQL, SQL Server or
  MySQL / MariaDB, or from TimescaleDB / PostgreSQL tables you map (narrow or
  wide), or a built-in demo historian. A tag picker (search, folder tree,
  retired tags) beside the picked tags' latest values; a trend over any range
  (presets, a custom range, Follow, a cursor, drag to zoom) with a table of
  raw rows or steps below; compare with a live point of any open connection
  (scale, offset, tolerance, max and mean |Δ|, stored changes, lag); CSV
  export and saved tag sets. Every SQL statement shows in the traffic view.
  Community reads 3 tags at a time from the last 7 days; Pro lifts both and
  adds export, compare and tag sets. SQL logins only (no Windows auth yet).
- **SECS/GEM host** (beta, on `mt-secsgem`): the GEM host of semiconductor
  and electronics equipment over HSMS (TCP, default port 5000, any device id).
  It selects the session, establishes communications (S1F13) and names the
  status variables (S1F11) and equipment constants (S2F29); every status
  variable becomes a read-only point and every numeric equipment constant a
  writable one, written with S2F15 (a value outside the equipment's range is
  refused with the range, and a constant the equipment locks says so). You can
  limit the ids read (`10, 11` or `1001-1005`). Listing collection event ids
  defines a report of the status variables, links it to them and enables
  them; alarm reports (S5F3) are enabled by default. S6F11 event reports and
  S5F1 alarms go to the log, and the traffic view shows every HSMS message in
  both directions as SML with its name (`S6F11 Event report`). An id the
  equipment cannot provide reads as bad and is logged; a lost link
  reconnects. The crate's host and simulator have been cross-checked in both
  directions against two open-source stacks, secsgem (Python) and
  secs4java8 (Java), in CI (`crates/mt-secsgem/interop/`), not against real
  equipment or a commercial host, so the connection is labelled Beta in the
  app; please report your equipment model to support@voltrus.id.
- **SECS/GEM equipment simulator** (`mt-secsgem`'s): plays a wafer processing
  chamber on any port (default 5600: macOS's AirPlay Receiver holds 5000), for
  any GEM host. Its control points act as an operator would: start, stop,
  pause and resume the process, take the equipment on or offline and into
  remote control, and raise or clear its three alarms; its five equipment
  constants are set the way an operator sets them at the tool. It can keep
  processing wafers on its own, and sends the events and alarms a host has
  enabled.
- **IPC-CFX client** (on `mt-cfx`): IPC-2591 Connected Factory Exchange, the
  JSON messages electronics assembly equipment (placers, ovens, inspection,
  test) publishes over AMQP 1.0. Connect to a broker (RabbitMQ, ActiveMQ
  Artemis, Azure Service Bus…) or straight to an endpoint, `amqp://` or
  `amqps://` (the built-in web roots, a CA certificate you add, or any
  certificate for a lab broker), with a user name and password (SASL PLAIN),
  with a client certificate (mutual TLS, SASL EXTERNAL: a PEM certificate and
  key, an encrypted PKCS#8 key with its password, or a .p12 / .pfx bundle; the
  key stays in the system's password vault) or anonymously, and receive from any addresses (`/queues/cfx`, topics, an
  endpoint's own source). The **Line** view (⌘5) lists every message newest
  first with its envelope, its JSON and every problem with the JSON path it is
  at, each an error (the official SDK could not read it, or it means nothing:
  a null GUID, a state CFX does not define), a warning (read, but not as
  meant: a time without an offset, a field name in another case, a unit count
  that disagrees with the units) or a note; a filter keeps only the problems.
  Above it, each station heard from has its SEMI E10 state, open faults, work
  completed and failed, last cycle and a simple OEE (availability × performance
  × quality, from the messages' own time stamps; performance against an ideal
  cycle you set or the fastest seen), and each station is also seven points to
  trend. The inspector sends GetEndpointInformation, AreYouThere and
  IdentifyUnits point to point the way the SDK does, to where the endpoint said
  it takes requests. Nineteen message types are checked field by field
  (states, faults, work, units processed, materials installed, identifiers,
  endpoint connected and shutting down, heartbeat, the requests and their
  responses); any other CFX message is shown as is. Messages are read and
  written exactly as the SDK (CFX 2.1) does, gzip included, checked both ways
  against the SDK in CI (`crates/mt-cfx/interop`).
- **IPC-CFX line simulator**: an SMT line (a placer, a reflow oven and an AOI
  with a barcode reader) served as CFX endpoints on any port (default 5673),
  anonymous or with a user and password, over plain AMQP or AMQPS. With TLS
  it makes a CA of its own (fingerprint shown, CA saved to a file on request;
  a client added next to it, or any connection through TLS › Trust a
  simulator, trusts it) or takes your own certificate, and it can require
  client certificates from its CA or one you add, signing those clients in as
  the certificate's subject. Boards flow through it at the takt
  you set; the placer installs materials and runs low on a feeder now and
  then, the oven jams its conveyor, the AOI reads each board's barcode and
  fails a share of them. Its controls stop the line, raise a fault on any
  station, set the AOI's fail rate and the placer's drift, and send one broken
  message to see what validation reports. It answers GetEndpointInformation
  (full endpoint information), AreYouThere and IdentifyUnits, and
  NotSupportedResponse to anything else, as the SDK does.
- **Live points**: every value with its Modicon address, name, unit, type, raw
  words and a sparkline of the last minute. Clients of a simulated template
  get its register names and units. Columns drop out as a pane narrows.
- **Trends**: multi-series charts of the points you pick, 30 s to 15 min.
  Series of very different size (watts beside hertz) get stacked lanes, each
  with its own scale.
- **Traffic and log**: a master's requests and responses with their payload
  words, a BACnet client's requests, answers and COV notifications, an
  EtherNet/IP client's frames by service and tag, the requests a simulator
  receives, and every connect, failure and external
  words, a BACnet client's requests, answers and COV notifications, an S7
  client's and simulator's PDUs with their addresses and item results, the
  requests a simulator receives, and every connect, failure and external
  write. Both follow new entries until you scroll back or pause.
- **Drawing I/O lists**: open the PLC I/O list of electrical drawings (EPLAN
  PLC data and assignment lists, AutoCAD Electrical spreadsheets, reports and
  DWG/DXF drawings, QElectroTech projects, AutomationML, Siemens PLC tag
  tables) and see each point with its sheet and terminal. Pro compares it with
  a connection's tags, live, or a PLC tag table: names and addresses that
  drifted, points the PLC lacks, I/O tags no drawing shows. See
  [docs/drawings.md](docs/drawings.md).
- **Tabs and splits**: watch a device and its simulator side by side, or two
  views of one session. Layout and connections are restored on launch.
- **Command palette** (⌘K) and 492 colour schemes with live preview. Search
  matches words: every word typed has to start a word of the command (or its
  keywords), so "ai" finds **Map registers with AI…** first.

- **Command-line tool and MCP server** (Pro): `voltrus read modbus
  tcp://plc:502 --hr 3000..3010 --type f32`, OPC UA, S7 and saved
  connections, `subscribe mqtt`, BACnet and EtherNet/IP scans, simulators,
  writes that print what they send and need `--yes`, and table, JSON or CSV
  output. `voltrus mcp` lets Claude, Cursor or VS Code read your saved
  devices: never a write, never an address you didn't save or allow
  ([docs/cli.md](docs/cli.md)).

Every protocol in this repository is ported: Modbus, MQTT, BACnet, DNP3,
EtherNet/IP, serial, CAN, S7, NATS, Bluetooth LE, OPC UA, MTConnect, FANUC
CNCs, SECS/GEM equipment and IPC-CFX
(fifteen), each plugged into the same engine and views
([how](docs/architecture.md#adding-a-protocol)). FANUC and FOCAS are trademarks
of FANUC CORPORATION, MTConnect is a registered trademark of AMT, SECS/GEM,
SECS-II and HSMS are SEMI standards, and IPC-CFX (IPC-2591) is an IPC
standard; Voltrus Tools is independent of all four and not certified by SEMI
or IPC.

## Try it

Start the app and press **Start demo plant**: a simulated inverter opens next
to a client polling it (each protocol on the welcome screen has its own
**Demo**). Or run a fixed scenario without touching your saved workspace:

```bash
cargo run -p vt-app --release -- --demo points   # welcome, points, trend, traffic,
                                                 # simulator, editor, palette, light,
                                                 # mqtt-points, mqtt-trend, mqtt-traffic,
                                                 # mqtt-inspector, mqtt-editor
                                                 # bacnet-points, bacnet-trend,
                                                 # bacnet-traffic, bacnet-discover,
                                                 # opcua-points, opcua-trend,
                                                 # opcua-method, opcua-editor,
                                                 # bacnet-command, dnp3-points,
                                                 # dnp3-trend, dnp3-traffic,
                                                 # dnp3-control, dnp3-station,
                                                 # dnp3-editor, enip-points,
                                                 # enip-trend, enip-traffic,
                                                 # enip-discover, enip-message,
                                                 # serial-terminal,
                                                 # serial-hex, serial-trend,
                                                 # serial-points, serial-editor,
                                                 # serial-simulator, s7-points, s7-trend,
                                                 # s7-traffic, s7-plc, s7-write, s7-editor,
                                                 # nats-points,
                                                 # nats-trend, nats-traffic,
                                                 # nats-inspector, nats-jetstream,
                                                 # nats-editor, ble-points,
                                                 # ble-trend, ble-scan,
                                                 # ble-inspector, can-points,
                                                 # can-trend, can-traffic,
                                                 # can-inspector, can-editor,
                                                 # cfx-line, cfx-request,
                                                 # cfx-invalid, cfx-trend, cfx-editor,
                                                 # cfx-tls, cfx-tls-editor, cfx-cert-editor,
                                                 # new-simulator-small (960 × 600),
                                                 # new-connection-ai, settings, about,
                                                 # ai-community, ai-pro, palette-ai
```

Demo scenarios use the dark house theme (`light` the light one) whatever the
system appearance, so screenshots are comparable.

## Shortcuts

Voltrus Tools has one window, so its "new" commands are about tabs and
connections. One model, the same in the menu bar, the buttons' tooltips and
the palette:

| Keys | Command | Also |
| --- | --- | --- |
| ⌘T | **New Tab**: pick a saved connection to open, or start a new one or a demo | File menu; the **+** at the end of the tab strip |
| ⌘N | **New Connection…**: pick the protocol of a new client | File menu; the **+** beside *Devices* |
| ⇧⌘N | **New Simulator…**: pick the protocol of a new simulator | File menu; the **+** beside *Simulators* |
| ⌘K (or ⇧⌘P) | **Command Palette**: every command and connection | View menu; *Search or run* at the top of the sidebar |
| ⌘, | **Settings…**: appearance, usage ping, account, data folder | App menu |
| ⌘M | Minimize (macOS) | Window menu, with Zoom |

| Keys | Action |
| --- | --- |
| ⌘Enter | Connect or disconnect the focused pane |
| ⌘1 … ⌘4 | Points, trend, traffic, log |
| ⌘5 / ⌘R | Device view (an S7 client's PLC) / read it again |
| ⌘D / ⇧⌘D | Split right / down |
| ⌘W | Close pane |
| ⌘B / ⌘I | Sidebar / inspector |
| ⌃Tab / ⌃⇧Tab (or ⇧⌘] / ⇧⌘[) | Next / previous tab |
| ↑ ↓ | Move through points |
| ⌘L | Type in a serial pane's send bar |
| ↑ ↓ (send bar) | Walk the sends history |
| ⌃1 … ⌃9 (send bar) | Send a macro |

In every text field: ⌥← ⌥→ move by word and ⌘← ⌘→ to the start or end
(add ⇧ to select), ⌥⌫ or ⌃⌫ deletes the word before the caret, ⌥⌦ the word
after it, ⌘⌫ everything before it, ⌘A selects all. Words stop at dots and
colons (`127.0.0.1`, `host:port`); in a password field the word keys act on
the whole field. On Windows and Linux: Ctrl+← Ctrl+→ by word,
Ctrl+Backspace and Ctrl+Delete delete a word, Home and End.

Double-clicking the title bar (the empty end of the tab strip, or the
sidebar's header) does what System Settings › Desktop & Dock › "Double-click
a window's title bar to" says on macOS (zoom unless set otherwise), and
maximises or restores on Windows and Linux.

On Windows and Linux, Ctrl takes ⌘'s place (Ctrl+T, Ctrl+K, Ctrl+Shift+D…);
there is no menu bar, so the palette lists the app menu's commands
(Settings, About, Quit).

## Build

GitHub Actions lints and tests every pull request that touches the app or a
protocol crate it links, and builds, bundles and screenshots it on main, on
pull requests labelled `full-ci` and on those that change its packaging or
screenshot scripts
([workflow](../../.github/workflows/voltrus-tools.yml), called by `ci.yml`):
download `voltrus-tools-macos-arm64` and the screenshots from the run.

Locally (needs a few GB for GPUI's build):

```bash
cd apps/voltrus-tools
cargo test --workspace
cargo build --release -p vt-app
scripts/bundle-macos.sh target/release/voltrus-tools dist
```

Linux needs the usual GPUI libraries (`libxkbcommon`, `libwayland`, `libvulkan`,
`libfontconfig`), `libudev` for serial ports and `libdbus-1` for Bluetooth.
A gs_usb CAN adapter needs read-write access to its USB device (a udev rule).

Windows builds with the same commands (CI: the `windows` job). What differs
there (the serial simulator, gs_usb and WinUSB, Credential Manager, the
firewall) is in [docs/windows.md](docs/windows.md).

macOS only lets an app with a Bluetooth usage description use the radio:
try Bluetooth LE on real peripherals from the bundle (`dist/Voltrus Tools.app`),
not `cargo run`. The sandboxed build needs the `com.apple.security.device.bluetooth`
entitlement.

Built from source, every tool is unlocked. The sold builds (direct download,
`--features license`, and Mac App Store, `--features store`) are a free
download: Community (the Modbus, MQTT and OPC UA clients, and a historian
viewer: 3 tags, the last 7 days) is free for good,
and Voltrus Tools Pro, a monthly or yearly subscription that comes with a
Voltrus account, adds every simulator and protocol, with a 14-day free trial.
Unlocks bought before keep working. How it is licensed, sandboxed, built and
uploaded is in [docs/release.md](docs/release.md).

Architecture: [docs/architecture.md](docs/architecture.md). Third-party
notices: [NOTICE.md](NOTICE.md).
