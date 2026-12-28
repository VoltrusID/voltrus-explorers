---
app: voltrus-tools
type: fix
---

- Starting the EtherNet/IP or BACnet demo no longer makes Windows Firewall ask for permission.
- The BACnet device simulator has a "Listen on" field. New simulators answer on this computer only (127.0.0.1); choose 0.0.0.0 to open one to the network. Simulators you saved before now start on this computer only as well, and the app tells you so the first time.
- Ctrl+K (⌘K on the Mac) and the other shortcuts work right after you click Connect or Start simulator.
