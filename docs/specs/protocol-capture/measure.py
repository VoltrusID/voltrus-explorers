"""Decode a pcapng (Modbus TCP, S7comm or MQTT) and measure what each storage choice costs.

measure.py PROTO FILE.pcapng OUT.json
Every size is bytes on disk. Columns are compressed one by one, as a columnar file would.
"""
import io
import json
import os
import sqlite3
import struct
import subprocess
import sys
import tempfile
from collections import defaultdict

import numpy as np
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.parquet as pq
import zstandard as zstd

LEVELS = (3, 19)


def z(data: bytes, level: int) -> int:
    return len(zstd.ZstdCompressor(level=level).compress(data))


def cols_size(cols: dict, level: int) -> int:
    return sum(z(np.ascontiguousarray(c).tobytes(), level) for c in cols.values())


def zigzag16(a):
    a = a.astype(np.int64)
    return ((a << 1) ^ (a >> 63)).astype(np.uint32)


# ---------------------------------------------------------------- pcapng reader
def packets(buf):
    """Yield (block_offset, block_len, ts_us, frame) for every EPB."""
    off = 0
    n = len(buf)
    while off < n:
        btype, blen = struct.unpack_from("<II", buf, off)
        if btype == 6:
            _, hi, lo, cap, _ = struct.unpack_from("<IIIII", buf, off + 8)
            yield off, blen, (hi << 32) | lo, buf[off + 28 : off + 28 + cap]
        off += blen


def tcp(frame):
    ihl = (frame[14] & 0x0F) * 4
    t = 14 + ihl
    src, dst = bytes(frame[26:30]), bytes(frame[30:34])
    sport, dport, seq = struct.unpack_from("!HHI", frame, t)
    doff = (frame[t + 12] >> 4) * 4
    return src, sport, dst, dport, seq, bytes(frame[t + doff :])


class Flows:
    """Spots TCP retransmissions (a data segment whose bytes were already seen)."""

    def __init__(self):
        self.next = {}

    def retransmit(self, key, seq, length):
        nxt = self.next.get(key)
        if nxt is not None and length and (seq - nxt) & 0xFFFFFFFF > 0x7FFFFFFF:
            return True
        if length:
            self.next[key] = (seq + length) & 0xFFFFFFFF
        return False


