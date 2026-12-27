---
app: voltrus-plc
type: fix
---

- A SCADA can write a variable without forcing it: the PLC program can change it again on its next scan. The write uses the variable's own type, so 10.7 no longer becomes 10 on an ESP32, and a value the variable cannot take is refused with the reason.
- Several tools can watch one Linux PLC at the same time, each with its own variables and update rate. Programs with more than 256 variables no longer lose updates.
- An ESP32 lists all variables of a large program to a SCADA; the list used to stop after about 4 kB.
- On an ESP32, install the firmware again to get these changes; on Linux, update the runtime.
