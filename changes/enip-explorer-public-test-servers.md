---
app: enip-explorer
type: fix
---

The adapter (simulated PLC) now answers the Program Name object that Logix drivers such as pycomm3 read when they connect, so they no longer fail with "failed to get the plc name".
