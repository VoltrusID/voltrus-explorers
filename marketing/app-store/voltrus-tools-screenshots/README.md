# Voltrus Tools: Mac App Store screenshots for the next version

Draft, 28 Dec 2026. Not uploaded: App Store Connect refuses new screenshots while 1.6.1 waits for review, so these go
in with the next version. App id 6827042077, en-US, display type `APP_DESKTOP`.

Eight images (`01` to `08`, in store order), 2880 x 1800 RGB PNG without alpha, and `contact-sheet.png` with all eight.
`optional-can-simulator.png` is outside the set; it could follow 05.

## Version shown

The status bar says **1.6.3**, the version in `apps/voltrus-tools/Cargo.toml` on `main` (42e5a4f9) when they were taken.
No file names the next Mac App Store version. If it is not 1.6.3, bump the version, let `main`'s CI finish and make the
set again:

```bash
gh workflow run voltrus-tools-store-shots.yml   # works once this is on main; the images are the run's artifact
```

## Texts

| # | Scene | Old (1.6.1 listing) | New | Why |
|---|---|---|---|---|
| 1 | `welcome` | Fourteen industrial protocols. / One native Mac window, with a demo for each. | **Fifteen** industrial protocols. / One native Mac window. **Connect, simulate or run a demo.** | `Protocol::ALL` has 15 since IPC-CFX (the Historian, a database client, is not counted). The per-protocol demos are Pro. |
| 2 | `points-client` (was `points`) | Free Modbus, MQTT and OPC UA clients. / Live points, raw words and traffic. No account, no time limit. | (same) / Live points, **trends and raw traffic**. No account, no time limit. | Raw words are not in this picture. The old scene also showed a simulator, which is Pro: now only the free client, points and trend. |
| 3 | `trend` | Live trends. / Multi-series charts that scroll at your display's refresh rate. | (same) | True: the chart redraws every display frame. |
| 4 | `s7-plc` | Siemens S7, EtherNet/IP, DNP3, BACnet. / Pro adds every protocol and a simulator for each. | (same) / Pro adds **the other protocols, and simulators to test against.** | Bluetooth LE has no simulator, and three clients are free. |
| 5 | `can-inspector` | New: CAN bus. / SLCAN and gs_usb adapters, DBC decoding and a virtual bus. Beta. | CAN bus, decoded with your DBC. / J1939 engine data by name and unit, with the raw frame beside it. | See [voltrus-tools-can](../voltrus-tools-can/README.md). |
| 6 | `opcua-points` | OPC UA, browsed and monitored. / Endpoint discovery, secure sign-in, subscriptions and writes. | (same) | True. |
| 7 | `mqtt-inspector` (was `mqtt-points`) | MQTT and Sparkplug B. / Wildcard subscriptions, JSON values and a broker simulator. | (same) / Wildcard subscriptions, JSON values and, **in Pro**, a broker simulator. | Simulators are Pro. The new scene shows full names and a decoded message. |
| 8 | `palette` | Everything a keystroke away. / Connections, actions and demos in one command palette. | (same) | True. |

The order stays multi-protocol first, in line with [the 4.3 reply](../voltrus-tools-4.3-reply.md).

## How they are made

`shots.tsv` has the scenes and texts. `capture.sh` runs each `--demo` scene of `main`'s CI app bundle on a virtual Retina
display of the CI runner (`virtual-display.m`; private macOS API, never part of the app), in a window of 1200 x 684
points. `compose.sh` puts the captures, pixel for pixel, in the frame (`frame.html`, Inter). The window is wider than
the old 1024 points, which cut off names and pane headers.

`points-client` is not a `--demo` scene: a second copy of the app runs the simulator, and `client-workspace.py` writes a
saved workspace with only the client for the copy in the picture.

Everything shown is demo data on 127.0.0.1. "SMA STP 60-US-10" is the app's inverter template, a real product name that
was already in the listing.
