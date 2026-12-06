---
app: modbus-poll
type: fix
---

The slave on a serial port now keeps the 3.5-character silence before it replies, passes over other devices' replies on a shared RS-485 bus, and ignores the echo of its own reply from adapters that hear themselves.
