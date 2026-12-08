---
app: opcua-explorer
type: fix
---

Subscriptions with more than 1,000 monitored items now work, and the values of each publish reach the table in one update instead of one per value, so large or fast subscriptions keep the window responsive.
