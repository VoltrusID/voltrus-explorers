---
app: dnp3-explorer
type: feat
---

- A Frames tab lists every frame the master and the simulator exchange, decoded to one line, with its octets in hex.
- An Events tab lists every event a poll carries in the order it happened at the outstation, with the outstation's time stamp next to the time it arrived.
- The point table shows each point's flags (offline, comm lost, forced, over range) and the time of its last event, and the status bar shows the outstation's internal indications.
- Connect to an outstation by host name as well as by IP address.
- The outstation simulator keeps events until the master confirms them, reports a full event buffer (IIN2.3) with a buffer size you set, freezes counters for real, accepts controls for points above index 255 and several controls in one request, and can take a point offline (COMM_LOST).
- Built-in templates now name the analog variation the simulator actually serves (g30v5).
