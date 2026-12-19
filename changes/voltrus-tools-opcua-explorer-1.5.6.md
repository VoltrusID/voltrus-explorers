---
app: voltrus-tools
type: fix
---

OPC UA node IDs with a GUID identifier (ns=1;g=…) now show in the standard form other OPC UA tools use, in the browser, inventory exports and the CLI, and a GUID node ID you type reaches the right node; they appeared byte-swapped before.
