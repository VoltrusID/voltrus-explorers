---
app: voltrus-tools
type: fix
---

On Windows, Voltrus Tools and the `voltrus` command-line tool start on a PC without Microsoft's Visual C++ runtime. Before, a clean Windows said "VCRUNTIME140.dll was not found".
