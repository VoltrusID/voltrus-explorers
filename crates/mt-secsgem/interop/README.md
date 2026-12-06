# SECS/GEM interop runs

`mt-secsgem`'s host and equipment simulator against independent open-source SECS/GEM stacks, in both
directions. The result matrix is in the [crate README](../README.md#interop-matrix).

```bash
crates/mt-secsgem/interop/run.sh            # every stack
crates/mt-secsgem/interop/run.sh secs4java8 # or one: secs4java8, python-secsgem
```

Needs cargo, git, a JDK 11+ (`java`, `javac`, `jar` on `PATH`) and Python 3.9+. The peers are fetched
at the pinned versions in `run.sh` into `target/secsgem-interop/` (`INTEROP_WORK` overrides it) and are
never committed here. Logs, including each server's own log, land in `target/secsgem-interop/logs/`.
CI runs it in `.github/workflows/secsgem-interop.yml` (on changes to the crate, weekly, and by hand).
If you run it locally, the Java peer leaves no daemon behind: every JVM it starts exits with its run.

## The four pairings

| Equipment | Host | Files |
| --- | --- | --- |
| secs4java8 | mt-secsgem `GemHost` | `secs4java8/Equipment.java` + `examples/interop_host.rs` |
| mt-secsgem simulator | secs4java8 | `examples/gem_sim.rs --alarm-cycle` + `secs4java8/Host.java` |
| bparzella/secsgem `GemEquipmentHandler` | mt-secsgem `GemHost` | `python-secsgem/equipment.py` + `examples/interop_host.rs` |
| mt-secsgem simulator | bparzella/secsgem `GemHostHandler` | `examples/gem_sim.rs --alarm-cycle` + `python-secsgem/host.py` |

Each client prints one `PASS <check> ...` or `FAIL <check> ...` line per check and `RESULT pass=N fail=M`;
`run.sh` exits 1 when any check failed.

## What each side is

- **secs4java8** supplies HSMS-SS (passive and active), the SECS-II codec and its message log. Its GEM
  layer is mostly host-side helpers, so the equipment's few GEM answers (`Equipment.java`) and the host's
  checks (`Host.java`) are written here on top of its `send`/receive API. What is independent is its
  HSMS state machine, framing, timers and item encoding.
- **bparzella/secsgem** supplies all of it: `GemEquipmentHandler` answers every message with its own GEM
  logic (only the variables, events, alarm and commands are declared in `equipment.py`), and the host
  uses `GemHostHandler`'s helpers where it has them (`enable_alarm`, `send_remote_command`,
  `go_online`, `go_offline`, `list_alarms`) and its stream/function classes otherwise.

## Equipment profile (their equipment, our host)

Both third-party equipments implement the same small tool, so one host program checks both:

| Kind | Id | Details |
| --- | --- | --- |
| Identity | | `MDLN` "INTEROP", `SOFTREV` "1.0" |
| SV | 1101 | Temperature, U4, units "C": 25 idle, 80 running |
| SV | 1102 | Status, ASCII: "IDLE" or "RUNNING" |
| EC | 2001 | Setpoint, U4, 0-100, default 50, units "C" |
| CEID | 3001, 3002 | ProcessStarted, ProcessStopped |
| ALID | 4001 | "Overheat", category 2: set by START, cleared by STOP |
| RCMD | START (`PPID`), STOP | run / stop, then the event and the alarm |
| RCMD | DROP | answers, then drops TCP and listens again a second later (link loss) |

Device id 0, HSMS-SS. Our simulator's side is its normal model (README "Equipment simulator"),
with `--alarm-cycle` setting or clearing the door-open alarm every 5 s so a host sees S5F1.

## Changes to the peers

- **secs4java8 is patched** (`secs4java8/channel-facade-race.patch`, applied by `run.sh`). Its
  `HsmsSsAsynchronousSocketChannelFacade` constructor calls `super()`, which starts the connection's send,
  receive and linktest threads, before it sets its own `communicator` field. A thread that runs first
  gets a `NullPointerException`; the receive thread then dies, the session stays SELECTED with no reader,
  the dead TCP connection is never noticed, and every later Select is refused ("connection exhausted").
  On this machine that hit most reconnects and some first connections. The patch moves the thread start
  to the end of the subclass constructors and changes nothing else. `S4J_UNPATCHED=1 run.sh secs4java8`
  runs the library as published (expect the reconnect check to fail now and then). The patch contains a
  few lines of secs4java8 (Apache-2.0, Copyright kenta-shimizu); nothing else of it is in this repository.
- secsgem is used as published.
