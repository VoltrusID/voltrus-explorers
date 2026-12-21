---
app: voltrus-tools
type: fix
---

After you trust Voltrus Tools' OPC UA certificate on a server, the next connection is accepted. Before, when several OPC UA connections started at once the first time, Tools could make its certificate twice, so the one you had trusted was replaced and the server kept answering BadCertificateUntrusted.
