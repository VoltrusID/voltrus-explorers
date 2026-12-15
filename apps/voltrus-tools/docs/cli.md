# Command-line tool and MCP server

`voltrus` is Voltrus Tools without the window: it reads, watches, scans and
simulates industrial devices from a terminal or a script, and serves the
same reads to AI agents (Claude Desktop, Claude Code, Cursor, VS Code) as a
local [MCP](https://modelcontextprotocol.io) server. It runs the app's
engine (`vt-engine`), so values, types, word orders and simulators are the
app's own. The crate is `crates/vt-cli`.

- **Pro.** The command-line tool and the MCP server are part of Voltrus
  Tools Pro. See [Licence](#licence).
- **Writes need you.** `voltrus write` prints exactly what it will send and
  sends only with `--yes`. The MCP server never writes to a device: an
  agent gets a command for you to check and run.
- **It reads your saved connections.** `voltrus` can use the connections you
  saved in Voltrus Tools, by name. It never changes them.

## Install

| Platform | Where `voltrus` is |
| --- | --- |
| macOS (download from voltrus.id) | Inside the app: `/Applications/Voltrus Tools.app/Contents/MacOS/voltrus`. **Voltrus Tools ▸ Install Command-Line Tool…** links it into `/usr/local/bin` (macOS asks for your password). |
| macOS (Mac App Store) | Not included: a sandboxed App Store app can't install a command-line tool. Download Voltrus Tools from voltrus.id for `voltrus`; it counts Pro from your Voltrus account (sign in there too), and reads the downloaded app's saved connections, not the App Store copy's. |
| Windows (Microsoft Store / MSIX) | `voltrus` works in any terminal once the app is installed (an app execution alias). |
| Windows (unpackaged exe) | `voltrus.exe` next to `voltrus-tools.exe`; add that folder to `PATH`. |
| From source | `cargo build --release -p vt-cli` in `apps/voltrus-tools` (everything unlocked, as source builds of the app are). |

Check it:

```console
$ voltrus licence
Licence: Pro until 6 Dec 2027
Command-line tool and MCP server: included
```

## Commands

Every command takes `-o table|json|ndjson|csv` (a table on a terminal, JSON
when piped; endless output switches JSON to NDJSON) and `--timeout <ms>`
(5000 by default; OPC UA gets at least 15 s to connect).

Addresses are 0-based protocol addresses: `--hr 0` is 40001.

### Read

```sh
# Modbus TCP: five float32 values from holding registers 3000-3009
voltrus read modbus tcp://192.168.1.10:502 --unit 1 --hr 3000..3010 --type f32 --order abcd

# Ranges: 3000 (one value), 3000..3010 (end excluded), 3000..=3009, 3000+5 (five values)
voltrus read modbus 192.168.1.10 --ir 0+8 --coil 0..16 --di 100

# Modbus RTU on a USB-RS485 adapter
voltrus read modbus "rtu:///dev/ttyUSB0?baud=19200&parity=E&stop=1" --unit 7 --hr 0..10

# Every second until Ctrl-C, as CSV
voltrus read modbus 192.168.1.10 --hr 3000+2 --type f32 --watch --interval 1000 -o csv > log.csv

# OPC UA variables (anonymous; --user with VOLTRUS_PASSWORD in the environment signs in)
voltrus read opcua opc.tcp://plc:4840 --node "ns=2;s=Line1.Temperature" --node i=2258

# Siemens S7 tags (the type after : is optional)
voltrus read s7 192.168.0.1 --rack 0 --slot 1 --tag DB1.DBD0 --tag MW20:int --tag I0.3

# A connection saved in Voltrus Tools, by name or id: all its points, or some
voltrus read connection "Boiler PLC"
voltrus read connection "Boiler PLC" --point Setpoint --samples 5
```

`--type` is `u16`, `i16`, `i32`, `f32` or `f64`; `--order` is `abcd`
(big-endian), `cdab` (word swap) or `badc` (byte swap); `--scale 0.1`
scales register values. Repeat with `--samples N`, or `--watch` until
Ctrl-C.

Output columns: time, name, address (Modicon for Modbus), type, value (a
number, a boolean, or empty/`null` when the reading is bad), text (a
multi-state value's name), unit, quality and the raw words in hex.

### Browse, subscribe, scan

```sh
voltrus browse opcua opc.tcp://plc:4840                     # children of Objects
voltrus browse opcua opc.tcp://plc:4840 --node "ns=2;s=Line1"
voltrus subscribe mqtt broker.local --topic "plant/#" --count 20
voltrus subscribe mqtt mqtts://broker.example:8883 --user me   # password in VOLTRUS_PASSWORD
voltrus scan bacnet                                          # Who-Is broadcast on 47808
voltrus scan enip --target 10.0.0.20 --no-broadcast          # ListIdentity to one device
```

MQTT payloads are shown as the app's traffic view shows them (long payloads
are shortened).

OPC UA node arguments (`--node`, `read`, `browse`) take a node id as the
server prints it (`ns=2;s=Line1.Temp`), an id by namespace URI
(`nsu=urn:example:plant;s=Line1.Temp`) or a browse path from the Objects
folder (`/2:Plant/2:Line1/2:Temp` or
`/{urn:example:plant}Plant/{urn:example:plant}Line1/{urn:example:plant}Temp`).
See [OPC UA inventory and addresses](opcua-inventory.md).

### OPC UA inventory

```sh
voltrus opcua inventory opc.tcp://10.0.0.5:4840 -o plant.csv
voltrus opcua inventory opc.tcp://10.0.0.5:4840 -o plant.json --max-depth 8 --max-nodes 20000
voltrus opcua inventory opc.tcp://10.0.0.5:4840 -o line1.csv --root "/{urn:example:plant}Plant/{urn:example:plant}Line1"
voltrus opcua inventory opc.tcp://10.0.0.5:4840 -o plant.csv --user operator \
  --policy Basic256Sha256 --mode SignAndEncrypt          # password in VOLTRUS_PASSWORD
```

Walks the address space from the Objects folder (Browse, BrowseNext and
batched Reads only: no writes, no subscriptions) and writes one row per node
to the file. Here `-o` is the file; `--format csv|json` picks its format,
otherwise the extension does (`.json` is JSON, anything else CSV). Progress
goes to standard error (`-q` for none), a summary to standard output, and
Ctrl-C stops without writing a file. **Free in every licence**: it is meant
for a PC inside a plant network running the portable zip or the AppImage,
which often cannot reach the internet to start the trial. The columns and
the JSON are in [OPC UA inventory and addresses](opcua-inventory.md).

### Drawings

```sh
voltrus drawings read Lab.qet                       # QElectroTech project
voltrus drawings read PLC_data.aml --format csv     # EPLAN AutomationML AR APC
voltrus drawings read DEMO01.DWG DEMO04.DWG         # AutoCAD Electrical sheets, read together
voltrus drawings drift Lab.qet --plc "PLC tags.xlsx" --differences
```

`read` prints the PLC I/O points a drawing export gives (tag, type, address,
description, sheet, device and terminal); warnings go to standard error. It
reads EPLAN PLC data and assignment lists (CSV, text, SDF, AutomationML),
AutoCAD Electrical PLC I/O spreadsheets and reports (CSV, XLSX, XLS) and
drawings (DWG, DXF), QElectroTech projects and Siemens PLC tag tables (XML,
XLSX or CSV export). **Free in every licence**, like the inventory. `drift`
compares them with a PLC tag table file, matched by address then by name, and
exits with code 4 when anything differs (Pro). See
[Drawing I/O lists and PLC drift](drawings.md).

### Simulators

```sh
voltrus sim list
voltrus sim modbus --template pm5560 --port 5020    # Ctrl-C to stop
voltrus sim opcua --port 4840
voltrus sim mqtt --port 1883 --template sma-inverter --prefix plant/inverter
voltrus sim s7 --port 1102
```

They listen on 127.0.0.1 unless you pass `--bind 0.0.0.0`.

### Demo

```sh
voltrus demo                                   # live watch list until Ctrl-C
voltrus demo --points modbus-point-list.csv    # your register page's point list as the PLC
voltrus demo --seconds 60 --report line3.html  # stop after a minute, save the watch list
voltrus demo --until-live -o json              # stop once every watched point is good
voltrus demo --fault-after 20 --stale 10       # the scripted fault sooner, flagged sooner
voltrus demo --no-fault                        # every watched point keeps updating
```

The app's "Try demo" from a terminal: a Modbus TCP PLC simulated from a
point list in the register page's format (`modbus-point-list.csv`; a
built-in line 3 PLC without `--points`), the OPC UA plant server, an MQTT
broker publishing a gateway's topics and an S7 packaging line (leave it out
with `--no-s7`), all on 127.0.0.1 and on free ports, with a client of each.
It prints the watch list (value, quality, last change in UTC, min and max;
"Stale since" after `--stale` seconds without an update) every `--refresh`
milliseconds, and stops every session it started on Ctrl-C or after
`--seconds`. `--report` saves the watch list on exit: `.csv` as CSV, any
other name as the self-contained HTML report.

