# Vendored crates

Third-party crates patched in through `[patch.crates-io]` (root `Cargo.toml` and `apps/voltrus-tools/Cargo.toml`).
Each is the published crate unchanged except for the dependency lines (or, where the table says so, the source lines) listed here. Drop a crate from this folder
as soon as upstream publishes a release that makes the change unnecessary.

| Crate | Upstream | Licence | Change | Why |
| --- | --- | --- | --- | --- |
| `rumqttd` 0.20.0 | [bytebeamio/rumqtt](https://github.com/bytebeamio/rumqtt) | Apache-2.0 | `tokio-rustls` 0.25 -> 0.26 (rustls 0.22 -> 0.23), `rustls-webpki` 0.102 -> 0.103.12 | rustls < 0.23.46 and rustls-webpki < 0.103.12 have open advisories (GHSA, Dependabot); 0.20.0 is rumqttd's latest release and its `main` branch is still on rustls 0.22 |
| `nusb` 0.2.9 | [kevinmehall/nusb](https://github.com/kevinmehall/nusb) | Apache-2.0 OR MIT | `core-foundation` (macOS) ^0.10.1 -> 0.10.0; `Cargo.lock` and `Cargo.toml.orig` dropped | Voltrus Tools only: gpui 0.2.2 pins `core-foundation = "=0.10.0"`, so `mt-can`'s gs_usb driver cannot resolve against 0.10.1; 0.10.1 changed no API (imports and lifetimes only) |
| `async-opcua-nodes` 0.18.0 | [freeopcua/async-opcua](https://github.com/freeopcua/async-opcua) | MPL-2.0 | `src/events/validation.rs`: a select clause that does not validate keeps its place as a null event field, and an empty browse path with the NodeId attribute (the ConditionId of a condition event) is accepted. `src/events/evaluate.rs`: Equals/InList/... compare node ids (NodeId and local ExpandedNodeId alike), strings, times, byte strings, GUIDs and status codes | Without the first, every event of a filter with one unknown field (asyncua, UaExpert: ConditionId) arrives with fewer fields than the client selected, so clients mis-map or reject them; without the second, a where clause such as asyncua's `EventType InList [...]` never matches, so those clients get no events at all; found on the public test server's Alarms & Conditions (test-servers 0.5.0) |
| `rumqttc` 0.25.1 | [bytebeamio/rumqtt](https://github.com/bytebeamio/rumqtt) | Apache-2.0 | `rustls-webpki` 0.102.8 -> 0.103.12 | same webpki advisories; 0.25.1 is the latest release |

The source compiles unchanged against the newer dependencies. `cargo test -p mt-mqtt` covers the broker (TLS included)
and the client; `vt-engine`'s MQTT tests cover the Voltrus Tools side.
