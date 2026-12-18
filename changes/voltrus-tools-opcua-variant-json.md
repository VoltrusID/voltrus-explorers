---
app: voltrus-tools
type: fix
---

OPC UA values that are structures, GUIDs, XML or expanded node ids now read as their fields or standard text instead of internal debug text, and large 64-bit integers can be written back as text without losing digits.
