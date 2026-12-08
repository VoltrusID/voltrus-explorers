---
app: opcua-explorer
type: fix
---

Servers that allow only so many monitored items per subscription (often 1,000) now get the rest in more subscriptions, so every node of a large server updates live. Before, the nodes past the limit failed with BadTooManyMonitoredItems and the app polled all of them while the first ones stayed subscribed. The log says how a subscription was split, and Stop and closing the session delete all of its parts.
