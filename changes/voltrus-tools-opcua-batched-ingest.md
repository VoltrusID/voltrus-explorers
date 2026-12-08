---
app: voltrus-tools
type: fix
---

OPC UA: a client session now monitors thousands of variables at once (more than 1,000 used to drop the session), and takes each batch of changes the server publishes in one step, so busy subscriptions use far less CPU and memory.
