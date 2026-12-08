---
app: voltrus-tools
type: fix
---

OPC UA: a client session with more variables than the server allows in one subscription (often 1,000) now monitors all of them, in as many subscriptions as needed, instead of refusing the rest with BadTooManyMonitoredItems. The traffic view shows how the items were split.
