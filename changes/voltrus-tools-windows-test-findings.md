---
app: voltrus-tools
type: fix
---

- The serial terminal, the CFX message list, the traffic view and the log show local time, like the rest of the window. Serial captures saved to a file stay in UTC.
- Starting the OPC UA, S7, EtherNet/IP, MTConnect, FOCAS, SECS/GEM or IPC-CFX demo no longer makes Windows Firewall ask for permission, and a port another program holds on any address is skipped.
- The command palette finds names with signs in them, such as "Start the EtherNet/IP demo", "Start the SECS/GEM demo" and "Start the IPC-CFX demo".
- The tab bar scrolls to the active tab, and two arrow buttons reach the others when they do not all fit.
