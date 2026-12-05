# CANable on Windows: manual test

For when the CANable arrives. Use a Windows 10 or 11 PC with the latest
`voltrus-tools-windows` artifact from CI (or the Store build), and a second
CAN node or a 120 Ω terminated loop if one is at hand. Note the firmware
each step ran (the log line "… (firmware N, hardware N …)").

Background: [windows.md › USB CAN adapters](windows.md#usb-can-adapters-gs_usb).

## SLCAN firmware (as shipped)

1. Plug it in. Device Manager shows a new COM port under Ports, with no
   driver install.
2. New CAN connection, SLCAN: the port appears in the picker marked as a
   likely adapter. Pick it, 500 kbit/s, Connect: the log shows the adapter's
   version and the session connects.
3. With a second node (or the CAN simulator on a PC on the same bus): frames
   arrive in Traffic, and a frame sent from the inspector reaches the other
   node.
4. Unplug it while connected: the session says the adapter went away and
   tries again; plug it back in and it reconnects.

## candleLight firmware (gs_usb)

5. Flash candleLight (canable.io › Updater, or `dfu-util`). Replug.
6. Device Manager shows it under "Universal Serial Bus devices" with the
   WinUSB driver, installed by Windows without a prompt. If it shows a
   yellow mark instead, note the Windows version and the firmware build
   date, then install WinUSB with Zadig (interface 0) and continue.
7. New CAN connection, gs_usb: the adapter appears with its serial number
   and without "needs the WinUSB driver". Connect at 500 kbit/s: the log
   shows firmware, hardware, channel count, clock and the bit timing.
8. Frames both ways as in step 3. Try 125 kbit/s and 1 Mbit/s too; on a
   CANable 2 (FD capable), CAN FD at 500 k / 2 M.
9. Listen only: connect with "Listen only" on; frames arrive, sending is
   refused.
10. Busy: open the adapter in Cangaroo (or another gs_usb tool) first, then
    connect: Voltrus Tools says another program has the adapter open.
11. Driver missing: in Zadig, replace the driver of interface 0 with
    `libusbK`. Connecting now names Zadig and links to the Windows notes.
    (The picker adds "needs the WinUSB driver" only when the whole device
    has another driver; candleLight is a composite device, so it may not
    here.) Put WinUSB back afterwards.
12. Unplug while connected: the session says the adapter was unplugged and
    tries again; plug it back in and it reconnects.

## Everything else on the same PC

13. A DBC file opens through the file dialog (CAN client › DBC).
14. The serial demo runs (palette › Start the serial demo): values move,
    "Hold 18.5 °C" holds the temperature.
15. Serial log: start logging from a serial pane, save through the dialog,
    open the CSV.
16. Bluetooth LE: New Bluetooth LE connection lists nearby peripherals (or
    says to turn Bluetooth on).
17. Licence build: after starting the trial, Credential Manager › Windows
    Credentials lists `com.joyodigitama.voltrus-tools.licence/marks`.

Write the results (pass or fail, firmware, Windows version) into the PR or
issue that tracks the Windows port.
