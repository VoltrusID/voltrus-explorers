---
app: iec104-explorer
type: feat
---

- First version: an IEC 60870-5-104 master and controlled station simulator.
- Every frame is decoded to one line next to its hex, and pasted hex (frames or a bare ASDU) decodes too.
- The session panel shows the send and receive sequence numbers, the k and w windows and the t1, t2 and t3 timers as they run.
- General and group interrogation, read, and a point table with quality flags, the station's time stamp and the time each value arrived; time-tagged events are listed in the order they happened at the station.
- Pro: commands (single, double, regulating step, set points, bitstring) as select then execute in two steps or in one, with each confirmation and the termination shown; counter interrogation with freeze; clock sync; test command; a simulator with four station templates, drifting values, interlocks and fault injection; tag list CSV.
