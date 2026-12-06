"""bparzella/secsgem's GemHostHandler as the GEM host, against mt-secsgem's equipment simulator
(`cargo run -p mt-secsgem --example gem_sim -- 5040 127.0.0.1 --alarm-cycle`).

    python host.py [port]

Prints one PASS or FAIL line per check; exits 1 when a check failed.
"""

import logging
import os
import queue
import sys
import time

import secsgem.common
import secsgem.gem
import secsgem.hsms
import secsgem.secs

SV_CONTROL_STATE, SV_CHAMBER_PRESSURE, SV_WAFER_COUNT, SV_ACTIVE_PPID = 2, 10, 12, 13
EC_PROCESS_TIME, EC_MAX_WAFERS = 1002, 1004
CE_STARTED, CE_STOPPED, ALARM_DOOR_OPEN = 100, 102, 2

results = {"pass": 0, "fail": 0}


def check(name, ok, detail):
    results["pass" if ok else "fail"] += 1
    print(f"{'PASS' if ok else 'FAIL'} {name} {' '.join(str(detail).split())}", flush=True)


def connect(port):
    settings = secsgem.hsms.HsmsSettings(
        address="127.0.0.1",
        port=port,
        connect_mode=secsgem.hsms.HsmsConnectMode.ACTIVE,
        device_type=secsgem.common.DeviceType.HOST,
        session_id=0,
    )
    host = secsgem.gem.GemHostHandler(settings)
    host.events_q = queue.Queue()
    host.alarms_q = queue.Queue()
    host.events.collection_event_received += lambda data: host.events_q.put(data)
    host.events.alarm_received += lambda data: host.alarms_q.put(data)
    host.enable()
    return host


def call(host, stream, function, data=None):
    sf = host.stream_function(stream, function)
    msg = host.send_and_waitfor_response(sf() if data is None else sf(data))
    return host.settings.streams_functions.decode(msg).get()


def take(q, seconds, pick):
    end = time.monotonic() + seconds
    while (left := end - time.monotonic()) > 0:
        try:
            item = q.get(timeout=left)
        except queue.Empty:
            return None
        if pick(item):
            return item
    return None


def sv(host, svid):
    return call(host, 1, 3, [svid])[0]


