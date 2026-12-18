---
app: voltrus-tools
type: fix
---

OPC UA, tested against the real Prosys OPC UA Simulation Server 2026.2.4: reading values after connecting no longer times out after a minute, because large replies (Prosys's multi-dimensional ComplianceNodes arrays) are now accepted. An address without the endpoint path (opc.tcp://host:53530) now connects to Prosys's real endpoint instead of its discovery-only one.
