---
app: opcua-explorer
type: fix
---

Subscriptions with more than 1,000 monitored items now work, and the values of each publish reach the table in one update instead of one per value, so large or fast subscriptions keep the window responsive. Connecting to a server with more than 1,000 variables now finds all of them (it stopped at 1,000) and reads their first values (that read failed).
