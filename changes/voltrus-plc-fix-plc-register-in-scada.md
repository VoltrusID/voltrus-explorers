---
app: voltrus-plc
type: fix
---

- "Register in SCADA" works again: enter an admin API key from Voltrus SCADA beside its address. The key is never saved in the project.
- It now registers Linux PLCs as well as ESP32, starts reading at once, and says why when SCADA refuses.
- In the browser version the button is off, because SCADA reads the PLC over the plant network. Register from the desktop app.
