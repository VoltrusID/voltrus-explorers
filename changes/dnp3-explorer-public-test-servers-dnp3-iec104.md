---
app: dnp3-explorer
type: fix
---

- Responses longer than one link frame (an integrity poll of a few dozen points) now reach other DNP3 masters and outstations: the transport header's first and last segment flags were swapped.
- The outstation simulator echoes a control request exactly as the master sent it, so masters that use the 2-byte index qualifier for low indexes no longer reject the answer.
