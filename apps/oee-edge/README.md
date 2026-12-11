# oee-edge

Reads run, shot, reject and fault signals from PLCs and sends them to
[Voltrus OEE Line](https://oee.voltrus.id/line/) as ingest events. One small binary for a plant PC,
a Raspberry Pi or a gateway. The same binary feeds the cloud (`https://oee.voltrus.id`) and a
self-hosted OEE Line (your server's address, or its MQTT broker).

| Protocol | Device `protocol` | Tag `address` |
|---|---|---|
| Modbus TCP | `modbus_tcp` | `hr:100`, `ir:5`, `coil:3`, `di:7` (0-based), `type`: `uint16` (default), `int16`, `uint32`, `int32`, `float32` |
| Modbus RTU | `modbus_rtu` | as Modbus TCP |
| Siemens S7 | `s7` | `DB10.DBX0.0`, `DB10.DBD2`, `M10.0`, `I0.1`, `MW20` (TIA Portal notation) |
| EtherNet/IP (Logix) | `enip` | tag name, `type`: `bool`, `int`, `dint` (default), `real`, ... |
| OPC UA | `opcua` | node id, e.g. `ns=3;s="DB_OEE"."Shots"` |

The protocol code is the `mt-*` crates of this repository (`mt-modbus`, `mt-s7`, `mt-enip`, `mt-opcua`).
Mitsubishi MC and Omron FINS are not wired in yet.

## What it sends

For each machine, on every poll:

- **Run signal** (`run`): true or false, from a bit or a word (`above`, `equals`, `invert`).
- **Shot counter** (`shots_total`): the PLC's running total of machine cycles. OEE Line multiplies by
  the cavities of the loaded job (or the machine's), and turns totals into counts, counter resets included.
- **Reject counter** (`reject_total`): rejected parts out of that output.
- **Fault** (`state: "down"` + `reason`): a fault word mapped to OEE Line reason codes; 0 = no fault.
  While a fault is active the run signal is held back; when it clears, the run signal follows.

An event goes out when something changes, and as a heartbeat with every value every `heartbeat_sec`
(and at start). Each event has a `uid`, so a resend is ignored by OEE Line. The ingest contract is in
`voltrus-oee-line/docs/api.md`, "HTTP ingest".

**Delivery.** `output.kind: http` posts up to 200 events per request to `<url>/line/api/ingest` with the
ingest key (Setup, Connect a PLC). `output.kind: mqtt` publishes each event to
`voltrus/oee/<machine>/event` (QoS 1) for a self-hosted OEE Line that subscribes (`MQTT_URL` there).

**Outbox.** Events wait on disk, in order, in `<state_dir>/outbox/` while OEE Line or the broker cannot be
reached, and are retried with backoff (0.5 s doubling to 30 s; 5 min after 401/402/403, so a wrong key does
not hammer the server). They survive a restart, a crash or a power cut: new events are synced to disk as
they arrive, and the position of the first undelivered event is replaced atomically after every delivery.
A crash between a delivery and that update sends a few events again, which OEE Line ignores by their
`uid`. `state_dir` defaults to `oee-edge-state` in the working directory (`/var/lib/oee-edge` with the
systemd unit). The outbox holds `outbox.max_events` (default 50 000); when full the oldest go first, which loses
no parts either (counters are totals, and every heartbeat repeats the machine's state). Files: one
`<n>.jsonl` per 1 000 events (deleted once delivered) and `acked`. If the state directory cannot be written,
`oee-edge` logs an error and keeps events in memory only.

With `kind: mqtt`, an event counts as delivered only when the broker has acknowledged it (QoS 1 PUBACK).
A batch not acknowledged within 15 s is sent again on a fresh connection.

`oee-edge` stops cleanly on SIGTERM (`systemctl stop`, `docker stop`) and on Ctrl-C.

## Camera counter

For stations where a sensor fails (manual stations with no machine signal, clear or shiny parts that IR
and laser sensors miss), `oee-edge` can count parts in an IP camera's picture and send the running total
to OEE Line like any other count source. Classic image processing, no model and no training: the
customer draws a rectangle (ROI) and a counting line on a still in OEE Line (Setup, Cameras, Pro), shows
one part to set the size limits, and checks the result with Verify.

**Features.** `--features camera` builds the pure-Rust pipeline with the `fake` and `frames` sources and
needs no system library. `--features rtsp` adds the `rtsp` and `video` sources through GStreamer. The
default build has neither; a configuration with cameras then stops with "built without camera support:
cargo build --features camera" (or "... --features rtsp" for an RTSP or video source).

```yaml
state_dir: /var/lib/oee-edge        # total, moved reference and snapshot queue per camera
cameras:
  - token: vlc_...                  # Setup, Cameras in OEE Line
    server: https://oee.voltrus.id  # optional with an http output (defaults to output.url); required with mqtt
    source: { kind: rtsp, url: "rtsp://...", width: 960, fps: 10 }
    # { kind: video, path: clip.mp4, width: 960 }
    # { kind: frames, dir: ./pgm, fps: 10, repeat: false }      binary PGM (P5) files in name order
    # { kind: fake, fps: 10, width: 320, height: 240, period_ms: 2000 }   synthetic parts, for demos
```

`devices` and `machines` are optional; a configuration needs at least one machine or one camera.

**Talking to OEE Line** (header `X-Camera-Token`): the setup comes from `GET /line/api/camera/config`
(fetched at start, every 5 min, and when a health answer shows a new revision; a 401 is logged and retried
after 5 min). Health goes to `POST /line/api/camera/health` every 15 s and at once on a state change.
A still of the whole frame (JPEG, at most 512 KB) goes to `/still` after the first frame and whenever
OEE Line asks for one. Each count and each refused count leaves a small JPEG (about 320 px wide, ROI and
line drawn in, at most 64 KB) in `<state_dir>/camera-<id>/snapshots/`; they are uploaded oldest first to
`/snapshot` (idempotent on `uid`), deleted after a 2xx or a 4xx other than 401/429, retried with backoff
otherwise. The queue keeps at most 500 files and 30 MB, oldest deleted first.

**Counts** go through the normal `output` and outbox as ingest events
`{machine, ts, uid, good_total, source: "camera", camera: <id>}`: at most one per 500 ms with the latest
total, plus a heartbeat every `heartbeat_sec`. The total is saved atomically in
`<state_dir>/camera-<id>/state.json` before an event carrying it is queued, so a restart continues from it
and never sends a lower total.

### How counting works

Per frame: crop the ROI, area-average it down to `process_width` (240 px by default), 3×3 blur.
Brightness is normalised against the median of a reference patch (or the ROI border), then compared with a
running-average background: `intensity` (grey-level difference) or `edges` (Sobel edge strength of the
difference, for clear and shiny parts; it compares gradient direction too, so a part outline lying on a
background edge still shows), above `threshold`. The background learns slowly and not under tracks or
foreground; foreground that stays more than 60 s is absorbed (line mode). The mask is opened and closed
(3×3; in `edges` mode closed 5×5 first, to join the outline),
split into connected components (8-connected, union-find) and filtered by area and aspect. A blob of 1.6×
the part area or more counts as several parts, flagged low confidence.

- **Line mode:** nearest-neighbour tracks; a track counts once, when it was seen beyond the band on the
  start side and later beyond the band on the far side in the set `direction`. A part that turns back
  inside the band, or a track lost on the line, never counts.
- **Presence mode:** the ROI's foreground share switches it to occupied (above `presence_on` for
  `dwell_ms`) and back to empty (below `presence_off` for `dwell_ms`); each occupied-to-empty change counts
  one part. A hand passing faster than the dwell time is ignored. Learning is frozen while occupied.
- **Plausibility gate:** a count sooner than `min_gap_ms` after the previous one is refused (reported with a
  snapshot, not added to the total).

### Lighting and health

- **Slow light changes** are followed by the normalisation and the background.
- **Sudden changes** (more than `lighting_fraction` of the ROI jumps by more than 2× `threshold` in one
  frame): nothing is counted on that frame and the next two (tracks are kept), health says `lighting`.
  If more than 30 % of the ROI is still foreground afterwards, the background is replaced by the current
  picture and counting waits 5 more frames. Lock exposure and white balance on the camera.
- **Moved:** every `moved_check_sec` an edge thumbnail (64 px wide) of the whole frame is compared with the
  one taken after learning, over shifts of ±6 px; a best shift of 2 px or more, or a correlation below 0.5,
  on two checks in a row means `moved`. It clears when the picture lines up again (or with a new setup).
- **Frozen** (the picture does not change at all for 20 s), **blocked** (ROI standard deviation below 2
  for 10 s), **lost** (source error, or no frame for 10 s; RTSP reconnects with backoff 1 s to 30 s).
- In `moved`, `frozen`, `blocked` and `lost` nothing is counted and no count event is sent, so OEE Line
  shows "No data" rather than a wrong zero; when the picture is back the background is learned again
  (`learning`, about 10 frames). `unconfigured` (no setup yet) and `inactive` (switched off in OEE Line)
  also send no counts, but stills and health still go up.

### Why pure Rust and not OpenCV

- **Deterministic tests:** every step is plain code over grey planes, so the tests feed synthetic scenes
  (seeded noise, moving rectangles, lighting steps, a shifted camera) and assert exact counts in CI.
- **No system dependencies** on a Raspberry Pi or Jetson: the `camera` build is one static-ish binary;
  only RTSP decoding needs GStreamer, which the OS ships.
- **The operations are simple:** crop, area downscale, box blur, running average, threshold, 3×3
  morphology, union-find components, a nearest-neighbour tracker. At a 160–320 px wide ROI that is a few
  hundred thousand operations per frame, well within a Pi 5 at 10–15 fps.

### Building with RTSP

`cargo build --release -p oee-edge --features rtsp` needs on the build host `libgstreamer1.0-dev`,
`libgstreamer-plugins-base1.0-dev` and the plugins `gstreamer1.0-plugins-base`, `-good`, `-bad` and
`gstreamer1.0-libav` (H.264/H.265 decoding); on the target the GStreamer runtime with the same plugins.
The release has this build as `oee-edge-camera-<version>-linux-<arch>`.

### What needs a real camera

The tests cover counting, lighting, health, persistence, the snapshot queue and the OEE Line API with
synthetic frames and a fake server, and the `video` source on a file made by `gst-launch-1.0`. Not tested
without hardware: an RTSP camera (reconnects, latency, H.265), real lighting and reflections, CPU load on a
Pi 5 or Jetson, and accuracy on real parts (that is what Verify in OEE Line is for).

## Configure

`oee-edge.example.yaml` is a complete example: two injection moulding machines on a Modbus TCP PLC (run
coil, 32-bit shot and reject counters, alarm word mapped to reasons; a state word where 3 = automatic)
and a press on an S7-1200. The parts in short:

```yaml
output: { kind: http, url: https://oee.voltrus.id, api_key: vlk_... }
heartbeat_sec: 60
devices:
  - { name: moulding-plc, protocol: modbus_tcp, host: 192.168.10.20, unit_id: 1 }
machines:
  - code: IMM-01                     # the machine code in OEE Line
    device: moulding-plc
    poll_ms: 500
    run: { address: "coil:0" }
    shots_total: { address: "hr:100", type: uint32 }
    reject_total: { address: "hr:102", type: uint32 }
    fault: { address: "hr:110", reasons: { "12": breakdown, "31": material }, other: breakdown }
```

Check the addresses before running: `oee-edge --config oee-edge.yaml --check` connects to every device,
reads every machine once and prints the values.

## Run

Linux builds for x86_64 and ARM64 are on the GitHub Releases page (`oee-edge-v<version>`, made by
`.github/workflows/release-oee-edge.yml`; glibc 2.35 or newer, so Raspberry Pi OS Bookworm, Debian 12 and
Ubuntu 22.04 on). Two archives per architecture:

- `oee-edge-<version>-linux-<arch>`: PLC signals, no system libraries.
- `oee-edge-camera-<version>-linux-<arch>`: also the camera counter (built with `--features rtsp`). It
  needs the GStreamer runtime on the box:
  `sudo apt install ca-certificates gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav`.

Or build it:

```
cargo build --release -p oee-edge          # target/release/oee-edge
oee-edge --config /etc/oee-edge.yaml       # RUST_LOG=debug for more detail
```

As a service: `deploy/oee-edge.service` (systemd; the header says how to install it).

## Test

`cargo test -p oee-edge`: unit tests for change detection, fault mapping, counters, the outbox (restart,
a line cut short by a crash, segment roll-over, a full outbox) and tag parsing; an end-to-end test where
an `mt-modbus` slave stands in for the PLC and a small HTTP server for OEE Line (its first answer is 503,
so the retry and the order are checked); a crash test that kills the real binary with SIGKILL while events
wait for an unreachable ingest, starts it again and checks that every event arrives, in order; and an
MQTT test against an embedded broker (a batch is not confirmed while the broker is down, and arrives once
it is up).

`cargo test -p oee-edge --features camera`: the camera counter on synthetic scenes (exact counts for
crossings, wrong way, turn-back, lost tracks, merged parts, refused counts, lighting steps and ramps, a
local light change, moved/frozen/blocked camera, presence mode), persistence and the snapshot queue, and an
end-to-end run with the fake source against a fake OEE Line. `--features rtsp` adds a test of the
`video` source (skipped when `gst-launch-1.0` is missing).