def main():
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 5040
    logging.basicConfig(level=logging.DEBUG if os.environ.get("INTEROP_VERBOSE") else logging.WARNING)
    host = connect(port)
    ok = host.waitfor_communicating(30)
    check("hsms-select", ok, f"communicating with 127.0.0.1:{port}: {ok}")
    if not ok:
        finish(host)

    r = call(host, 1, 13, [])
    check("S1F13", r["COMMACK"] == 0 and r["MDLN"][0] != "", r)

    r = call(host, 1, 3, [SV_CONTROL_STATE, SV_WAFER_COUNT])
    check("S1F3", len(r) == 2 and r[1] >= 0, r)
    check("remote-control-state", r[0] == 5, f"ControlState SV = {r[0]} (5 = online remote)")

    r = call(host, 1, 11, [SV_CONTROL_STATE, SV_CHAMBER_PRESSURE])
    check("S1F11", [x["SVNAME"] for x in r] == ["ControlState", "ChamberPressure"] and r[1]["UNITS"] == "mTorr", r)

    r = call(host, 2, 13, [EC_MAX_WAFERS])
    check("S2F13", len(r) == 1 and r[0] > 0, r)

    r = call(host, 2, 29, [EC_MAX_WAFERS])
    check("S2F29", r[0]["ECNAME"] == "MaxWafersPerLot" and r[0]["ECMIN"] == 1 and r[0]["ECMAX"] == 25, r)

    U4 = secsgem.secs.variables.U4
    r = call(host, 2, 15, [{"ECID": EC_MAX_WAFERS, "ECV": U4(10)}, {"ECID": EC_PROCESS_TIME, "ECV": U4(600)}])
    back = call(host, 2, 13, [EC_MAX_WAFERS])
    check("S2F15-accept", r == 0 and back[0] == 10, f"EAC {r}, read back {back}")

    r = call(host, 2, 15, [{"ECID": EC_MAX_WAFERS, "ECV": U4(99)}])
    back = call(host, 2, 13, [EC_MAX_WAFERS])
    check("S2F15-out-of-range", r == 3 and back[0] == 10, f"EAC {r}, read back {back}")

    r = call(host, 2, 15, [{"ECID": 9999, "ECV": U4(1)}])
    check("S2F15-unknown", r == 1, f"EAC {r}")

    r = call(host, 2, 33, {"DATAID": 1, "DATA": [{"RPTID": 1, "VID": [SV_WAFER_COUNT, SV_ACTIVE_PPID]}]})
    check("S2F33", r == 0, f"DRACK {r}")
    host.report_subscriptions[1] = [SV_WAFER_COUNT, SV_ACTIVE_PPID]  # for GemHostHandler's S6F11 decoding

    r = call(host, 2, 35, {"DATAID": 2, "DATA": [{"CEID": CE_STARTED, "RPTID": [1]}, {"CEID": CE_STOPPED, "RPTID": [1]}]})
    check("S2F35", r == 0, f"LRACK {r}")

    r = call(host, 2, 37, {"CEED": True, "CEID": [CE_STARTED, CE_STOPPED]})
    check("S2F37", r == 0, f"ERACK {r}")

    r = host.enable_alarm(ALARM_DOOR_OPEN)
    check("S5F3", r == 0, f"ACKC5 {r}")

    r = host.send_remote_command("START", [["PPID", "ETCH_SIO2"]]).get()
    check("S2F41-START", r["HCACK"] == 0, r)
    ev = take(host.events_q, 10, lambda d: d["ceid"].get() == CE_STARTED)
    check("S6F11-started", ev is not None and ev["values"][1]["value"] == "ETCH_SIO2",
          ev and {"ceid": ev["ceid"].get(), "values": ev["values"]})

    r = host.send_remote_command("STOP", []).get()
    check("S2F41-STOP", r["HCACK"] == 0, r)
    ev = take(host.events_q, 10, lambda d: d["ceid"].get() == CE_STOPPED)
    check("S6F11-stopped", ev is not None and len(ev["values"]) == 2,
          ev and {"ceid": ev["ceid"].get(), "values": ev["values"]})

    r = host.send_remote_command("NOPE", []).get()
    check("S2F41-unknown", r["HCACK"] == 1, r)

    al = take(host.alarms_q, 15, lambda d: d["alid"].get() == ALARM_DOOR_OPEN)
    check("S5F1", al is not None, al and {"alid": al["alid"].get(), "code": al["code"].get(), "text": al["text"].get()})

    r = host.list_alarms()
    check("S5F5", len(r) == 3, r)

    r = host.go_offline()
    state = sv(host, SV_CONTROL_STATE)
    refused = host.send_remote_command("START", []).get()
    check("S1F15-offline", r == 0 and state == 3 and refused["HCACK"] == 2,
          f"OFLACK {r}, ControlState {state}, START while offline HCACK {refused['HCACK']}")

    r = host.go_online()
    state = sv(host, SV_CONTROL_STATE)
    check("S1F17-online", r == 0 and state == 5, f"ONLACK {r}, ControlState {state}")

    # Link loss: drop this session and connect again, as a host does after a network fault.
    host.disable()
    time.sleep(0.5)
    again = connect(port)
    try:
        ok = again.waitfor_communicating(30)
        r = call(again, 1, 13, []) if ok else None
        state = sv(again, SV_CONTROL_STATE) if ok else None
        check("reconnect", ok and r["COMMACK"] == 0, f"S1F13 {r}, ControlState {state}")
    except Exception as e:  # noqa: BLE001 (any failure is the check's result)
        check("reconnect", False, repr(e))
    finish(again)


def finish(host):
    host.disable()
    print(f"RESULT pass={results['pass']} fail={results['fail']}", flush=True)
    sys.exit(0 if results["fail"] == 0 else 1)


if __name__ == "__main__":
    try:
        main()
    except Exception as e:  # noqa: BLE001
        check("unexpected-exception", False, repr(e))
        print(f"RESULT pass={results['pass']} fail={results['fail']}", flush=True)
        sys.exit(1)
