"""Generate realistic pcapng captures for the capture-size experiment.

gen.py modbus OUT [seconds]   20 devices x 50 holding registers, FC03 at 10 Hz
gen.py s7 OUT [seconds]       5 PLCs x 20 DB items (4 bytes), ReadVar at 10 Hz
gen.py mqtt OUT [seconds]     20 gateways x 10 topics, JSON publish QoS 0 every 1 s
"""
import heapq
import json
import struct
import sys
from array import array

import numpy as np

RNG = np.random.default_rng(20261204)
T0 = 1_764_806_400_000_000  # 2025-12-04 00:00 UTC, microseconds


# ---------------------------------------------------------------- pcapng + TCP/IP
def csum(b: bytes) -> int:
    if len(b) & 1:
        b += b"\0"
    s = sum(array("H", b))
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return ~s & 0xFFFF


class Pcapng:
    def __init__(self, path):
        self.f = open(path, "wb", buffering=1 << 20)
        self.f.write(struct.pack("<IIIHHqI", 0x0A0D0D0A, 28, 0x1A2B3C4D, 1, 0, -1, 28))
        self.f.write(struct.pack("<IIHHII", 1, 20, 1, 0, 65535, 20))
        self.packets = 0

    def packet(self, ts_us: int, data: bytes):
        pad = (-len(data)) & 3
        total = 32 + len(data) + pad
        self.f.write(struct.pack("<IIIIIII", 6, total, 0, ts_us >> 32, ts_us & 0xFFFFFFFF, len(data), len(data)))
        self.f.write(data)
        self.f.write(b"\0" * pad)
        self.f.write(struct.pack("<I", total))
        self.packets += 1

    def close(self):
        self.f.close()


def mac(n):
    return bytes([0x00, 0x1B, 0x1B, 0x00, n >> 8, n & 0xFF])


class Conn:
    """One TCP connection; builds Ethernet/IPv4/TCP frames with real checksums."""

    def __init__(self, cip, cport, sip, sport):
        self.ends = {
            "c": dict(ip=bytes(cip), port=cport, seq=int(RNG.integers(1 << 31)), ipid=int(RNG.integers(65535)), mac=mac(cip[3])),
            "s": dict(ip=bytes(sip), port=sport, seq=int(RNG.integers(1 << 31)), ipid=int(RNG.integers(65535)), mac=mac(sip[3])),
        }

    def frame(self, side, payload=b"", flags=0x18, retransmit_seq=None):
        a = self.ends[side]
        b = self.ends["s" if side == "c" else "c"]
        seq = a["seq"] if retransmit_seq is None else retransmit_seq
        tcp = struct.pack("!HHIIBBHHH", a["port"], b["port"], seq, b["seq"], 5 << 4, flags, 64240 if side == "c" else 8192, 0, 0)
        pseudo = a["ip"] + b["ip"] + struct.pack("!BBH", 0, 6, len(tcp) + len(payload))
        c = csum(pseudo + tcp + payload)
        tcp = tcp[:16] + struct.pack("=H", c) + tcp[18:]
        a["ipid"] = (a["ipid"] + 1) & 0xFFFF
        ip = struct.pack("!BBHHHBBH4s4s", 0x45, 0, 20 + len(tcp) + len(payload), a["ipid"], 0x4000, 64, 6, 0, a["ip"], b["ip"])
        ip = ip[:10] + struct.pack("=H", csum(ip)) + ip[12:]
        if retransmit_seq is None:
            a["seq"] = (a["seq"] + len(payload)) & 0xFFFFFFFF
        return b["mac"] + a["mac"] + b"\x08\x00" + ip + tcp + payload

    def ack(self, side):
        return self.frame(side, b"", 0x10)


# ---------------------------------------------------------------- value models
def registers(polls, kinds, rng):
    """Integer register series, shape (polls, len(kinds)); see the spec for the mix."""
    out = np.zeros((polls, len(kinds)), dtype=np.int64)
    for j, k in enumerate(kinds):
        if k == "static":
            out[:, j] = rng.integers(0, 65535)
        elif k == "slow":  # setpoints, temperatures: change every ~5 s at 10 Hz
            steps = rng.integers(-5, 6, polls) * (rng.random(polls) < 0.02)
            out[:, j] = 2000 + rng.integers(0, 20000) + np.cumsum(steps)
        elif k == "noisy":  # currents, flows: LSB noise on every poll
            drift = np.cumsum(rng.normal(0, 0.3, polls))
            out[:, j] = 10000 + rng.integers(0, 20000) + np.round(drift + rng.normal(0, 2.0, polls))
        elif k == "counter":
            out[:, j] = rng.integers(0, 30000) + np.cumsum(rng.random(polls) < 0.05)
        elif k == "status":
            flips = rng.random(polls) < 0.0005
            out[:, j] = (rng.integers(0, 16) + np.cumsum(flips) * 7) & 0xFF
    return out & 0xFFFF