The demo has a scripted fault, so there is something to find: `--fault-after`
seconds after the start (60 by default) the MQTT gateway stops publishing
`line3/gateway/ac_power` while its other topics and the other protocols keep
flowing, and `--stale` seconds later only that row turns "Stale since". The
demo says so at the start ("Scripted fault: the MQTT gateway stops at HH:MM
UTC"), when it fires, above every watch list it prints (`fault` in JSON) and
in the report. `--no-fault` runs without it.

`voltrus demo` is free in every licence, like the app's "Try demo": it
only talks to the simulators it starts on this computer.

### Saved connections

```sh
voltrus connections list
```

Names, protocols and addresses of the connections saved in Voltrus Tools.
`voltrus` reads `workspace.json` and, when a connection needs its password,
the system's vault (the Keychain may ask once whether `voltrus` may read it).
It never writes either, and leaves a damaged `workspace.json` for the app to
repair.

### Write

```sh
voltrus write modbus 192.168.1.10 --unit 1 --hr 200 --type f32 --value 55.5
voltrus write modbus 192.168.1.10 --coil 12 --value 1 --yes
voltrus write opcua opc.tcp://plc:4840 --node "ns=2;s=Line1.Setpoint" --value 72.5 --yes
voltrus write s7 192.168.0.1 --tag DB1.DBD4 --value 12.5 --yes
voltrus write connection "Boiler PLC" --point Setpoint --value 42 --yes
```

Without `--yes` it prints what it would send and exits with code 2:

```text
This will write:
  Device:  Modbus TCP 192.168.1.10:502, unit 1
  Point:   HR 200 (40201), Float32, order abcd
  Value:   55.5 → registers 425E 0000
Nothing was sent. Run it again with --yes to write.
```

With `--yes` it connects, reads the point's current value, writes and waits
for the device to confirm. `write connection` connects first in both cases,
to show the point and its current value.

Every write is logged (see [Log](#log)).

### Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Done |
| 1 | The device, the network or the output failed (the reason is on stderr) |
| 2 | Wrong arguments, or a write without `--yes` |
| 3 | The licence doesn't include the command-line tool |
| 4 | `voltrus drawings drift`: the drawing and the PLC differ |

## MCP server for AI agents

```sh
voltrus mcp                                   # stdio, for agents that start it
voltrus mcp --http 127.0.0.1:8765             # streamable HTTP at http://127.0.0.1:8765/mcp
voltrus mcp --allow 192.168.1.10:502          # also an address that isn't a saved connection
voltrus mcp --allow-scan                      # let the agent scan the network
```

### Tools

| Tool | What it does | Class |
| --- | --- | --- |
| `list_connections` | Saved connections: id, name, protocol, role. No hosts, no passwords. | read |
| `get_connection` | What a saved connection reads (blocks, tags, nodes, topics). No host. | read |
| `read_points` | Read a saved connection's points once. | read |
| `read_modbus` | Read registers or bits from a saved Modbus connection's device or an allowed address. | read |
| `read_opcua` | Read OPC UA variables by node id. | read |
| `browse_opcua` | One level of an OPC UA address space. | read |
| `read_s7` | Read S7 tags. | read |
| `read_mqtt` | Listen to a broker for a few seconds. | read |
| `list_templates` | The simulators' device templates. | read |
| `start_simulator`, `list_simulators`, `stop_simulator` | Simulators on 127.0.0.1, stopped with the server. | local |
| `scan_network` | BACnet Who-Is or EtherNet/IP ListIdentity, only with `--allow-scan`. | network |
| `prepare_write` | Returns the `voltrus write connection …` command for you to run. Sends nothing. | none |

### Safety

The rules are the AI assistant's ([ai-assistant.md](ai-assistant.md#safety-enforced-in-code)),
enforced in `vt-cli/src/mcp`:

- **No device writes.** No tool writes a register, publishes, calls a
  method or sends bytes. `prepare_write` gives the agent a command to show
  you; `voltrus write connection` then shows the point and its current value
  and writes only with `--yes`.
- **Approved addresses only.** An agent reads saved connections (by name),
  addresses you pass with `--allow`, and simulators it started. Any other
  address is refused with what you can do about it. Saved connections are
  listed without their hosts.
- **No scans** unless you start the server with `--allow-scan`; otherwise
  the agent is told the `voltrus scan …` command to suggest to you.
- **Simulators** listen on 127.0.0.1 only, at most 8 at a time.
- **HTTP** listens on loopback only and refuses requests from web pages of
  other origins.
- **Every tool call is logged.**

### Client setup

Use the full path where `voltrus` isn't on `PATH` (for example
`/Applications/Voltrus Tools.app/Contents/MacOS/voltrus`).

**Claude Desktop** (`claude_desktop_config.json`: Settings ▸ Developer ▸ Edit Config):

```json
{
  "mcpServers": {
    "voltrus": {
      "command": "/usr/local/bin/voltrus",
      "args": ["mcp"]
    }
  }
}
```

**Claude Code**:

```sh
claude mcp add voltrus -- voltrus mcp
```

**Cursor** (`~/.cursor/mcp.json`, or `.cursor/mcp.json` in a project):

```json
{
  "mcpServers": {
    "voltrus": {
      "command": "voltrus",
      "args": ["mcp", "--allow", "192.168.1.10:502"]
    }
  }
}
```

**VS Code** (`.vscode/mcp.json`, or **MCP: Add Server…**):

```json
{
  "servers": {
    "voltrus": {
      "type": "stdio",
      "command": "voltrus",
      "args": ["mcp"]
    }
  }
}
```

**Over HTTP** (start `voltrus mcp --http 127.0.0.1:8765` yourself):

```json
{
  "servers": {
    "voltrus": { "type": "http", "url": "http://127.0.0.1:8765/mcp" }
  }
}
```

On Windows the command is `voltrus` (MSIX) or the full path to
`voltrus.exe`.

## Licence

`voltrus` reads the licence Voltrus Tools keeps on this computer, without
the app running and without changing it: `licence.json` beside the
workspace, the trial's marks (Keychain, Credential Manager), the signed-in
Voltrus account and a legacy licence key (`vt-store/src/local.rs`).

| Licence | Command-line tool and MCP server |
| --- | --- |
| 14-day trial, Pro, Team seat, fallback licence, one-time unlock | Everything |
| Community (trial not started or ended) | Only `voltrus licence`, `voltrus demo`, `voltrus opcua inventory`, `voltrus drawings read` and `--help`; the rest exits with code 3 and says how to upgrade |
| Source build | Everything |

Sign in and start the trial or subscribe in the app; `voltrus` follows at
its next run. The rule is one function, `vt-cli/src/gate.rs`. Its
`COMMUNITY_TASTE` switch, off today, would let Community read Modbus, MQTT
and OPC UA devices and list saved connections from the command line (the
protocols that are free in the app), but not write, scan, simulate or serve
MCP.

## Log

Writes (sent and failed) and every MCP tool call go to
`<data dir>/Voltrus Tools/cli/YYYY-MM-DD.jsonl`, one JSON object per line:
time, origin (`cli` or `mcp`), action, target, details and outcome. It stays
on this computer.

## Not yet

- Historian reads (the historian is behind a build feature until it ships).
- Text values (OPC UA strings and dates, MQTT text payloads) read as bad
  numbers in `read`; `subscribe mqtt` shows MQTT text.
- The other protocols read through saved connections (`read connection`)
  but have no command of their own yet.
