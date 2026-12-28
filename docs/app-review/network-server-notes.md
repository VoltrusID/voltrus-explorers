# App Review notes: `com.apple.security.network.server`

App Review's automated check rejects a Mac app under guideline 2.4.5 when it has `network.server` "without matching
functionality" (S7 Explorer 1.0 and Voltrus Tools 1.0.0, 2026-12). Every app below keeps the entitlement because it
really listens: a built-in simulator, slave, outstation, broker or server that the user starts by hand.

**Before every Mac App Store submission** of one of these apps, paste its note at the top of App Store Connect ›
the version › App Review Information › Notes (keep any other notes below it). If Apple already rejected the build
under 2.4.5, send the same text as the Resolution Center reply. The release workflow does not write review notes,
so this is a manual step (see [docs/release.md](../release.md#running-a-release)).

Checked against the code on 2026-12-10. If a default port, a button or a menu changes, update the note here.

## Which apps listen

| App | On the Mac App Store | Listens? | What listens (default port, default address) |
| --- | --- | --- | --- |
| Voltrus Tools | yes | yes | Simulators the user starts: Modbus TCP slave 5020, OPC UA server 4840, MQTT broker 1883, NATS server 4222, S7 server 102, EtherNet/IP adapter 44818 (TCP and UDP), DNP3 outstation 20000, MTConnect agent 5100 and SHDR 7878, FANUC FOCAS 8193, SECS/GEM HSMS 5600, IPC-CFX 5673, all on 127.0.0.1 by default; BACnet device on UDP 47808, 127.0.0.1 by default. BACnet and EtherNet/IP discovery receive broadcast replies |
| Modbus Poll | yes | yes | Slave mode: Modbus TCP server, port 5020, 0.0.0.0 |
| BACnet Explorer | yes | yes | Device simulator, UDP 47808 (falls back to a free port), 127.0.0.1 unless "Let other computers connect" is ticked (ticked by default on iPhone and iPad); the COV listener (trend view) receives notifications on UDP 47808 |
| DNP3 Explorer | yes | yes | Outstation mode: DNP3 TCP server, port 20000, 0.0.0.0 |
| EtherNet/IP Explorer | yes | yes | Adapter mode simulator: TCP and UDP 44818, 127.0.0.1 unless "Let other computers connect" is ticked; implicit I/O receives on UDP 2222 |
| S7 Explorer | yes (new record) | yes | Simulator: S7 TCP server, port 1102 by default (102 can be chosen), 0.0.0.0 |
| OPC UA Explorer | no (direct download) | yes | Server mode: OPC UA server, port 4840 |
| MQTT Explorer | no (direct download) | yes | Broker mode: MQTT broker, port 1883, 0.0.0.0 |
| NATS Explorer | no (direct download) | yes | Server mode: embedded NATS server, port 4222, 0.0.0.0 |
| IEC 104 Explorer | no (not released yet) | yes | Simulator mode: controlled station, TCP 2404, 0.0.0.0 |
| MC & FINS Explorer | no (direct download) | yes | Built-in PLC simulator: MC protocol 5000 and FINS 9600 |
| CNC Explorer | no (direct download) | yes | MTConnect agent simulator 5050 (SHDR 7878) and FANUC CNC simulator 8193, 0.0.0.0 |
| SECS/GEM Explorer | no (direct download) | yes | Equipment simulator in passive HSMS mode, port 5000 |
| Voltrus PLC | no (direct download) | **no** | Nothing in the app binds a listening socket (the S7 servers in its code are tests only; scanning uses outgoing connections). The entitlement can go when it is next built for the App Store |
| Voltrus HMI | no | **no** | Only outgoing HTTP (deploying to an ESP32 or RPi5); entitlement removed in 1.0.2 |
| EtherCAT Explorer | no (raw Ethernet, unsandboxed) | **no** | Raw Ethernet through BPF, no sockets that listen; entitlement removed in 1.1.1 |

## Notes to paste

The notes are plain text for App Store Connect (under 4000 characters each).

### Voltrus Tools

```text
About com.apple.security.network.server: Voltrus Tools includes simulators of industrial devices (Modbus TCP slave, OPC UA server, MQTT broker, NATS server, S7 PLC, EtherNet/IP adapter, DNP3 outstation, BACnet device, MTConnect agent, FANUC CNC, SECS/GEM equipment, IPC-CFX). A simulator opens a listening port only when the user starts it, and by default it listens on 127.0.0.1 so only this Mac can connect; the user can choose a LAN address so that HMIs, SCADA or PLC software on the local network can connect to the simulated device. Nothing listens when the app starts, and no simulator is reachable from the internet.

To see it: start the free trial, then click "Try demo" on the welcome screen. It starts a Modbus TCP slave (port 5020), an OPC UA server (port 4840) and an MQTT broker (port 1883), all on 127.0.0.1, and connects the app's own clients to them; the values update live. A single simulator can also be started with File > New Simulator… (Shift-Command-N). BACnet and EtherNet/IP discovery also receive broadcast replies from devices on the local network. Outgoing connections to real devices use com.apple.security.network.client.
```

### Modbus Poll

```text
About com.apple.security.network.server: Modbus Poll has two modes. Master connects to Modbus devices (network.client). Slave runs a Modbus TCP server on this Mac that simulates a device, so that PLCs, HMIs, SCADA or another copy of Modbus Poll on the local network can connect to it and read or write its registers. It listens only after the user starts it, on TCP port 5020 by default (the user can change the port); nothing listens at launch and nothing is exposed to the internet.

To see it: in the sidebar, set Mode to "Slave", keep the TCP port 5020, and click "Start server". The log shows "Slave TCP server (unit 1) started on port 5020". Then switch Mode to "Master", connect to 127.0.0.1 port 5020 and read the registers.
```

### BACnet Explorer

```text
About com.apple.security.network.server: BACnet/IP runs over UDP, and BACnet Explorer receives on UDP port 47808 (the standard BACnet port) in two cases, both started by the user: (1) the device simulator, which makes this Mac appear as a BACnet device; it answers this Mac only until the user ticks "Let other computers connect", which lets building-automation software on the local network discover and read it, and (2) the change-of-value listener used by the trend view, which receives notifications that BACnet devices send to the app. Nothing listens at launch and nothing is exposed to the internet.

To see it: in the sidebar's "Simulation" section (a Pro feature), pick a template (for example an air handling unit), keep port 47808 and click "Start simulation". The log shows "Simulation started ... UDP 47808", and the app offers to connect to the simulated device at 127.0.0.1.
```

### DNP3 Explorer

```text
About com.apple.security.network.server: DNP3 Explorer can act as a DNP3 outstation (the device side of the protocol), so that a SCADA master or another copy of the app on the local network can connect to it and poll simulated points. It listens only after the user starts it, on TCP port 20000 (the standard DNP3 port; the user can change it). Nothing listens at launch and nothing is exposed to the internet. Connecting to real outstations uses network.client.

To see it: in the sidebar, set the mode to "Outstation" (a Pro feature), keep TCP port 20000 in the "Server" section, and click "Start server". Then switch to "Master" and connect to 127.0.0.1 port 20000 to read the simulated points.
```

### EtherNet/IP Explorer

```text
About com.apple.security.network.server: EtherNet/IP Explorer can simulate an EtherNet/IP device ("Adapter" mode), so that PLCs, HMIs, scanners or another copy of the app on the local network can find it and read or write its tags. The simulator listens only after the user starts it, on TCP and UDP port 44818 (the standard EtherNet/IP port; the user can change it), and answers this Mac only until the user ticks "Let other computers connect". For implicit I/O as a scanner, the app also receives the device's cyclic data on UDP port 2222, and device discovery receives broadcast replies. Nothing listens at launch and nothing is exposed to the internet.

To see it: in the sidebar, set Mode to "Adapter" (a Pro feature), keep TCP port 44818 in the "Simulator" section, pick a template and click "Start simulator". Then switch to "Scanner" and connect to 127.0.0.1 to browse the simulated tags.
```

### S7 Explorer

```text
About com.apple.security.network.server: S7 Explorer includes a built-in Siemens S7 PLC simulator. It listens on a TCP port (1102 by default; the user can choose 102, the standard S7 port) so that S7 clients on the local network, such as HMIs, SCADA or a second copy of the app, can connect to it and read or write the simulated tags. It listens only after the user starts it; nothing listens at launch and nothing is exposed to the internet. Outgoing connections to real PLCs use network.client.

To see it: open "Simulator" in the sidebar (a Pro feature), pick a template, keep port 1102 and click "Start server". The log shows "Simulator listening on 0.0.0.0:1102". The app then offers to connect to 127.0.0.1:1102, rack 0, slot 0.
```

### Direct-download apps (if they return to the Mac App Store)

```text
OPC UA Explorer: Server mode runs an OPC UA server (port 4840) that OPC UA clients on the local network can browse; started by the user from the "Server" mode, nothing listens at launch.
MQTT Explorer: Broker mode runs an MQTT broker (port 1883) for devices and clients on the local network; started with "Broker" mode, nothing listens at launch.
NATS Explorer: Server mode runs an embedded NATS server (port 4222) for local clients; started from the "Server" mode's "Embedded server" section.
IEC 104 Explorer: Simulator mode runs a controlled station (TCP 2404) that SCADA masters on the local network can connect to; started from the "Simulated station" section.
MC & FINS Explorer: the built-in PLC simulator serves MELSEC MC (port 5000) and OMRON FINS (port 9600) clients on the local network; started by the user.
CNC Explorer: the "Agent simulator" serves MTConnect over HTTP (port 5050, SHDR 7878) and the "CNC simulator" serves FANUC FOCAS (port 8193); both started by the user.
SECS/GEM Explorer: the "Equipment simulator" in passive HSMS mode listens on port 5000 for a host on the local network; started by the user.
```
