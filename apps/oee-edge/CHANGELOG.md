# oee-edge changelog

## 0.2.0

- Events waiting for OEE Line or the broker are kept on disk (`<state_dir>/outbox/`), so a restart, a crash
  or a power cut no longer loses them; they are delivered in order after the start.
- With an MQTT output, an event counts as delivered only once the broker has acknowledged it.
- Stops cleanly on SIGTERM (`systemctl stop`, `docker stop`), not only on Ctrl-C.

## 0.1.1

- Camera build (`oee-edge-camera`) in the release; builds run on Raspberry Pi OS Bookworm and Debian 12.
- The systemd unit runs as a fixed `oee-edge` user with its own state directory.

## 0.1.0

- PLC signals (Modbus TCP/RTU, S7, EtherNet/IP, OPC UA) to OEE Line's HTTP ingest or an MQTT broker, with
  an in-memory outbox; camera counter (features `camera`, `rtsp`).
