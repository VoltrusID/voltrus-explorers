# IPC-CFX interop runs

`mt-cfx` against the official IPC-CFX SDK (`github.com/IPCConnectedFactoryExchange/CFX`, C#, Apache-2.0,
pinned in `run.sh` to the commit that ships CFXVERSION 2.1 / package 2.1.1) and against RabbitMQ 4.

```bash
crates/mt-cfx/interop/run.sh            # everything (about 90 s)
crates/mt-cfx/interop/run.sh messages   # or one part: messages, p2p, broker
```

Needs cargo, git, openssl, Python 3 and Docker. The SDK harness (`sdk/Program.cs`) is built with a local
.NET 8 SDK when there is one, otherwise in the `mcr.microsoft.com/dotnet/sdk:8.0` image. The SDK clone, the
harness build and every output go to `~/.cache/voltrus-cfx-interop` (`CFX_INTEROP_DIR` overrides it); none of
it is committed except the SDK-made fixtures in `../tests/fixtures/sdk`. The broker containers
(`voltrus-cfx-interop-broker` and `-mtls`) are removed when the run ends. CI runs it in `.github/workflows/cfx-interop.yml`
(on changes to the crate, weekly, and by hand); the normal test run needs neither .NET nor Docker: it reads the
committed fixtures, and the broker tests skip without a broker.

## What is checked

| Part | Check |
| --- | --- |
| messages | The SDK writes one message of each of the 19 supported types; the result must equal the committed fixtures (so a change in the SDK shows) and `cargo test --test messages` reads each as the same typed message as `tests/common/mod.rs` builds, with no issue. |
| messages | `mt-cfx` writes the same 19 samples and a few minutes of its simulated line (74 files); the SDK's `CFXEnvelope.FromJson` must type each as its `MessageName`, and serializing it back must keep every field and value. |
| messages | Ten broken messages: the SDK must throw on exactly the five `mt-cfx` calls errors the SDK cannot read, and read the others (an undefined state code, which `mt-cfx` still calls an error; a state or enum as a number, a unit count that disagrees with the units, a time without an offset). |
| p2p | The SDK's `ExecuteRequest` against the `mt-cfx` endpoint serving the simulator: GetEndpointInformation, AreYouThere, IdentifyUnits and an unsupported request (answered `NotSupportedResponse`), each typed with its RequestID kept. The SDK sends gzip. |
| p2p | `mt-cfx`'s request against an SDK endpoint (`AmqpCFXEndpoint.Open(handle, uri)`): the same three requests. |
| p2p | The simulator over AMQPS (its own CA, `CFX_SERVE_TLS`): the SDK's `ExecuteRequest` answered when it trusts the CA's SHA-256 fingerprint (`OnValidateCertificate`), refused with another CA's fingerprint, and refused in the TLS handshake by a simulator that requires client certificates (the SDK's `ExecuteRequest` sends none: it sets SASL ANONYMOUS and no client certificate, so the SDK cannot do mutual TLS to an endpoint). `mt-cfx`'s request with a client certificate from the simulator's CA signs in with SASL EXTERNAL and is answered. |
| broker | `cargo test --test broker` against RabbitMQ 4: plain and TLS publish/subscribe, an untrusted CA and a wrong server name refused with the reason, a wrong password over plain and TLS, anonymous refused, topic routing by subject (`#.CFX.ResourcePerformance.#`), refused addresses. |
| broker | Against a second RabbitMQ 4 requiring client certificates (`ssl_options.verify = verify_peer`, `fail_if_no_peer_cert = true`, `rabbitmq_auth_mechanism_ssl`, user by common name): SASL EXTERNAL with a PEM certificate and key, with the key as OpenSSL's encrypted PKCS#8, and as an OpenSSL 3 PKCS#12 bundle, each publishing and receiving; a certificate from an unknown CA, one for a user the broker does not have, and no certificate refused, each with its reason; a user name over mutual TLS signs in with PLAIN. |
| broker | The SDK publishes all 19 types (gzip, its default codec) to the `cfx` exchange and `mt-cfx` receives them all, valid; `mt-cfx` publishes its line and the SDK subscriber types every message. |

## What it settled

- **Enum encoding.** The SDK writes `ResourceState` as the code **string** (`"NewState": "1100"`): it has its own
  converter over Newtonsoft's `StringEnumConverter` with `[EnumMember(Value = "1100")]`. It reads the string,
  the number (`1100`) and the member name. Enums with `StringEnumConverter` (fault severity, cause, results,
  surface, unit status…) are written as names; `OperatingSystem` and `OperatingSystemPlatform` have no
  converter and are written as numbers (`"OperatingSystem": 15`). `mt-cfx` writes exactly that and reads every
  form the SDK reads, with a note when the form differs from what the SDK writes.
- **What the SDK refuses.** An unknown enum name, a null GUID, a malformed GUID, text in an integer and a
  malformed duration make `FromJson` throw; an undefined state code (`"9999"`) is passed through unchecked.
- **UnitCount** is `Units.Count` in the SDK: what is sent is ignored on reading, and a null `Units` would break
  it, so `mt-cfx` always writes a list and warns on a mismatch.
- **RabbitMQ 4** publishes to `/exchanges/<name>` with an empty routing key; CFX routes by subject
  (`<handle>.<MessageName>`), so `mt-cfx` publishes such an address through the anonymous terminus with
  `to = /exchanges/<name>/<subject>`. RabbitMQ 4 refuses the v1 `/exchange/<name>/<key>` addresses by default,
  and its management node (to bind a queue from the client) needs a sender and receiver link with the same
  name, which `fe2o3-amqp` 0.18 does not allow; topic subscriptions therefore use a queue bound on the broker.

## Files

| File | What |
| --- | --- |
| `run.sh` | The run. |
| `sdk/Program.cs`, `sdk/CfxInterop.csproj` | The SDK harness: `gen`, `read`, `endpoint`, `request`, `publish`, `subscribe`. |
| `broker/broker.sh`, `broker/rabbitmq.conf`, `broker/definitions.json` | RabbitMQ 4 with AMQP 1.0 on a plain and a TLS port (a lab CA made per run), user `cfx`, exchange `cfx` and its queues. |
| `broker/rabbitmq-mtls.conf`, `broker/enabled_plugins` | The second broker: TLS only, client certificates required, SASL EXTERNAL (user `cfx-client`); its client certificates are made per run by `broker.sh`. |
| `../examples/cfx.rs` | `mt-cfx`'s side: `serve` (the simulated line as an endpoint), `request`, `subscribe`, `publish`. |
| `../tests/sdk_interop.rs` | Writes `mt-cfx`'s messages and the broken ones for the SDK (`CFX_INTEROP_OUT`, `CFX_INTEROP_NEGATIVE_OUT`). |
