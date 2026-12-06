"""The interop equipment profile (interop/README.md) on bparzella/secsgem's GemEquipmentHandler.

    python equipment.py [port]

secsgem's own GEM layer answers everything here; this file only declares the variables,
constant, events, alarm and remote commands, and wires START, STOP and DROP to them.
"""

import logging
import sys
import threading
import time

import secsgem.common
import secsgem.gem
import secsgem.hsms
import secsgem.secs

SV_TEMPERATURE, SV_STATUS, EC_SETPOINT = 1101, 1102, 2001
CE_STARTED, CE_STOPPED, CE_ALARM_ON, CE_ALARM_OFF, ALARM = 3001, 3002, 3011, 3012, 4001


class Equipment(secsgem.gem.GemEquipmentHandler):
    def __init__(self, settings):
        super().__init__(settings)
        self._mdln, self._softrev = "INTEROP", "1.0"  # no public setter in 0.3.0
        self.status = "IDLE"
        self.status_variables.update({
            SV_TEMPERATURE: secsgem.gem.StatusVariable(SV_TEMPERATURE, "Temperature", "C", secsgem.secs.variables.U4),
            SV_STATUS: secsgem.gem.StatusVariable(SV_STATUS, "Status", "", secsgem.secs.variables.String),
        })
        self.equipment_constants.update({
            EC_SETPOINT: secsgem.gem.EquipmentConstant(
                EC_SETPOINT, "Setpoint", 0, 100, 50, "C", secsgem.secs.variables.U4, use_callback=False,
            ),
        })
        self.collection_events.update({
            CE_STARTED: secsgem.gem.CollectionEvent(CE_STARTED, "ProcessStarted", []),
            CE_STOPPED: secsgem.gem.CollectionEvent(CE_STOPPED, "ProcessStopped", []),
            CE_ALARM_ON: secsgem.gem.CollectionEvent(CE_ALARM_ON, "OverheatSet", []),
            CE_ALARM_OFF: secsgem.gem.CollectionEvent(CE_ALARM_OFF, "OverheatCleared", []),
        })
        self.alarms.update({
            ALARM: secsgem.gem.Alarm(ALARM, "Overheat", "Overheat", 2, CE_ALARM_ON, CE_ALARM_OFF),
        })
        self.remote_commands.clear()
        self.remote_commands.update({
            "START": secsgem.gem.RemoteCommand("START", "Start", ["PPID"], CE_STARTED),
            "STOP": secsgem.gem.RemoteCommand("STOP", "Stop", [], CE_STOPPED),
            "DROP": secsgem.gem.RemoteCommand("DROP", "Drop the link", [], CE_STOPPED),
        })

    def on_sv_value_request(self, svid, status_variable):
        if status_variable.svid == SV_TEMPERATURE:
            return secsgem.secs.variables.U4(80 if self.status == "RUNNING" else 25)
        if status_variable.svid == SV_STATUS:
            return secsgem.secs.variables.String(self.status)
        return status_variable.value_type(status_variable.value)

    # The callbacks run on secsgem's receive thread, before it sends the command's event; the
    # alarm is sent a moment later from another thread so that S5F1's reply can be received.
    def _on_rcmd_START(self, PPID=None):  # noqa: N802,N803 (secsgem finds it by name)
        self.status = "RUNNING"
        threading.Timer(0.2, self.set_alarm, args=(ALARM,)).start()

    def _on_rcmd_STOP(self):  # noqa: N802
        self.status = "IDLE"
        threading.Timer(0.2, self.clear_alarm, args=(ALARM,)).start()

    def _on_rcmd_DROP(self):  # noqa: N802
        def drop():
            time.sleep(0.3)
            self.disable()
            time.sleep(1.0)
            self.enable()
            print("secsgem equipment listening again", flush=True)

        threading.Thread(target=drop, daemon=True).start()


def main():
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 5030
    logging.basicConfig(level=logging.INFO, format="[secsgem] %(asctime)s %(name)s %(message)s")
    settings = secsgem.hsms.HsmsSettings(
        address="127.0.0.1",
        port=port,
        connect_mode=secsgem.hsms.HsmsConnectMode.PASSIVE,
        device_type=secsgem.common.DeviceType.EQUIPMENT,
        session_id=0,
    )
    equipment = Equipment(settings)
    equipment.enable()
    print(f"secsgem equipment listening on 127.0.0.1:{port}", flush=True)
    try:
        while True:
            time.sleep(1)
    except KeyboardInterrupt:
        equipment.disable()


if __name__ == "__main__":
    main()
