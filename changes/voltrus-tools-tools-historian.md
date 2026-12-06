---
app: voltrus-tools
type: feat
---

- New: Historian connections read stored tag history, read-only, from the Ignition SQL historian (8.1 and 8.3) on PostgreSQL, SQL Server or MySQL / MariaDB, or from TimescaleDB / PostgreSQL tables you map. Ignition 8.3 has not been tested against a real gateway yet, and only SQL logins work for now (no Windows sign-in).
- Pick tags by search or from a folder tree, see their latest stored values, and chart any time range with a cursor, drag to zoom and Follow, with the raw rows or steps in a table below. Every SQL statement shows in the traffic view.
- Compare with live: put a live point from any open connection (OPC UA, Modbus, MQTT…) on the historian's chart and see how far apart they are, how many changes were stored and the lag.
- Export history to CSV and save tag sets per connection.
- Community reads 3 tags at a time from the last 7 days; Pro charts up to 16 tags over any range and adds export, compare and tag sets.
- A built-in demo historian lets you try it without a database. AVEVA (Wonderware) Historian support comes later.