# ---------------------------------------------------------------- decoders
def decode_polled(buf, proto):
    port = 502 if proto == "modbus" else 102
    flows = Flows()
    pend = {}
    devs = {}
    tx = []  # (ts, dev, lat, status, values bytes)
    pkt = []  # (block_off, block_len, ts, dev)
    retrans = []
    for boff, blen, ts, frame in packets(buf):
        src, sport, dst, dport, seq, pl = tcp(frame)
        server = dst if dport == port else src
        dev = devs.setdefault(server, len(devs))
        pkt.append((boff, blen, ts, dev))
        if flows.retransmit((src, sport), seq, len(pl)):
            retrans.append((ts, dev))
            continue
        if not pl:
            continue
        if proto == "modbus":
            tid, _, _, uid, fc = struct.unpack_from("!HHHBB", pl)
            key = (server, tid)
            if dport == port:
                pend[key] = ts
            elif key in pend:
                t0 = pend.pop(key)
                if fc & 0x80:
                    tx.append((t0, dev, ts - t0, pl[8], b""))
                else:
                    tx.append((t0, dev, ts - t0, 0, pl[9 : 9 + pl[8]]))
        else:
            s7 = pl[7:]
            ref = struct.unpack_from("!H", s7, 4)[0]
            key = (server, ref)
            if dport == port:
                pend[key] = ts
            elif key in pend:
                t0 = pend.pop(key)
                plen, dlen = struct.unpack_from("!HH", s7, 6)
                err = s7[10] << 8 | s7[11]
                data = s7[12 + plen : 12 + plen + dlen]
                vals = b"".join(data[i * 8 + 4 : i * 8 + 8] for i in range(len(data) // 8))
                tx.append((t0, dev, ts - t0, 1 if err else 0, vals))
    for (server, _), t0 in pend.items():  # requests never answered: timeouts
        tx.append((t0, devs[server], 0, 255, b""))
    tx.sort(key=lambda r: (r[1], r[0]))
    width = max(len(r[4]) for r in tx)
    n = len(tx)
    vals = np.zeros((n, width // (2 if proto == "modbus" else 4)), dtype=">u2" if proto == "modbus" else ">u4")
    for i, r in enumerate(tx):
        if r[4]:
            vals[i] = np.frombuffer(r[4], dtype=vals.dtype)
    return dict(
        ts=np.array([r[0] for r in tx], dtype=np.int64),
        dev=np.array([r[1] for r in tx], dtype=np.uint8),
        lat=np.array([r[2] for r in tx], dtype=np.uint32),
        status=np.array([r[3] for r in tx], dtype=np.uint8),
        vals=vals.astype(np.uint32 if proto == "s7" else np.uint16),
        pkt=np.array(pkt, dtype=np.int64),
        retrans=retrans,
    )


def decode_mqtt(buf):
    topics = {}
    rows = []
    pkt = []
    for boff, blen, ts, frame in packets(buf):
        src, sport, dst, dport, seq, pl = tcp(frame)
        pkt.append((boff, blen, ts, 0))
        if not pl or pl[0] >> 4 != 3:
            continue
        i, rl, mult = 1, 0, 1
        while True:
            b = pl[i]
            rl += (b & 0x7F) * mult
            mult <<= 7
            i += 1
            if not b & 0x80:
                break
        tl = struct.unpack_from("!H", pl, i)[0]
        topic = pl[i + 2 : i + 2 + tl].decode()
        payload = pl[i + 2 + tl : i + rl]
        rows.append((ts, topics.setdefault(topic, len(topics)), payload))
    return rows, topics, np.array(pkt, dtype=np.int64)


# ---------------------------------------------------------------- encodings
def polled_columns(d):
    """All decoded transactions, columnar: per device stream, ts as deltas."""
    ts, dev = d["ts"], d["dev"]
    first = np.r_[True, dev[1:] != dev[:-1]]
    dts = np.where(first, ts, np.diff(ts, prepend=0)).astype(np.int64)
    cols = dict(dev=dev, dts=dts.astype(np.int32) if dts[~first].max() < 2**31 else dts, lat=d["lat"], status=d["status"])
    vals = d["vals"]
    for j in range(vals.shape[1]):
        cols[f"v{j}"] = vals[:, j]
    return cols


def deadband(vals, ok, dev, db):
    """Hold each point at its last kept value until it moves more than db counts (lossy)."""
    out = vals.copy()
    for dv in np.unique(dev):
        idx = np.nonzero((dev == dv) & ok)[0]
        v = out[idx]
        for j in range(v.shape[1]):
            col = v[:, j]
            if np.count_nonzero(np.diff(col)) < len(col) // 2:
                continue
            kept = int(col[0])
            for i in range(1, len(col)):
                if abs(int(col[i]) - kept) > db:
                    kept = int(col[i])
                else:
                    col[i] = kept
        out[idx] = v
    return out


def change_only(d, value_ts_ms=False, db=0):
    """Values only when they differ from the previous good reading of the same point."""
    vals = d["vals"].astype(np.int64)
    if db:
        vals = deadband(vals, d["status"] == 0, d["dev"], db)
    ok = d["status"] == 0
    dev = d["dev"]
    rows_tx, rows_reg, rows_val = [], [], []
    for dv in np.unique(dev):
        idx = np.nonzero((dev == dv) & ok)[0]
        v = vals[idx]
        changed = np.vstack([np.ones((1, v.shape[1]), bool), v[1:] != v[:-1]])
        delta = np.vstack([v[:1], v[1:] - v[:-1]])
        for j in range(v.shape[1]):
            w = np.nonzero(changed[:, j])[0]
            rows_tx.append(idx[w])
            rows_reg.append(np.full(len(w), j))
            rows_val.append(delta[w, j])
    tx = np.concatenate(rows_tx)
    reg = np.concatenate(rows_reg)
    val = np.concatenate(rows_val)
    # rows are grouped by (device, point): store the point once per run, times as deltas
    run = np.r_[True, (reg[1:] != reg[:-1])]
    if value_ts_ms:
        t = d["ts"][tx] // 1000
        at = np.where(run, t, np.diff(t, prepend=0))
    else:
        at = np.where(run, tx, np.diff(tx, prepend=0))
    cols = dict(
        at=at.astype(np.int64 if np.abs(at).max() >= 2**31 else np.int32),
        val=zigzag16(val) if d["vals"].dtype == np.uint16 else zigzag16(val).astype(np.uint64),
        run_len=np.diff(np.r_[np.nonzero(run)[0], len(run)]).astype(np.uint32),
    )
    return cols, len(tx)


def timing_full(d):
    ts, dev = d["ts"], d["dev"]
    first = np.r_[True, dev[1:] != dev[:-1]]
    dts = np.where(first, ts, np.diff(ts, prepend=0))
    return dict(dev_runs=np.diff(np.r_[np.nonzero(first)[0], len(dev)]).astype(np.uint32), dts=dts.astype(np.int64), lat=d["lat"], status=d["status"])


def timing_summary(d, slow_us=50_000):
    """Per device and second: polls, min/median/max latency (10 us units); every anomaly kept whole."""
    sec = d["ts"] // 1_000_000
    key = d["dev"].astype(np.int64) * 10**7 + (sec - sec.min())
    order = np.argsort(key, kind="stable")
    key, lat = key[order], d["lat"][order]
    bounds = np.r_[0, np.nonzero(np.diff(key))[0] + 1, len(key)]
    n, lo, med, hi = [], [], [], []
    for a, b in zip(bounds[:-1], bounds[1:]):
        s = np.sort(lat[a:b])
        n.append(b - a)
        lo.append(s[0] // 10)
        med.append(s[len(s) // 2] // 10)
        hi.append(s[-1] // 10)
    bad = np.nonzero((d["status"] != 0) | (d["lat"] > slow_us))[0]
    cols = dict(
        n=np.array(n, np.uint8),
        lo=np.diff(np.array(lo, np.int64), prepend=0).astype(np.int32),
        med=np.diff(np.array(med, np.int64), prepend=0).astype(np.int32),
        hi=np.diff(np.array(hi, np.int64), prepend=0).astype(np.int32),
        bad_ts=d["ts"][bad],
        bad_dev=d["dev"][bad],
        bad_lat=d["lat"][bad],
        bad_status=d["status"][bad],
    )
    return cols, len(bad)


def anomaly_frames(buf, pkt, anomalies, window_us=2_000_000):
    """The raw pcapng blocks of each anomalous device within +-window of the anomaly."""
    keep = np.zeros(len(pkt), bool)
    ts, dev = pkt[:, 2], pkt[:, 3]
    for t, dv in anomalies:
        keep |= (dev == dv) & (ts >= t - window_us) & (ts <= t + window_us)
    out = io.BytesIO()
    out.write(buf[:48])  # SHB + IDB
    for boff, blen, _, _ in pkt[keep]:
        out.write(buf[boff : boff + blen])
    data = out.getvalue()
    return dict(packets=int(keep.sum()), bytes=len(data), zstd3=z(data, 3), zstd19=z(data, 19))


def containers(cols: dict, tag: str, tmp: str):
    """The same change-only columns stored as SQLite, Parquet (zstd) and Arrow IPC (zstd)."""
    n = max(len(c) for c in cols.values())
    table = pa.table({k: pa.array(np.ascontiguousarray(v)) for k, v in cols.items() if len(v) == n})
    res = {}
    p = os.path.join(tmp, f"{tag}.parquet")
    pq.write_table(table, p, compression="zstd", compression_level=9, use_dictionary=False)
    res["parquet_zstd9"] = os.path.getsize(p)
    p = os.path.join(tmp, f"{tag}.arrow")
    feather.write_feather(table, p, compression="zstd", compression_level=9)
    res["arrow_ipc_zstd9"] = os.path.getsize(p)
    p = os.path.join(tmp, f"{tag}.sqlite")
    db = sqlite3.connect(p)
    names = list(table.column_names)
    db.execute(f"create table t ({', '.join(names)})")
    db.executemany(f"insert into t values ({','.join('?' * len(names))})", zip(*(table.column(c).to_pylist() for c in names)))
    db.commit()
    db.execute("vacuum")
    db.close()
    res["sqlite"] = os.path.getsize(p)
    with open(p, "rb") as f:
        res["sqlite_zstd19"] = z(f.read(), 19)
    for f in os.listdir(tmp):
        os.remove(os.path.join(tmp, f))
    return res, n


def chunked(cols: dict, block=64 * 1024):
    return {f"{block // 1024}k": chunked1(cols, block), "4k": chunked1(cols, 4096)}


def chunked1(cols: dict, block):
    """Each column cut into independent ~64 KB blocks (random access), with and without a shared dictionary."""
    blocks = []
    for c in cols.values():
        b = np.ascontiguousarray(c).tobytes()
        blocks += [b[i : i + block] for i in range(0, len(b), block)]
    plain = sum(len(zstd.ZstdCompressor(level=19).compress(b)) for b in blocks)
    samples = [b[i : i + 4096] for b in blocks for i in range(0, len(b), 4096)][:2000]
    try:
        dic = zstd.train_dictionary(16 * 1024, samples)
        cz = zstd.ZstdCompressor(level=19, dict_data=dic)
        withdict = sum(len(cz.compress(b)) for b in blocks) + len(dic.as_bytes())
    except zstd.ZstdError:
        withdict = None
    return dict(blocks=len(blocks), zstd19=plain, zstd19_dict=withdict)


def zstd_cli(path):
    out = {}
    for lvl in LEVELS:
        r = subprocess.run(["zstd", "-q", "-c", "-T0", f"-{lvl}", path], capture_output=True, check=True)
        out[f"zstd{lvl}"] = len(r.stdout)
    r = subprocess.run(["zstd", "-q", "-c", "-T0", "-19", "--long=27", path], capture_output=True, check=True)
    out["zstd19_long"] = len(r.stdout)
    return out


# ---------------------------------------------------------------- main
def main(proto, path, out):
    buf = memoryview(open(path, "rb").read())
    res = dict(proto=proto, pcapng=len(buf), pcapng_compressed=zstd_cli(path))
    tmp = tempfile.mkdtemp(dir=os.path.dirname(out))
    if proto in ("modbus", "s7"):
        d = decode_polled(buf, proto)
        n = len(d["ts"])
        res["transactions"] = n
        res["values"] = int(d["vals"].size)
        # all events as JSON lines (what a naive "decoded log" would write)
        lines = "".join(
            json.dumps(dict(ts=int(t), dev=int(dv), lat=int(l), st=int(s), v=v.tolist()), separators=(",", ":")) + "\n"
            for t, dv, l, s, v in zip(d["ts"], d["dev"], d["lat"], d["status"], d["vals"])
        ).encode()
        res["events_all_jsonl"] = dict(raw=len(lines), **{f"zstd{l}": z(lines, l) for l in LEVELS})
        del lines
        cols = polled_columns(d)
        res["events_all_columnar"] = dict(raw=sum(c.nbytes for c in cols.values()), **{f"zstd{l}": cols_size(cols, l) for l in LEVELS})
        ch, nchg = change_only(d)
        tf = timing_full(d)
        res["changes"] = nchg
        res["change_only_full_timing"] = dict(
            values_raw=sum(c.nbytes for c in ch.values()),
            timing_raw=sum(c.nbytes for c in tf.values()),
            **{f"values_zstd{l}": cols_size(ch, l) for l in LEVELS},
            **{f"timing_zstd{l}": cols_size(tf, l) for l in LEVELS},
        )
        if proto == "modbus":
            chd, nd = change_only(d, db=4)
            res["change_only_deadband4_full_timing"] = dict(changes=nd, values_zstd19=cols_size(chd, 19), timing_zstd19=cols_size(tf, 19))
        ch2, _ = change_only(d, value_ts_ms=True)
        ts_cols, nbad = timing_summary(d)
        res["change_only_summary_timing"] = dict(
            values_zstd19=cols_size(ch2, 19), timing_zstd19=cols_size(ts_cols, 19), anomalies_kept_whole=nbad
        )
        anomalies = [(int(t), int(dv)) for t, dv, l, s in zip(d["ts"], d["dev"], d["lat"], d["status"]) if s or l > 50_000]
        anomalies += d["retrans"]
        res["anomaly_count"] = len(anomalies)
        res["raw_frames_around_anomalies_2s"] = anomaly_frames(buf, d["pkt"], anomalies)
        res["containers_change_values"], _ = containers(ch, "chg", tmp)
        res["chunked_64k_change_values"] = chunked(ch)
        # sensitivity: how much of the change-only cost is the noisy points
        frac = float((np.diff(d["vals"].astype(np.int64), axis=0) != 0).mean())
        res["share_of_values_changed"] = round(frac, 4)
    else:
        rows, topics, pkt = decode_mqtt(buf)
        res["publishes"] = len(rows)
        res["topics"] = len(topics)
        lines = "".join(json.dumps(dict(ts=t, topic=k, payload=p.decode()), separators=(",", ":")) + "\n" for t, k, p in rows).encode()
        res["events_all_jsonl"] = dict(raw=len(lines), **{f"zstd{l}": z(lines, l) for l in LEVELS})
        # columnar: topic id per message, ts deltas per topic, payload split into its fields
        rows.sort(key=lambda r: (r[1], r[0]))
        ts = np.array([r[0] for r in rows], np.int64)
        tid = np.array([r[1] for r in rows], np.uint16)
        parsed = [json.loads(r[2]) for r in rows]
        v = np.array([p["v"] for p in parsed], np.float64)
        q = np.array([p["q"] for p in parsed], np.uint8)
        pts = np.array([p["ts"] for p in parsed], np.int64) - ts // 1000  # payload clock vs capture clock
        first = np.r_[True, tid[1:] != tid[:-1]]
        dts = np.where(first, ts, np.diff(ts, prepend=0))
        dict_bytes = sum(len(k) for k in topics) + 2 * len(topics)
        cols = dict(tid=tid, dts=dts, v=v, q=q, pts=pts.astype(np.int16))
        res["events_all_columnar"] = dict(raw=sum(c.nbytes for c in cols.values()) + dict_bytes, **{f"zstd{l}": cols_size(cols, l) + dict_bytes for l in LEVELS})
        chg = np.r_[True, (v[1:] != v[:-1]) | (q[1:] != q[:-1])] | first
        res["changes"] = int(chg.sum())
        idx = np.nonzero(chg)[0]
        ccols = dict(tid_runs=np.diff(np.r_[np.nonzero(first[idx])[0], len(idx)]).astype(np.uint32), dts=np.where(first[idx], ts[idx], np.diff(ts[idx], prepend=0)), v=v[idx], q=q[idx])
        timing = dict(dts=dts, pts=pts.astype(np.int16))
        res["change_only_full_timing"] = dict(values_zstd19=cols_size(ccols, 19) + dict_bytes, timing_zstd19=cols_size(timing, 19))
        # summary timing: per topic per minute message count and longest gap
        minute = ts // 60_000_000
        key = tid.astype(np.int64) * 10**6 + minute - minute.min()
        _, counts = np.unique(key, return_counts=True)
        gaps = np.diff(ts, prepend=ts[0])
        gaps[first] = 0
        maxgap = np.maximum.reduceat(gaps, np.r_[0, np.nonzero(np.diff(key))[0] + 1]) // 1000
        res["change_only_summary_timing"] = dict(values_zstd19=cols_size(ccols, 19) + dict_bytes, timing_zstd19=z(counts.astype(np.uint8).tobytes(), 19) + z(maxgap.astype(np.uint32).tobytes(), 19))
        res["containers_change_values"], _ = containers(dict(dts=ccols["dts"], v=ccols["v"], q=ccols["q"]), "chg", tmp)
        res["chunked_64k_change_values"] = chunked(ccols)
    os.rmdir(tmp)
    json.dump(res, open(out, "w"), indent=1)
    print(json.dumps(res, indent=1))


if __name__ == "__main__":
    main(*sys.argv[1:4])
