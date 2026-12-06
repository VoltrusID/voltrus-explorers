---
app: voltrus-tools
type: feat
---

- The assistant panel (⌘L, or View › Assistant) shows how to map a device from its manual: drop a register list or device file, review the points, apply. "Try with a sample" runs the whole flow with a three-phase energy meter's register list and a simulator of that meter, so the new connection shows live values.
- "Map a device from its manual" on the welcome screen and "Map from manual…" in the sidebar open it. File › Import a Device File… picks a file instead of dropping it.
- In the review, choose whether the document's register numbers start at 0 or 1, see each point's printed and Modbus address, and how many of the file's rows were read.
- A PDF dropped before the assistant service exists says what to do instead (drop the register table as CSV or Excel, or look the device up by model).
- Serial "Focus send" moved to ⇧⌘L.
- Modbus simulators also answer input-register reads (function 04) from the same registers.