def latency(rng):
    r = rng.random()
    if r < 0.001:
        return int(rng.integers(50_000, 300_000)), "slow"
    return int(rng.lognormal(np.log(4000), 0.35)), "ok"


# ---------------------------------------------------------------- generators
def gen_modbus(out, seconds, devices=20, regs=50, hz=10):
    kinds = ["static"] * 10 + ["slow"] * 15 + ["noisy"] * 10 + ["counter"] * 10 + ["status"] * 5
    polls = seconds * hz
    period = 1_000_000 // hz
    pc = Pcapng(out)
    master = [10, 0, 0, 2]
    devs = []
    for d in range(devices):
        devs.append(dict(conn=Conn(master, 40000 + d, [10, 0, 1, 10 + d], 502), vals=registers(polls, kinds, RNG), off=int(RNG.integers(0, period)), tid=0))
    heap = []
    seq = 0
    anomalies = dict(slow=0, exception=0, timeout=0)
    for k in range(polls):
        horizon = T0 + k * period
        while heap and heap[0][0] < horizon:
            ts, _, data = heapq.heappop(heap)
            pc.packet(ts, data)
        for d, dev in enumerate(devs):
            c = dev["conn"]
            dev["tid"] = (dev["tid"] + 1) & 0xFFFF
            t = horizon + dev["off"] + int(RNG.integers(0, 2000))
            req = struct.pack("!HHHBBHH", dev["tid"], 0, 6, 1, 3, 0, regs)
            r = RNG.random()
            items = []
            if r < 0.00005:  # timeout: request, two TCP retransmissions, no answer
                anomalies["timeout"] += 1
                s0 = c.ends["c"]["seq"]
                items.append((t, c.frame("c", req)))
                items.append((t + 200_000, c.frame("c", req, retransmit_seq=s0)))
                items.append((t + 600_000, c.frame("c", req, retransmit_seq=s0)))
                # the device finally acks the request bytes without answering
                items.append((t + 600_500, c.ack("s")))
            else:
                items.append((t, c.frame("c", req)))
                lat, kind = latency(RNG)
                if r < 0.00015:
                    anomalies["exception"] += 1
                    resp = struct.pack("!HHHBBB", dev["tid"], 0, 3, 1, 0x83, 0x0B)
                else:
                    if kind == "slow":
                        anomalies["slow"] += 1
                    v = dev["vals"][k]
                    resp = struct.pack("!HHHBBB", dev["tid"], 0, 3 + 2 * regs, 1, 3, 2 * regs) + v.astype(">u2").tobytes()
                items.append((t + lat, c.frame("s", resp)))
                items.append((t + lat + 40_000, c.ack("c")))  # delayed ACK
            for ts, data in items:
                seq += 1
                heapq.heappush(heap, (ts, seq, data))
    while heap:
        ts, _, data = heapq.heappop(heap)
        pc.packet(ts, data)
    pc.close()
    print(json.dumps(dict(packets=pc.packets, transactions=polls * devices, **anomalies)))


