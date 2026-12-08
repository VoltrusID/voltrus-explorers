---
app: opcua-explorer
type: fix
---

The built-in OPC UA server now accepts clients over both IPv4 and IPv6, so connecting to `opc.tcp://127.0.0.1:<port>` works on Windows too.
