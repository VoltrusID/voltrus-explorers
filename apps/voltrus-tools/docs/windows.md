# Voltrus Tools on Windows

What works differently on Windows than on macOS, and what each difference
means for users and for the Microsoft Store build. CI builds and tests the
Windows flavour on `windows-latest` with `--features vt-app/license` (see
`.github/workflows/voltrus-tools.yml`).

MSIX packaging, the `voltrus-voltrus-tools://` deep link (the direct download's; only the Mac App Store build
uses `voltrus-tools-mas://`), single instance,
the title bar, fonts and DPI are milestone W2 and are not covered here.

## Parity with macOS

| Area | macOS | Windows | Status |
| --- | --- | --- | --- |
| Serial monitor, real ports | `/dev/cu.*` through `serialport` | `COMn` through `serialport` | Same code (W1) |
| Serial device simulator and "Start the serial demo" | Pseudo-terminal with a stable link in the temporary folder; other programs can open it | In-app virtual port `virtual:<alias>`, shown in the port picker as "Virtual port"; a simulator named after a COM port plays on that port (com0com) | Fixed: [Serial](#serial-simulator-and-demo) |
| CAN over SLCAN | USB CDC, no driver | USB CDC (`usbser.sys`, built in), no driver | Same; SLCAN stays the default adapter |
| CAN over gs_usb (candleLight) | IOKit, no driver | WinUSB; candleLight firmware asks Windows for it | Fixed messages, untested on hardware: [gs_usb](#usb-can-adapters-gs_usb) |
| SocketCAN | Hidden (Linux only) | Hidden (Linux only) | The adapter picker says so on both |
| Trial marks, licence key, Voltrus sign-in | Keychain | Credential Manager | Fixed: [Licence store](#licence-store) |
| Sign-in to the Voltrus account | `ASWebAuthenticationSession` sheet | System browser, back through the `voltrus-voltrus-tools://` link | Needs W2's URL scheme registration |
| Bluetooth LE | CoreBluetooth; macOS asks for Bluetooth access | WinRT through `btleplug`; the first radio Windows reports | Messages say where to turn Bluetooth on; see [Bluetooth](#bluetooth-le) |
| File dialogs (OPC UA certificates, NATS `.creds`, DBC files, serial logs) | `NSOpenPanel` / `NSSavePanel` through GPUI | Common Item Dialog through GPUI | Same code; check by hand once (see the CANable checklist) |
| App data (workspace, `licence.json`, OPC UA PKI) | `~/Library/Application Support/Voltrus Tools` (inside the container in the App Store build) | `%APPDATA%\Voltrus Tools` (MSIX redirects it to the package's `LocalCache\Roaming`) | Same code (`dirs::data_dir`); see [App data](#app-data) |
| Simulators' listen address | `127.0.0.1` by default | `127.0.0.1` by default | Same; BACnet and EtherNet/IP discovery bind every interface: see [Firewall](#windows-firewall) |
| Unsigned build | Gatekeeper | SmartScreen and Defender | See [SmartScreen](#smartscreen-and-defender) |
| Keyboard shortcuts | ⌘ | Ctrl (same keys) | Bindings were already Ctrl; hints now say `Ctrl+K`, `Ctrl+Shift+D`, `Ctrl+1` |
| App menu (About, Voltrus Tools Pro…, Choose Theme…, Quit) | Menu bar | No menu bar | About, Voltrus Tools Pro… and Quit are in the command palette (Ctrl+K); Choose Theme… already was. File, View and Session items all have palette entries and shortcuts |
| Wording | "this Mac" | "this computer" | Fixed in licence, BLE and port messages |
| Binding ports below 1024 | Allowed | Allowed (a port Hyper-V or WSL reserved is refused: `netsh int ipv4 show excludedportrange protocol=tcp`) | Error text no longer says "This Mac" |

## Serial simulator and demo

Windows has no pseudo-terminals, so the serial device simulator can't create
a port other programs open, as it does on macOS and Linux. On Windows:

- By default a simulator plays on an **in-app virtual port** named
  `virtual:<port name>` (for example `virtual:voltrus-serial-1`). Monitors
  in Voltrus Tools open it like a device: it is listed in the port picker as
  "Virtual port" while the simulator runs, a monitor waits for it while the
  simulator is stopped, and a second monitor is refused while one has it
  open, as Windows refuses a second open of a COM port. "Start the serial
  demo" uses one and works without any setup.
- To reach a simulator from **another program** (a terminal, a SCADA
  driver), install [com0com](https://sourceforge.net/projects/com0com/), a
  signed driver that creates pairs of connected virtual COM ports. Create a
  pair, for example `COM10` and `COM11` (in the com0com setup program, tick
  "use Ports class" so the names are plain `COMn`). Give the simulator the
  port name `COM10`: it then plays on `COM10` itself, and the other program
  opens `COM11`. No monitor is added beside it; open `COM11` in a monitor to
  watch it from Voltrus Tools.
- To test a Voltrus Tools **monitor** against another program that plays a
  device, use the same kind of pair: the program opens one end, the monitor
  the other.

The in-app port lives in `vt-engine/src/serial/in_app.rs`. Its tests run on
every OS, and the engine's serial session tests run the device and monitor
over it on Windows CI.

## USB CAN adapters (gs_usb)

Voltrus Tools drives candleLight adapters (CANable or CANable 2 with
candleLight firmware, candleLight, CANtact, Geschwister Schneider) from user
space through `nusb`, which on Windows talks to the device through
**WinUSB**.

- **candleLight firmware installs WinUSB by itself.** It answers Windows'
  Microsoft OS 1.0 descriptor request (`MSFT100`) with the compatible ID
  `WINUSB` for interface 0 (CAN) and interface 1 (DFU), and a
  `DeviceInterfaceGUIDs` property. Checked in
  [candle-usb/candleLight_fw](https://github.com/candle-usb/candleLight_fw)
  `src/usbd_gs_can.c`: present in the `v1.0`, `v2.0` and current sources,
  so any candleLight release does this, not only 2.0 and later. Windows 8
  and later bind WinUSB on first plug-in without a driver install.
- **When it doesn't work** (a clone with other firmware, or a driver someone
  installed by hand), the adapter picker labels the adapter "needs the
  WinUSB driver", and connecting says so with a link here. Fix it with
  [Zadig](https://zadig.akeo.ie/): Options › List All Devices, pick the
  adapter's interface 0 (for example "canable gs_usb (Interface 0)"), choose
  **WinUSB** as the target driver, and click Replace Driver (or Install
  Driver). Unplug and replug the adapter.
- A CANable shipped with the **slcan** firmware is a serial port, not a
  gs_usb device: pick SLCAN, which needs no driver at all. That is why SLCAN
  is the default in the adapter picker.
- Only one program can claim the adapter. Close Cangaroo, the candle
  tools or another copy of Voltrus Tools first.

No adapter has been tested on Windows yet. Run the
[CANable checklist](canable-test.md) when one arrives.

## Licence store

On macOS the trial's marks, a licence key with its device id, and the
Voltrus sign-in (tokens, the last account answer, the signed fallback) live
in the Keychain. On Windows they live in **Credential Manager** (Control
Panel › Credential Manager › Windows Credentials, "Generic credentials"),
readable by the signed-in Windows user only:

| Item | Credential name |
| --- | --- |
| Trial marks | `com.joyodigitama.voltrus-tools.licence/marks` |
| Licence key, device id | `com.joyodigitama.voltrus-tools/licence`, `…/device-id` |
| Sign-in | `com.joyodigitama.voltrus-tools.connect/<item>` |

A credential holds at most 2560 bytes. Longer values (sign-in tokens can be)
are split into parts named `<item>#1`, `#2`, …; the item itself records how
many. The code is `vt-store/src/credentials.rs`; its tests use an in-memory
store everywhere and the real Credential Manager on Windows CI.

The first build (W1) kept the licence key and the sign-in as plain files in
`%APPDATA%\Voltrus Tools\licence-key\` and `…\account\`. On first run the
app moves each file into Credential Manager and deletes it, then the empty
folder. A file that can't be stored stays and is tried again next run.

The marks survive deleting `%APPDATA%\Voltrus Tools` (and uninstalling the
MSIX package, which removes its app data but not Credential Manager
entries), as they survive deleting the cache file on macOS.

## Bluetooth LE

`btleplug` uses WinRT. The app opens the first radio Windows reports; with
Bluetooth off or no radio, connecting says to turn it on in Settings ›
Bluetooth & devices. An unpackaged exe asks for no permission. The **MSIX
manifest should declare the `bluetooth` device capability**
(`<DeviceCapability Name="bluetooth" />`, W2); check scanning in the
packaged build before submitting.

## App data

`dirs::data_dir()` is `%APPDATA%` (the roaming profile), so everything the
app keeps is in `%APPDATA%\Voltrus Tools\`: `workspace.json`,
`licence.json` and `opcua-pki\`. A packaged (MSIX) app's writes there are
redirected to `%LOCALAPPDATA%\Packages\<package family>\LocalCache\Roaming\Voltrus Tools\`.

macOS and Linux create `workspace.json` (which holds passwords, NKey seeds
and `.creds`) with mode 0600. Windows has no such mode: the file inherits
the user profile's ACL, which already limits it to the user, SYSTEM and
administrators.

## Windows Firewall

Simulators listen on `127.0.0.1` by default on every OS (Modbus, S7,
EtherNet/IP, OPC UA, DNP3, FOCAS, MTConnect, SECS/GEM, NATS, MQTT, IPC-CFX,
BACnet), so Windows Firewall stays quiet. The search for a free port does not
open one to the network either (`vt-app` `model/ports.rs` says what makes the
firewall ask). It asks once ("Allow Voltrus Tools on private networks?") when
the app first opens a port on every interface:

- a simulator the user sets to `0.0.0.0` or a LAN address, to reach it from
  another computer;
- BACnet Who-Is discovery, which binds UDP 47808 on every interface because
  Who-Is and I-Am are broadcasts;
- EtherNet/IP ListIdentity discovery, which broadcasts from every interface.

A BACnet device simulator saved by 1.6.2 or older has no "Listen on" address
(it answered on every interface). It starts on `127.0.0.1`; the app says so the
first time, and the session's log each time until the address is saved.

Allowing private networks is enough. Declining keeps the loopback working
(simulators and clients on the same computer) but blocks other computers
and broadcast discovery. The same happens on macOS when its firewall is on.

## SmartScreen and Defender

The `.exe` CI builds is unsigned. Started from a download, SmartScreen says
"Windows protected your PC"; More info › Run anyway starts it. Defender may
scan it on first start. The Microsoft Store build is signed by the Store
when the MSIX is published, so neither prompt appears there. A direct
download outside the Store would need an Authenticode certificate (an OV or
EV code-signing certificate, or Azure Trusted Signing).

## Visual C++ runtime

Users don't need to install Microsoft's Visual C++ runtime. A clean Windows
doesn't have it, and Voltrus Tools 1.6.1 didn't start there ("VCRUNTIME140.dll
was not found"). `.cargo/config.toml` now links the C runtime into
`voltrus-tools.exe` and `voltrus.exe` (`+crt-static`), for x64 and ARM64.

- Cargo reads that file only when it runs in `apps/voltrus-tools`, and a
  `RUSTFLAGS` environment variable replaces its flags. The build scripts and
  CI run there and set none.
- `scripts/check-windows-imports.py` reads the programs' import tables and
  fails when one needs a runtime DLL. `build-windows.ps1` (installer and zip)
  and `build-msix.ps1` (both MSIX builds) run it on the programs they
  package, and CI's `windows` job on every run. Starting the app on a CI
  runner doesn't show the problem: runners have the runtime installed.

## Notes for the Store submission

- The licence server's seat-limit message says "active on another Mac"; it
  comes from the server, so change it there.
- Pro in the Microsoft Store build is sold through the Voltrus account,
  like the direct download (owner's decision, 2026-12-05; Store policies
  10.8.1 and 10.8.6 allow a secure third-party checkout and recurring
  billing for non-game PC apps). Partner Center asks whether the app uses
  a third-party purchase API: answer yes.
- The Store build (`msstore` feature) has no update check: the Store
  installs updates, and a banner pointing at the installer would send Store
  users to the direct download.
