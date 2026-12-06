---
app: voltrus-tools
type: feat
---

- Register library (Pro subscription): search the checked Modbus maps from voltrus.id/registers by manufacturer and model, preview a map with its source, and add it as a new connection or as points, with addresses, types, word order, scale, units and the manual's connection defaults filled in. It works offline from the copy built in and picks up new maps from voltrus.id.
- Modbus: UInt32, UInt64 and Int64 values, the fourth word order (DC BA), and an offset per block (value = register × scale + offset).
- The inspector shows a 32 or 64-bit Modbus value decoded in all four word orders, with Use to switch the connection to the right one.
- Import and export a Modbus connection's points as modbus-point-list.csv, the point list from the Modbus addressing playbook.
