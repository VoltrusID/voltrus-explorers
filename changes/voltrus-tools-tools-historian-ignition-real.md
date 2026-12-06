---
app: voltrus-tools
type: fix
---

- Ignition historian connections now show the tags' latest values, trends and tables from a real Ignition 8.3 gateway: they came up empty, because 8.3 keeps its data partitions under the gateway rather than the tag provider. Tested against Ignition 8.3.11 writing SQL tag history to PostgreSQL 16 and to MariaDB 11.4, with partitions as short as 10 minutes, a renamed tag and a lost device connection, and compared with the same Modbus registers read live. Ignition 8.1 and Ignition on SQL Server have not been tried against a real gateway yet.
- Test connection shows when the newest row was stored, not when the newest partition will end.
- A tag the historian did not store within a short range (Ignition stores on change) now shows the value in force on the chart instead of nothing, even when it was stored long before the range starts.