def gen_s7(out, seconds, plcs=5, items=20, hz=10):
    kinds = ["static"] * 5 + ["slow"] * 8 + ["noisy"] * 4 + ["counter"] * 3
    polls = seconds * hz
    period = 1_000_000 // hz
    pc = Pcapng(out)
    hmi = [10, 0, 0, 3]
    devs = []
    for p in range(plcs):
        ints = registers(polls, kinds, RNG)
        # REALs for analog items (scaled integers as float32), DINT for counters and statics
        words = np.zeros((polls, items), dtype=">u4")
        for j, k in enumerate(kinds):
            if k in ("slow", "noisy"):
                words[:, j] = (ints[:, j].astype(np.float32) / np.float32(10.0)).view(np.uint32)
            else:
                words[:, j] = ints[:, j]
        devs.append(dict(conn=Conn(hmi, 41000 + p, [10, 0, 2, 10 + p], 102), words=words, off=int(RNG.integers(0, period)), ref=0))
    hdr_items = b"".join(struct.pack("!BBBBHHBBH", 0x12, 0x0A, 0x10, 0x02, 4, 1, 0x84, 0, (4 * i) * 8) for i in range(items))
    req_params = struct.pack("!BB", 0x04, items) + hdr_items
    heap, seq = [], 0
    for k in range(polls):
        horizon = T0 + k * period
        while heap and heap[0][0] < horizon:
            ts, _, data = heapq.heappop(heap)
            pc.packet(ts, data)
        for dev in devs:
            c = dev["conn"]
            dev["ref"] = (dev["ref"] + 1) & 0xFFFF
            s7 = struct.pack("!BBHHHH", 0x32, 1, 0, dev["ref"], len(req_params), 0) + req_params
            req = struct.pack("!BBH", 3, 0, 4 + 3 + len(s7)) + b"\x02\xf0\x80" + s7
            data = b"".join(b"\xff\x04\x00\x20" + w.tobytes() for w in dev["words"][k])
            s7r = struct.pack("!BBHHHHBB", 0x32, 3, 0, dev["ref"], 2, len(data), 0, 0) + struct.pack("!BB", 0x04, items) + data
            resp = struct.pack("!BBH", 3, 0, 4 + 3 + len(s7r)) + b"\x02\xf0\x80" + s7r
            t = horizon + dev["off"] + int(RNG.integers(0, 2000))
            lat, _ = latency(RNG)
            for ts, d in ((t, c.frame("c", req)), (t + lat, c.frame("s", resp)), (t + lat + 40_000, c.ack("c"))):
                seq += 1
                heapq.heappush(heap, (ts, seq, d))
    while heap:
        ts, _, data = heapq.heappop(heap)
        pc.packet(ts, data)
    pc.close()
    print(json.dumps(dict(packets=pc.packets, transactions=polls * plcs)))


def gen_mqtt(out, seconds, gateways=20, topics=10):
    pc = Pcapng(out)
    broker = [10, 0, 3, 1]
    kinds = ["slow"] * 5 + ["noisy"] * 3 + ["counter"] + ["status"]
    gws = []
    for g in range(gateways):
        ints = registers(seconds, kinds, RNG)
        # slow values move every ~5 polls at 10 Hz; at 1 Hz make them move every ~30 s
        for j, k in enumerate(kinds):
            if k == "slow":
                steps = RNG.integers(-5, 6, seconds) * (RNG.random(seconds) < 1 / 30)
                ints[:, j] = 2000 + RNG.integers(0, 20000) + np.cumsum(steps)
        names = [f"site/line{g // 5 + 1}/gw{g:02d}/{n}" for n in ("temp_in", "temp_out", "pressure", "level", "setpoint", "current", "flow", "power", "count", "state")]
        gws.append(dict(conn=Conn([10, 0, 4, 10 + g], 50000 + g, broker, 1883), ints=ints, names=names, off=int(RNG.integers(0, 1_000_000))))
    heap, seq = [], 0
    for s in range(seconds):
        horizon = T0 + s * 1_000_000
        while heap and heap[0][0] < horizon:
            ts, _, data = heapq.heappop(heap)
            pc.packet(ts, data)
        for gw in gws:
            c = gw["conn"]
            t = horizon + gw["off"] + int(RNG.integers(0, 20_000))
            for j, name in enumerate(gw["names"]):
                v = int(gw["ints"][s, j])
                val = v if kinds[j] in ("counter", "status") else round(v / 100, 2)
                ts_ms = (t + j * 300) // 1000
                payload = json.dumps({"ts": ts_ms, "v": val, "q": 192}, separators=(",", ":")).encode()
                topic = name.encode()
                body = struct.pack("!H", len(topic)) + topic + payload
                rl, enc = len(body), b""
                while True:
                    byte, rl = rl & 0x7F, rl >> 7
                    enc += bytes([byte | (0x80 if rl else 0)])
                    if not rl:
                        break
                seq += 1
                heapq.heappush(heap, (t + j * 300, seq, c.frame("c", b"\x30" + enc + body)))
            seq += 1
            heapq.heappush(heap, (t + 9 * 300 + 40_000, seq, c.ack("s")))
    while heap:
        ts, _, data = heapq.heappop(heap)
        pc.packet(ts, data)
    pc.close()
    print(json.dumps(dict(packets=pc.packets, publishes=seconds * gateways * topics)))


if __name__ == "__main__":
    kind, out = sys.argv[1], sys.argv[2]
    secs = int(sys.argv[3]) if len(sys.argv) > 3 else 3600
    dict(modbus=gen_modbus, s7=gen_s7, mqtt=gen_mqtt)[kind](out, secs)
