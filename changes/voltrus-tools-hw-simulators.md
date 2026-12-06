---
app: voltrus-tools
type: feat
---

- The Modbus simulator can answer Modbus RTU as a slave on a real serial port, such as a USB-RS485 adapter on the bus a PLC or HMI polls: choose the port, baud rate, parity, stop bits and unit ID. It keeps the line's 3.5-character silence, answers only its unit and shows every frame on the line in Traffic.
- The CAN genset simulator can play on a real bus through an SLCAN or gs_usb adapter (bit rate selectable) or a SocketCAN interface on Linux. It acknowledges frames like a real ECU, real nodes' throttle and pump commands drive it, and an unplugged adapter is retried.
