# mt-cfx

IPC-CFX (IPC-2591, Connected Factory Exchange) for Voltrus: the JSON messages electronics assembly equipment
(placers, ovens, inspection, test) publishes over AMQP 1.0, and the requests it answers.

- **Messages**: the envelope and 19 message types as Rust types, written field for field as the official SDK
  (CFXVERSION 2.1) writes them, `$type` included: `StationStateChanged`, `FaultOccurred`, `FaultCleared`,
  `WorkStarted`, `WorkCompleted`, `UnitsProcessed`, `MaterialsInstalled`, `IdentifiersRead`,
  `IdentifiersNotRead`, `IdentifyUnitsRequest`/`Response`, `EndpointConnected`, `EndpointShuttingDown`,
  `Heartbeat`, `GetEndpointInformationRequest`/`Response` (the full endpoint information), `AreYouThereRequest`/
  `Response` and `NotSupportedResponse`. Any other CFX message is kept as JSON.
- **Validation**: every problem at once, each with its JSON path and a severity that follows what the SDK does
  with the message (`error`: the SDK cannot read it or it means nothing; `warning`: the SDK reads it, not as
  meant; `note`: an allowed variation). See `src/schema.rs`.
- **Stations**: state and time per SEMI E10 group, open faults, work and cycle times, and a simple, stated OEE
  per endpoint, from the messages' own time stamps (`src/station.rs`).
- **Simulator**: an SMT line (placer, reflow oven, AOI with a barcode reader) that sends all of the above and
  answers requests, deterministic for a given seed (`src/sim.rs`).
- **AMQP 1.0** (feature `amqp`, on by default, on `fe2o3-amqp`): a client for brokers and endpoints, plain or
  TLS, SASL PLAIN or anonymous, that subscribes, publishes and sends point-to-point requests the way the SDK's
  `ExecuteRequest` does; and an endpoint that answers them (the simulator runs on it).

## Tests

```bash
cargo test -p mt-cfx                          # unit tests, every message both ways against SDK fixtures,
                                              # broken messages, client ↔ endpoint over TCP
crates/mt-cfx/interop/run.sh                  # the official SDK both ways and RabbitMQ 4 (Docker)
```

`interop/README.md` lists what the interop run checks and what it settled (the enum encoding among it).

IPC-CFX and IPC-2591 are IPC standards; this crate is an independent implementation, not certified by IPC.
The SDK fixtures in `tests/fixtures/sdk` were written by the IPC CFX SDK (Apache-2.0).
