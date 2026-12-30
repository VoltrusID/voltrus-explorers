//! A simulated machine on the virtual bus: a diesel genset with an engine ECU (J1939, 29-bit),
//! a generator controller and a cooling pump drive (11-bit, described by [`SIM_DBC`]), a CANopen
//! I/O node with a heartbeat, and OBD-II answers on 0x7E8. Values move with a throttle the user sets.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

use crate::bus::{BusEvent, CanHandle, CanSender, VirtualBus};
use crate::error::CanError;
use crate::dbc::{Dbc, encode_message};
use crate::frame::CanFrame;

/// The simulator's DBC: load it in the app to decode what the simulator sends.
pub const SIM_DBC: &str = r#"VERSION "Voltrus CAN Explorer simulator 1"

NS_ :
	CM_
	BA_DEF_
	BA_
	VAL_

BS_:

BU_: ECU GEN PUMP IO BMS Tester

BO_ 2364539904 EEC1: 8 ECU
 SG_ EngTorqueMode : 0|4@1+ (1,0) [0|15] "" Tester
 SG_ DriverDemandTorque : 8|8@1+ (1,-125) [-125|125] "%" Tester
 SG_ ActualTorque : 16|8@1+ (1,-125) [-125|125] "%" Tester
 SG_ EngineSpeed : 24|16@1+ (0.125,0) [0|8031.875] "rpm" Tester

BO_ 2566843904 ET1: 8 ECU
 SG_ CoolantTemp : 0|8@1+ (1,-40) [-40|210] "degC" Tester
 SG_ FuelTemp : 8|8@1+ (1,-40) [-40|210] "degC" Tester
 SG_ OilTemp : 16|16@1+ (0.03125,-273) [-273|1734.96875] "degC" Tester

BO_ 2566844160 EFLP1: 8 ECU
 SG_ OilPressure : 24|8@1+ (4,0) [0|1000] "kPa" Tester

BO_ 2566841600 HOURS: 8 ECU
 SG_ EngineHours : 0|32@1+ (0.05,0) [0|210554060.75] "h" Tester

BO_ 2566834688 DM1: 8 ECU
 SG_ MalfunctionLamp : 6|2@1+ (1,0) [0|3] "" Tester
 SG_ AmberLamp : 10|2@1+ (1,0) [0|3] "" Tester
 SG_ SPN : 16|19@1+ (1,0) [0|524287] "" Tester
 SG_ FMI : 35|5@1+ (1,0) [0|31] "" Tester
 SG_ OccurrenceCount : 48|7@1+ (1,0) [0|126] "" Tester

BO_ 801 GenStatus: 8 GEN
 SG_ Voltage : 7|16@0+ (0.1,0) [0|6553.5] "V" Tester
 SG_ Frequency : 23|16@0+ (0.01,0) [0|655.35] "Hz" Tester
 SG_ Current : 39|16@0+ (0.1,0) [0|6553.5] "A" Tester
 SG_ Breaker : 48|2@1+ (1,0) [0|3] "" Tester
 SG_ GenState : 52|4@1+ (1,0) [0|15] "" Tester

BO_ 802 GenPower: 8 GEN
 SG_ ActivePower : 0|32@1- (0.1,0) [-214748364.8|214748364.7] "kW" Tester
 SG_ PowerFactor : 32|16@1- (0.001,0) [-1|1] "" Tester

BO_ 1040 PumpDrive: 8 PUMP
 SG_ Mode M : 0|8@1+ (1,0) [0|255] "" Tester
 SG_ Speed m0 : 8|16@1+ (1,0) [0|65535] "rpm" Tester
 SG_ Flow m0 : 24|16@1+ (0.1,0) [0|6553.5] "l/min" Tester
 SG_ MotorTemp m1 : 8|8@1+ (1,-40) [-40|215] "degC" Tester
 SG_ FaultCode m1 : 16|16@1+ (1,0) [0|65535] "" Tester

BO_ 1296 PumpCommand: 8 Tester
 SG_ SpeedSetpoint : 0|16@1+ (1,0) [0|3000] "rpm" PUMP
 SG_ Enable : 16|1@1+ (1,0) [0|1] "" PUMP

BO_ 1297 ThrottleCommand: 8 Tester
 SG_ Throttle : 0|8@1+ (0.5,0) [0|100] "%" ECU

BO_ 0 NMT_Command: 2 Tester
 SG_ NmtCommand : 0|8@1+ (1,0) [0|255] "" IO
 SG_ NmtNode : 8|8@1+ (1,0) [0|127] "" IO

BO_ 1809 IO_Heartbeat: 1 IO
 SG_ NmtState : 0|7@1+ (1,0) [0|127] "" Tester

BO_ 401 IO_TPDO1: 4 IO
 SG_ DI_Running : 0|1@1+ (1,0) [0|1] "" Tester
 SG_ DI_BreakerClosed : 1|1@1+ (1,0) [0|1] "" Tester
 SG_ DI_Fault : 2|1@1+ (1,0) [0|1] "" Tester
 SG_ AI_Coolant : 16|16@1+ (0.1,0) [0|6553.5] "degC" Tester

BO_ 1553 IO_SDO_Request: 8 Tester
 SG_ SdoCommand : 0|8@1+ (1,0) [0|255] "" IO
 SG_ SdoIndex : 8|16@1+ (1,0) [0|65535] "" IO
 SG_ SdoSubIndex : 24|8@1+ (1,0) [0|255] "" IO
 SG_ SdoData : 32|32@1+ (1,0) [0|4294967295] "" IO

BO_ 1425 IO_SDO_Response: 8 IO
 SG_ SdoCommand : 0|8@1+ (1,0) [0|255] "" Tester
 SG_ SdoIndex : 8|16@1+ (1,0) [0|65535] "" Tester
 SG_ SdoSubIndex : 24|8@1+ (1,0) [0|255] "" Tester
 SG_ SdoData : 32|32@1+ (1,0) [0|4294967295] "" Tester

BO_ 2015 OBD2_Request: 8 Tester
 SG_ ObdLength : 0|8@1+ (1,0) [0|7] "" ECU
 SG_ ObdService : 8|8@1+ (1,0) [0|255] "" ECU
 SG_ ObdPid : 16|8@1+ (1,0) [0|255] "" ECU

BO_ 2016 OBD2_RequestEcu: 8 Tester
 SG_ ObdLength : 0|8@1+ (1,0) [0|7] "" ECU
 SG_ ObdService : 8|8@1+ (1,0) [0|255] "" ECU
 SG_ ObdPid : 16|8@1+ (1,0) [0|255] "" ECU

BO_ 2024 OBD2_Response: 8 ECU
 SG_ ObdLength : 0|8@1+ (1,0) [0|7] "" Tester
 SG_ ObdService : 8|8@1+ (1,0) [0|255] "" Tester
 SG_ ObdPid M : 16|8@1+ (1,0) [0|255] "" Tester
 SG_ PidsSupported_01_20 m0 : 31|32@0+ (1,0) [0|4294967295] "" Tester
 SG_ EngineLoad m4 : 24|8@1+ (0.392157,0) [0|100] "%" Tester
 SG_ CoolantTemp m5 : 24|8@1+ (1,-40) [-40|215] "degC" Tester
 SG_ EngineRpm m12 : 31|16@0+ (0.25,0) [0|16383.75] "rpm" Tester
 SG_ VehicleSpeed m13 : 24|8@1+ (1,0) [0|255] "km/h" Tester
 SG_ ThrottlePosition m17 : 24|8@1+ (0.392157,0) [0|100] "%" Tester
 SG_ FuelLevel m47 : 24|8@1+ (0.392157,0) [0|100] "%" Tester

CM_ BO_ 2364539904 "J1939 PGN 61444 Electronic Engine Controller 1, from the engine (SA 00).";
CM_ BO_ 2566843904 "J1939 PGN 65262 Engine Temperature 1.";
CM_ BO_ 2566844160 "J1939 PGN 65263 Engine Fluid Level/Pressure 1.";
CM_ BO_ 2566841600 "J1939 PGN 65253 Engine Hours.";
CM_ BO_ 2566834688 "J1939 PGN 65226 DM1, single-frame form with one trouble code.";
CM_ BO_ 1184 "Battery pack (CAN FD, 64 bytes, bit rate switch). CellPage selects which 16 of the 64 cell voltages the frame carries.";
CM_ BO_ 1040 "Cooling pump drive. Mode 0: speed and flow, mode 1: motor temperature and fault code.";
CM_ BO_ 1296 "Send this to the simulator to set the pump speed.";
BO_ 1184 BatteryPackFD: 64 BMS
 SG_ CellPage M : 0|8@1+ (1,0) [0|3] "" Tester
 SG_ PackVoltage : 8|16@1+ (0.01,0) [0|655.35] "V" Tester
 SG_ PackCurrent : 24|16@1- (0.1,0) [-3276.8|3276.7] "A" Tester
 SG_ SOC : 40|8@1+ (0.5,0) [0|100] "%" Tester
 SG_ SOH : 48|8@1+ (0.5,0) [0|100] "%" Tester
 SG_ TempMin : 56|8@1+ (1,-40) [-40|215] "degC" Tester
 SG_ TempMax : 64|8@1+ (1,-40) [-40|215] "degC" Tester
 SG_ CellVoltMin : 72|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ CellVoltMax : 88|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ PackState : 104|4@1+ (1,0) [0|15] "" Tester
 SG_ BalancingActive : 108|1@1+ (1,0) [0|1] "" Tester
 SG_ ContactorClosed : 109|1@1+ (1,0) [0|1] "" Tester
 SG_ CellMinIndex : 112|8@1+ (1,0) [1|64] "" Tester
 SG_ CellMaxIndex : 120|8@1+ (1,0) [1|64] "" Tester
 SG_ InsulationRes : 128|16@1+ (1,0) [0|65535] "kOhm" Tester
 SG_ Cell01 m0 : 192|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell02 m0 : 208|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell03 m0 : 224|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell04 m0 : 240|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell05 m0 : 256|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell06 m0 : 272|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell07 m0 : 288|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell08 m0 : 304|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell09 m0 : 320|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell10 m0 : 336|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell11 m0 : 352|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell12 m0 : 368|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell13 m0 : 384|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell14 m0 : 400|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell15 m0 : 416|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell16 m0 : 432|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell17 m1 : 192|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell18 m1 : 208|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell19 m1 : 224|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell20 m1 : 240|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell21 m1 : 256|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell22 m1 : 272|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell23 m1 : 288|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell24 m1 : 304|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell25 m1 : 320|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell26 m1 : 336|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell27 m1 : 352|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell28 m1 : 368|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell29 m1 : 384|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell30 m1 : 400|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell31 m1 : 416|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell32 m1 : 432|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell33 m2 : 192|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell34 m2 : 208|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell35 m2 : 224|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell36 m2 : 240|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell37 m2 : 256|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell38 m2 : 272|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell39 m2 : 288|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell40 m2 : 304|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell41 m2 : 320|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell42 m2 : 336|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell43 m2 : 352|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell44 m2 : 368|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell45 m2 : 384|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell46 m2 : 400|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell47 m2 : 416|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell48 m2 : 432|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell49 m3 : 192|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell50 m3 : 208|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell51 m3 : 224|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell52 m3 : 240|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell53 m3 : 256|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell54 m3 : 272|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell55 m3 : 288|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell56 m3 : 304|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell57 m3 : 320|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell58 m3 : 336|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell59 m3 : 352|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell60 m3 : 368|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell61 m3 : 384|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell62 m3 : 400|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell63 m3 : 416|16@1+ (0.001,0) [0|65.535] "V" Tester
 SG_ Cell64 m3 : 432|16@1+ (0.001,0) [0|65.535] "V" Tester

CM_ BO_ 1297 "Send this to the simulator to set the engine throttle.";
CM_ BO_ 0 "CANopen NMT command (node 0: all nodes).";
CM_ BO_ 1809 "CANopen heartbeat of the I/O node (node id 0x11); NmtState 0 is the boot-up message.";
CM_ BO_ 401 "CANopen TPDO1 of the I/O node: digital inputs and the coolant temperature input.";
CM_ BO_ 1553 "CANopen SDO request to the I/O node (expedited upload: command 0x40).";
CM_ BO_ 1425 "CANopen SDO response of the I/O node (0x43: 4 bytes uploaded, 0x80: abort with the abort code in SdoData).";
CM_ BO_ 2015 "OBD-II functional request (service 01 PIDs 00, 04, 05, 0C, 0D, 11, 2F are answered).";
CM_ BO_ 2016 "OBD-II physical request to the engine ECU.";
CM_ BO_ 2024 "OBD-II response of the engine ECU, multiplexed by PID.";
CM_ SG_ 2364539904 EngineSpeed "Actual engine speed.";
CM_ SG_ 801 Breaker "Generator breaker position.";
BA_DEF_ BO_ "GenMsgCycleTime" INT 0 65535;
BA_DEF_ BO_ "VFrameFormat" ENUM "StandardCAN","ExtendedCAN","reserved","reserved","reserved","reserved","reserved","reserved","reserved","reserved","reserved","reserved","reserved","reserved","StandardCAN_FD","ExtendedCAN_FD";
BA_DEF_ BO_ "CANFD_BRS" ENUM "0","1";
BA_DEF_DEF_ "VFrameFormat" "StandardCAN";
BA_DEF_DEF_ "CANFD_BRS" "0";
BA_ "GenMsgCycleTime" BO_ 2364539904 20;
BA_ "GenMsgCycleTime" BO_ 2566843904 1000;
BA_ "GenMsgCycleTime" BO_ 2566844160 500;
BA_ "GenMsgCycleTime" BO_ 2566841600 1000;
BA_ "GenMsgCycleTime" BO_ 2566834688 1000;
BA_ "GenMsgCycleTime" BO_ 801 100;
BA_ "GenMsgCycleTime" BO_ 802 100;
BA_ "GenMsgCycleTime" BO_ 1040 50;
BA_ "GenMsgCycleTime" BO_ 1184 100;
BA_ "GenMsgCycleTime" BO_ 1809 1000;
BA_ "GenMsgCycleTime" BO_ 401 200;
BA_ "VFrameFormat" BO_ 1184 14;
BA_ "CANFD_BRS" BO_ 1184 1;
VAL_ 2364539904 EngTorqueMode 0 "Low idle governor" 1 "Accelerator pedal" 2 "Cruise control" 3 "PTO governor" 15 "Not available" ;
VAL_ 801 Breaker 0 "Open" 1 "Closed" 2 "Tripped" 3 "Not available" ;
VAL_ 801 GenState 0 "Stopped" 1 "Starting" 2 "Warm-up" 3 "Running" 4 "Cool-down" 5 "Fault" ;
VAL_ 1040 Mode 0 "Process data" 1 "Diagnostics" ;
VAL_ 1184 PackState 0 "Standby" 1 "Charging" 2 "Discharging" 3 "Fault" ;
VAL_ 0 NmtCommand 1 "Start" 2 "Stop" 128 "Enter pre-operational" 129 "Reset node" 130 "Reset communication" ;
VAL_ 1809 NmtState 0 "Boot-up" 4 "Stopped" 5 "Operational" 127 "Pre-operational" ;
VAL_ 1553 SdoCommand 64 "Upload request" 35 "Download 4 bytes" 43 "Download 2 bytes" 47 "Download 1 byte" ;
VAL_ 1425 SdoCommand 67 "Upload 4 bytes" 75 "Upload 2 bytes" 79 "Upload 1 byte" 96 "Download done" 128 "Abort" ;
VAL_ 2015 ObdService 1 "Current data" 2 "Freeze frame" 3 "Trouble codes" 9 "Vehicle information" ;
VAL_ 2016 ObdService 1 "Current data" 2 "Freeze frame" 3 "Trouble codes" 9 "Vehicle information" ;
VAL_ 2024 ObdService 65 "Current data" 66 "Freeze frame" 67 "Trouble codes" 73 "Vehicle information" ;
"#;

/// CANopen node id of the simulated I/O module.
pub const CANOPEN_NODE: u8 = 0x11;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimState {
    pub running: bool,
    /// 0 to 100 %.
    pub throttle: f64,
    pub breaker_closed: bool,
    pub pump_enabled: bool,
    pub pump_setpoint: f64,
    /// Raise an active trouble code (SPN 110 coolant temperature, FMI 0) in DM1.
    pub fault: bool,
    /// Multiplies every message rate; 1.0 is the DBC cycle times.
    pub rate: f64,
    /// Frames sent since start.
    pub sent: u64,
    // Live values, for the dashboard.
    pub rpm: f64,
    pub coolant: f64,
    pub oil_pressure: f64,
    pub load_kw: f64,
    pub frequency: f64,
    pub pump_speed: f64,
    pub hours: f64,
    /// Send the CAN FD battery pack message (BatteryPackFD, 0x4A0).
    pub fd_battery: bool,
    /// Battery state of charge, %.
    pub soc: f64,
    /// Battery current, A: positive charging.
    pub pack_current: f64,
    pub pack_voltage: f64,
    pub pack_temp: f64,
}

impl Default for SimState {
    fn default() -> Self {
        SimState {
            running: true,
            throttle: 30.0,
            breaker_closed: true,
            pump_enabled: true,
            pump_setpoint: 1450.0,
            fault: false,
            rate: 1.0,
            sent: 0,
            rpm: 0.0,
            coolant: 25.0,
            oil_pressure: 0.0,
            load_kw: 0.0,
            frequency: 0.0,
            pump_speed: 0.0,
            hours: 1234.5,
            fd_battery: true,
            soc: 62.0,
            pack_current: 0.0,
            pack_voltage: 0.0,
            pack_temp: 24.0,
        }
    }
}

/// Changes the user can make from the dashboard.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SimAction {
    SetRunning { running: bool },
    SetThrottle { value: f64 },
    SetBreaker { closed: bool },
    SetPump { enabled: bool, setpoint: f64 },
    SetFault { active: bool },
    SetRate { rate: f64 },
    SetFdBattery { enabled: bool },
}

pub struct Simulator {
    state: Arc<Mutex<SimState>>,
    task: JoinHandle<()>,
    handle: Option<CanHandle>,
}

impl Simulator {
    /// Attaches the simulator to `bus` and starts sending.
    pub fn start(bus: &VirtualBus) -> Simulator {
        Self::start_on(bus.attach())
    }

    /// Runs the simulator on an open bus: a virtual bus node, or a SocketCAN interface such as `vcan0` so that other
    /// programs on the machine (and CAN Explorer connected to the same interface) see its frames.
    pub fn start_on(mut handle: CanHandle) -> Simulator {
        let events = handle.take_events().expect("fresh handle");
        let state = Arc::new(Mutex::new(SimState::default()));
        let task = tokio::spawn(run(handle.sender(), events, state.clone(), None));
        Simulator { state, task, handle: Some(handle) }
    }

    /// Runs the simulator on an open bus and passes on everything the bus reports: the frames it sends (`Tx`), the
    /// frames other nodes send (`Rx`), errors, bus status and the bus closing. On a real adapter this is the only
    /// way to see the bus, since the adapter cannot be opened a second time.
    pub fn start_tapped(mut handle: CanHandle) -> (Simulator, mpsc::UnboundedReceiver<BusEvent>) {
        let events = handle.take_events().expect("fresh handle");
        let state = Arc::new(Mutex::new(SimState::default()));
        let (tap, tapped) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(handle.sender(), events, state.clone(), Some(tap)));
        (Simulator { state, task, handle: Some(handle) }, tapped)
    }

    pub async fn state(&self) -> SimState {
        self.state.lock().await.clone()
    }

    pub async fn apply(&self, action: SimAction) {
        let mut s = self.state.lock().await;
        match action {
            SimAction::SetRunning { running } => s.running = running,
            SimAction::SetThrottle { value } => s.throttle = value.clamp(0.0, 100.0),
            SimAction::SetBreaker { closed } => s.breaker_closed = closed,
            SimAction::SetPump { enabled, setpoint } => {
                s.pump_enabled = enabled;
                s.pump_setpoint = setpoint.clamp(0.0, 3000.0);
            }
            SimAction::SetFault { active } => s.fault = active,
            SimAction::SetRate { rate } => s.rate = rate.clamp(0.1, 10.0),
            SimAction::SetFdBattery { enabled } => s.fd_battery = enabled,
        }
    }

    pub async fn stop(mut self) {
        self.task.abort();
        if let Some(h) = self.handle.take() {
            h.close().await;
        }
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Which page the multiplexed messages send next.
#[derive(Default)]
struct Pages {
    pump: u8,
    cells: usize,
}

struct Schedule {
    name: String,
    period_ms: u64,
    /// When the message is due next, ms since the start.
    next_ms: f64,
}

/// A message that fell this far behind its schedule (the process stalled) starts again from now
/// instead of catching up with a burst.
const MAX_BEHIND_MS: f64 = 1000.0;
/// Frames of one message sent in one tick at most while catching up.
const MAX_BURST: usize = 10;

impl Schedule {
    /// How many frames are due at `clock_ms`, moving the deadline on by one period for each: a fixed
    /// schedule, so a late tick does not slow the average rate down.
    fn due(&mut self, clock_ms: f64, rate: f64) -> usize {
        let period = (self.period_ms as f64 / rate).max(1.0);
        if clock_ms - self.next_ms > MAX_BEHIND_MS {
            self.next_ms = clock_ms;
        }
        let mut n = 0;
        while clock_ms >= self.next_ms && n < MAX_BURST {
            self.next_ms += period;
            n += 1;
        }
        n
    }
}

async fn run(
    tx: CanSender,
    mut events: mpsc::UnboundedReceiver<BusEvent>,
    state: Arc<Mutex<SimState>>,
    tap: Option<mpsc::UnboundedSender<BusEvent>>,
) {
    let dbc = Dbc::parse(SIM_DBC).expect("built-in DBC parses");
    let mut sched: Vec<Schedule> = dbc
        .messages
        .iter()
        .filter_map(|m| m.cycle_ms.map(|c| (m.name.as_str(), c)))
        .map(|(n, c)| Schedule { name: n.to_string(), period_ms: c as u64, next_ms: 0.0 })
        .collect();

    let tick = Duration::from_millis(5);
    // Message times come from the wall clock, not from counting ticks: a busy process skips ticks, and counting them
    // slowed every message rate down with it.
    let started = tokio::time::Instant::now();
    let mut last = started;
    let mut pages = Pages::default();
    let mut held = Held::default();
    let mut timer = tokio::time::interval(tick);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // Boot-up message of the CANopen node.
    let _ = tx.send(CanFrame::new(0x700 + CANOPEN_NODE as u32, &[0]).unwrap()).await;

    loop {
        tokio::select! {
            ev = events.recv() => match ev {
                Some(ev) if tap.as_ref().is_some_and(|tap| tap.send(ev.clone()).is_err()) => break,
                Some(BusEvent::Frame(f)) => {
                    for reply in handle_rx(&dbc, &f.frame, &state, &mut held).await {
                        let _ = tx.send(reply).await;
                    }
                }
                Some(BusEvent::Closed(_)) | None => break,
                Some(_) => {}
            },
            _ = timer.tick() => {
                let now = tokio::time::Instant::now();
                let clock_ms = now.duration_since(started).as_secs_f64() * 1000.0;
                let dt = now.duration_since(last).as_secs_f64().min(1.0);
                last = now;
                let mut out = Vec::new();
                {
                    let mut s = state.lock().await;
                    physics(&mut s, dt);
                    let rate = s.rate;
                    for e in sched.iter_mut() {
                        for _ in 0..e.due(clock_ms, rate) {
                            if let Some(f) = build(&dbc, &e.name, &s, &mut pages) {
                                out.push(f);
                            }
                        }
                    }
                    s.sent += out.len() as u64;
                }
                for f in out {
                    if let Err(e) = tx.send(f).await {
                        if tx.is_closed() || matches!(e, CanError::Closed) {
                            return;
                        }
                        // A real bus refuses frames for a while (nobody acknowledges, bus off, a full queue): say so
                        // and try again on the next tick rather than stop.
                        if let Some(tap) = &tap {
                            let _ = tap.send(BusEvent::Error(format!("Sending failed: {e}")));
                        }
                        break;
                    }
                }
            }
        }
    }
}

fn approach(v: &mut f64, target: f64, rate_per_s: f64, dt: f64) {
    let k = (rate_per_s * dt).min(1.0);
    *v += (target - *v) * k;
}

fn physics(s: &mut SimState, dt: f64) {
    let target_rpm = if s.running { 800.0 + s.throttle * 10.0 } else { 0.0 };
    approach(&mut s.rpm, target_rpm, 2.0, dt);
    let target_coolant = if s.running { 78.0 + s.throttle * 0.12 + if s.fault { 30.0 } else { 0.0 } } else { 25.0 };
    approach(&mut s.coolant, target_coolant, 0.05, dt);
    let target_oil = if s.running { 180.0 + s.rpm * 0.15 } else { 0.0 };
    approach(&mut s.oil_pressure, target_oil, 3.0, dt);
    s.frequency = s.rpm / 30.0;
    let target_kw = if s.running && s.breaker_closed { 20.0 + s.throttle * 2.4 } else { 0.0 };
    approach(&mut s.load_kw, target_kw, 1.0, dt);
    let target_pump = if s.pump_enabled { s.pump_setpoint } else { 0.0 };
    approach(&mut s.pump_speed, target_pump, 1.5, dt);
    if s.running {
        s.hours += dt / 3600.0;
    }
    // Battery: charged from the generator while it runs on load, discharged otherwise. 100 Ah, 64 NMC cells.
    let target_a = if s.running && s.breaker_closed { 12.0 + s.throttle * 0.4 } else { -18.0 };
    approach(&mut s.pack_current, target_a, 1.0, dt);
    // Sped up 60x so the state of charge visibly moves.
    s.soc = (s.soc + s.pack_current * dt * 60.0 / 3600.0).clamp(5.0, 98.0);
    if s.soc >= 98.0 && s.pack_current > 0.0 || s.soc <= 5.0 && s.pack_current < 0.0 {
        s.pack_current = 0.0;
    }
    s.pack_voltage = cell_volts(s.soc) * BATTERY_CELLS as f64 + s.pack_current * 0.02;
    approach(&mut s.pack_temp, 24.0 + s.pack_current.abs() * 0.15, 0.05, dt);
}

/// Cells in the simulated pack.
pub const BATTERY_CELLS: usize = 64;

/// Open-circuit cell voltage of an NMC cell at a state of charge (rough, monotonic).
fn cell_volts(soc: f64) -> f64 {
    3.3 + 0.9 * (soc / 100.0) - 0.08 * (1.0 - soc / 100.0).powi(3)
}

/// Voltage of cell `i` (0-based): the pack voltage per cell with a fixed spread of a few mV.
fn cell_voltage(s: &SimState, i: usize) -> f64 {
    let base = s.pack_voltage / BATTERY_CELLS as f64;
    base + ((i as f64 * 2.399).sin() * 0.006) + ((i as f64 * 0.731).cos() * 0.003)
}

fn build(dbc: &Dbc, name: &str, s: &SimState, pages: &mut Pages) -> Option<CanFrame> {
    let pump_page = &mut pages.pump;
    let wobble = |amp: f64| (s.hours * 3600.0 * 7.0).sin() * amp;
    let values: Vec<(&str, f64)> = match name {
        "EEC1" => vec![
            ("EngTorqueMode", if s.throttle > 0.5 { 1.0 } else { 0.0 }),
            ("DriverDemandTorque", if s.running { s.throttle } else { 0.0 }),
            ("ActualTorque", if s.running { s.throttle * 0.95 + wobble(0.8) } else { 0.0 }),
            ("EngineSpeed", (s.rpm + if s.running { wobble(3.0) } else { 0.0 }).max(0.0)),
        ],
        "ET1" => vec![("CoolantTemp", s.coolant), ("FuelTemp", s.coolant * 0.55 + 10.0), ("OilTemp", s.coolant + 8.0)],
        "EFLP1" => vec![("OilPressure", s.oil_pressure)],
        "HOURS" => vec![("EngineHours", s.hours)],
        "DM1" => {
            if s.fault {
                vec![("MalfunctionLamp", 0.0), ("AmberLamp", 1.0), ("SPN", 110.0), ("FMI", 0.0), ("OccurrenceCount", 1.0)]
            } else {
                vec![("MalfunctionLamp", 0.0), ("AmberLamp", 0.0), ("SPN", 0.0), ("FMI", 0.0), ("OccurrenceCount", 0.0)]
            }
        }
        "GenStatus" => {
            let state = if !s.running { 0.0 } else if s.fault { 5.0 } else if s.coolant < 60.0 { 2.0 } else { 3.0 };
            vec![
                ("Voltage", if s.running { 400.0 * (s.rpm / 1500.0).min(1.05) + wobble(0.6) } else { 0.0 }),
                ("Frequency", s.frequency),
                ("Current", if s.frequency > 1.0 { s.load_kw * 1000.0 / (1.732 * 400.0 * 0.9) } else { 0.0 }),
                ("Breaker", if s.breaker_closed { 1.0 } else { 0.0 }),
                ("GenState", state),
            ]
        }
        "GenPower" => vec![("ActivePower", s.load_kw), ("PowerFactor", if s.load_kw > 0.0 { 0.9 } else { 1.0 })],
        "PumpDrive" => {
            *pump_page ^= 1;
            if *pump_page == 0 {
                vec![("Mode", 0.0), ("Speed", s.pump_speed), ("Flow", s.pump_speed * 0.12)]
            } else {
                vec![("Mode", 1.0), ("MotorTemp", 35.0 + s.pump_speed * 0.01), ("FaultCode", 0.0)]
            }
        }
        "BatteryPackFD" => {
            if !s.fd_battery {
                return None;
            }
            let page = pages.cells;
            pages.cells = (pages.cells + 1) % 4;
            let cells: Vec<f64> = (0..BATTERY_CELLS).map(|i| cell_voltage(s, i)).collect();
            let (imin, vmin) = cells.iter().enumerate().fold((0, f64::MAX), |a, (i, v)| if *v < a.1 { (i, *v) } else { a });
            let (imax, vmax) = cells.iter().enumerate().fold((0, f64::MIN), |a, (i, v)| if *v > a.1 { (i, *v) } else { a });
            let state = if s.pack_current > 0.5 { 1.0 } else if s.pack_current < -0.5 { 2.0 } else { 0.0 };
            let mut v = vec![
                ("CellPage", page as f64),
                ("PackVoltage", s.pack_voltage),
                ("PackCurrent", s.pack_current),
                ("SOC", s.soc),
                ("SOH", 96.5),
                ("TempMin", s.pack_temp - 1.5),
                ("TempMax", s.pack_temp + 2.0),
                ("CellVoltMin", vmin),
                ("CellVoltMax", vmax),
                ("PackState", state),
                ("BalancingActive", if vmax - vmin > 0.012 && s.pack_current > 0.0 { 1.0 } else { 0.0 }),
                ("ContactorClosed", 1.0),
                ("CellMinIndex", (imin + 1) as f64),
                ("CellMaxIndex", (imax + 1) as f64),
                ("InsulationRes", 4800.0),
            ];
            let names: Vec<String> = (0..16).map(|k| format!("Cell{:02}", page * 16 + k + 1)).collect();
            let mut map: std::collections::HashMap<String, f64> = v.drain(..).map(|(k, x)| (k.to_string(), x)).collect();
            for (k, n) in names.into_iter().enumerate() {
                map.insert(n, cells[page * 16 + k]);
            }
            let msg = dbc.message_by_name(name)?;
            let data = encode_message(msg, &map, None).ok()?;
            return CanFrame::fd(msg.id, msg.extended, msg.brs, &data).ok();
        }
        "IO_Heartbeat" => return CanFrame::new(0x700 + CANOPEN_NODE as u32, &[0x05]).ok(),
        "IO_TPDO1" => {
            // Digital inputs (running, breaker, fault) and one analog input (coolant, 0.1 degC).
            let di = (s.running as u8) | ((s.breaker_closed as u8) << 1) | ((s.fault as u8) << 2);
            let ai = (s.coolant * 10.0).round().clamp(0.0, 65535.0) as u16;
            return CanFrame::new(0x180 + CANOPEN_NODE as u32, &[di, 0, ai as u8, (ai >> 8) as u8]).ok();
        }
        _ => return None,
    };
    let msg = dbc.message_by_name(name)?;
    let map = values.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let data = encode_message(msg, &map, Some(&[0xFF; 8])).ok()?;
    CanFrame::with_ext(msg.id, msg.extended, &data).ok()
}

/// Frames of long answers that wait for the tester's flow control, by the identifier it comes on; and the state of the
/// battery unit's boot loader.
#[derive(Default)]
struct Held {
    frames: std::collections::HashMap<u32, Vec<CanFrame>>,
    /// A long request to the battery unit: its length, and what came so far.
    request: (usize, Vec<u8>),
    loader: Loader,
}

/// The battery unit can take new software, to try an upload on. The key is the seed plus one.
#[derive(Default)]
struct Loader {
    programming: bool,
    unlocked: bool,
    erased: bool,
    /// Bytes the running download still expects, and the number of the next block.
    expects: Option<(usize, u8)>,
    /// What was written, and the checksum of what runs since the last restart.
    memory: Vec<u8>,
    running: Option<u32>,
}

const SEED: u32 = 0x1A2B_3C4D;
/// Data in a block of the simulated unit.
const BLOCK: usize = 512;

impl Loader {
    /// Answers the requests of an upload; `None` for the others.
    fn reply(&mut self, request: &[u8]) -> Option<Vec<u8>> {
        let no = |code: u8| Some(vec![0x7F, request[0], code]);
        match *request {
            [0x10, 2] => {
                self.programming = true;
                Some(vec![0x50, 2, 0, 50, 1, 0xF4])
            }
            [0x11, 1] => {
                let running = if self.memory.is_empty() { self.running } else { Some(crate::flash::crc32(&self.memory)) };
                *self = Loader { running, ..Loader::default() };
                Some(vec![0x51, 1])
            }
            [0x22, 0xF1, 0x89] if self.running.is_some() => Some([&b"\x62\xF1\x89"[..], format!("CRC {:08X}", self.running.unwrap_or(0)).as_bytes()].concat()),
            [0x27, 1 | 2, ..] if !self.programming => no(0x7F),
            [0x27, 1] => Some([&[0x67, 1][..], &if self.unlocked { 0 } else { SEED }.to_be_bytes()].concat()),
            [0x27, 2, ref key @ ..] => {
                self.unlocked = *key == (SEED + 1).to_be_bytes();
                if self.unlocked { Some(vec![0x67, 2]) } else { no(0x35) }
            }
            [0x31 | 0x34, ..] if !self.unlocked => no(0x33),
            [0x31, 1, 0xFF, 0, ..] => {
                (self.erased, self.memory) = (true, Vec::new());
                Some(vec![0x71, 1, 0xFF, 0, 0])
            }
            [0x31, 1, 2, 2, ..] => Some(vec![0x71, 1, 2, 2, 0]),
            [0x34, ..] if !self.erased => no(0x22),
            [0x34, 0, lens, ref rest @ ..] => {
                let (a, s) = ((lens & 15) as usize, (lens >> 4) as usize);
                if rest.len() != a + s || s > 4 {
                    return no(0x13);
                }
                self.expects = Some((rest[a..].iter().fold(0, |v, b| v << 8 | *b as usize), 1));
                Some([&[0x74, 0x20][..], &(BLOCK as u16 + 2).to_be_bytes()].concat())
            }
            [0x36, n, ref data @ ..] => {
                let Some((left, next)) = self.expects else { return no(0x24) };
                // The one before again: its answer was lost.
                if n == next.wrapping_sub(1) && !self.memory.is_empty() && next != 1 {
                    return Some(vec![0x76, n]);
                }
                if n != next {
                    return no(0x73);
                }
                if data.len() > left || data.len() > BLOCK {
                    return no(0x71);
                }
                self.memory.extend(data);
                self.expects = Some((left - data.len(), next.wrapping_add(1)));
                Some(vec![0x76, n])
            }
            [0x37] => match self.expects.take() {
                Some((0, _)) => Some(vec![0x77]),
                _ => no(0x24),
            },
            _ => None,
        }
    }
}

/// Answers OBD-II and UDS requests and CANopen SDO uploads, and takes commands.
async fn handle_rx(dbc: &Dbc, f: &CanFrame, state: &Arc<Mutex<SimState>>, held: &mut Held) -> Vec<CanFrame> {
    if f.rtr {
        return Vec::new();
    }
    if !f.extended && matches!(f.id, 0x7DF | 0x7E0 | BATTERY_UNIT) {
        let pci = f.data.first().map_or(0, |n| *n as usize);
        let request = match (pci >> 4, &f.data[..]) {
            (3, _) => return held.frames.remove(&f.id).unwrap_or_default(),
            (0, d) => d.get(1..1 + pci).map(<[u8]>::to_vec),
            // The battery unit takes long requests.
            (1, [_, low, rest @ ..]) if f.id == BATTERY_UNIT => {
                held.request = ((pci & 15) << 8 | *low as usize, rest.to_vec());
                return CanFrame::new(BATTERY_UNIT + 8, &[0x30, 0, 0, 0x55, 0x55, 0x55, 0x55, 0x55]).into_iter().collect();
            }
            (2, [_, rest @ ..]) if f.id == BATTERY_UNIT && held.request.0 > 0 => {
                held.request.1.extend(rest);
                if held.request.1.len() < held.request.0 {
                    return Vec::new();
                }
                let (n, mut r) = std::mem::take(&mut held.request);
                r.truncate(n);
                Some(r)
            }
            _ => None,
        };
        if let Some(request) = request.filter(|r| !r.is_empty()) {
            let s = state.lock().await.clone();
            let (unit, reply) =
                if f.id == BATTERY_UNIT { (BATTERY_UNIT, held.loader.reply(&request).or_else(|| battery_reply(&s, &request))) } else { (0x7E0, engine_reply(&s, &request)) };
            if let Some(payload) = reply {
                let mut frames = isotp(unit + 8, &payload);
                held.frames.insert(unit, frames.split_off(1));
                return frames;
            }
        }
    }
    answer(dbc, f, state).await.into_iter().collect()
}

/// Splits an answer into ISO-TP frames.
fn isotp(id: u32, p: &[u8]) -> Vec<CanFrame> {
    let parts: Vec<Vec<u8>> = if p.len() <= 7 {
        vec![[&[p.len() as u8][..], p].concat()]
    } else {
        let first = [&[0x10 | (p.len() >> 8) as u8, p.len() as u8][..], &p[..6]].concat();
        std::iter::once(first).chain(p[6..].chunks(7).enumerate().map(|(i, c)| [&[0x20 | ((i + 1) & 15) as u8][..], c].concat())).collect()
    };
    parts
        .into_iter()
        .filter_map(|mut d| {
            d.resize(8, 0x55);
            CanFrame::new(id, &d).ok()
        })
        .collect()
}

/// VIN of the simulated machine.
const SIM_VIN: &[u8; 17] = b"VLTRSGENSET000001";
/// Where the battery management unit takes UDS requests; it answers on 0x7EC. It does not know OBD-II, as in many electric cars.
pub const BATTERY_UNIT: u32 = 0x7E4;

/// OBD-II besides the values: VIN and trouble codes.
fn engine_reply(s: &SimState, request: &[u8]) -> Option<Vec<u8>> {
    match *request {
        [9, 2] => Some([&[0x49, 2, 1][..], SIM_VIN].concat()),
        [9, 0] => Some(vec![0x49, 0, 0x40, 0, 0, 0]),
        [3] if s.fault => Some(vec![0x43, 1, 0x02, 0x17]), // P0217, engine over temperature
        [sid @ (3 | 7 | 0x0A)] => Some(vec![sid + 0x40, 0]),
        [0x3E, 0] => Some(vec![0x7E, 0]),
        _ => None,
    }
}

fn battery_reply(s: &SimState, request: &[u8]) -> Option<Vec<u8>> {
    let be = |v: f64| (v.round() as i32 as i16).to_be_bytes();
    Some(match *request {
        [0x3E, 0] => vec![0x7E, 0],
        [0x10, session @ (1 | 3)] => vec![0x50, session, 0, 50, 1, 0xF4],
        [0x22, 0xF1, 0x8C] => b"\x62\xF1\x8CBMS-SIM-0042".to_vec(),
        [0x22, 0xF1, 0x95] => b"\x62\xF1\x951.4.2".to_vec(),
        // Battery: state of charge (0.5 %), voltage (0.1 V), current (0.1 A, signed), temperature (offset 40).
        [0x22, 0x01, 0x01] => {
            let (v, i) = (be(s.pack_voltage * 10.0), be(s.pack_current * 10.0));
            vec![0x62, 1, 1, (s.soc * 2.0) as u8, v[0], v[1], i[0], i[1], (s.pack_temp + 40.0).clamp(0.0, 255.0) as u8]
        }
        [0x22, ..] => vec![0x7F, 0x22, 0x31],
        [0x19, 2, mask] => {
            let mut p = vec![0x59, 2, 0xFF];
            if s.fault && mask & 8 != 0 {
                p.extend([0x0A, 0x7E, 0x00, 0x2F]); // P0A7E, battery pack over temperature
            }
            p
        }
        [sid, ..] => vec![0x7F, sid, 0x11],
        [] => return None,
    })
}

async fn answer(dbc: &Dbc, f: &CanFrame, state: &Arc<Mutex<SimState>>) -> Option<CanFrame> {
    if !f.extended && (f.id == 0x7DF || f.id == 0x7E0) && f.data.len() >= 3 && f.data[1] == 0x01 {
        let s = state.lock().await;
        let pid = f.data[2];
        let payload: Vec<u8> = match pid {
            0x00 => vec![0x18, 0x18, 0x80, 0x01], // 04 05 0C 0D 11 supported, and 20
            0x20 => vec![0, 0x02, 0, 0],          // 2F
            0x04 => vec![(s.throttle * 2.55).round() as u8],
            0x05 => vec![(s.coolant + 40.0).clamp(0.0, 255.0) as u8],
            0x0C => {
                let v = (s.rpm * 4.0).round().clamp(0.0, 65535.0) as u16;
                vec![(v >> 8) as u8, v as u8]
            }
            0x0D => vec![0],
            0x11 => vec![(s.throttle * 2.55).round() as u8],
            0x2F => vec![200],
            _ => return None,
        };
        let mut d = vec![(2 + payload.len()) as u8, 0x41, pid];
        d.extend(payload);
        d.resize(8, 0x55);
        return CanFrame::new(0x7E8, &d).ok();
    }
    if !f.extended && f.id == 0x600 + CANOPEN_NODE as u32 && f.data.len() == 8 && f.data[0] == 0x40 {
        // Expedited upload of a few identity objects.
        let index = u16::from_le_bytes([f.data[1], f.data[2]]);
        let sub = f.data[3];
        let value: Option<u32> = match (index, sub) {
            (0x1000, 0) => Some(0x0004_0191), // device type: CiA 401 I/O
            (0x1018, 1) => Some(0x0000_0A5A), // vendor id
            (0x1018, 2) => Some(0x0000_0401), // product code
            (0x1018, 3) => Some(0x0001_0000), // revision
            (0x1017, 0) => Some(1000),        // producer heartbeat time
            _ => None,
        };
        let mut d = [0u8; 8];
        d[1..4].copy_from_slice(&f.data[1..4]);
        match value {
            Some(v) => {
                d[0] = 0x43;
                d[4..].copy_from_slice(&v.to_le_bytes());
            }
            None => {
                d[0] = 0x80;
                d[4..].copy_from_slice(&0x0602_0000u32.to_le_bytes()); // object does not exist
            }
        }
        return CanFrame::new(0x580 + CANOPEN_NODE as u32, &d).ok();
    }
    if let Some((msg, values)) = dbc.decode(f) {
        let mut s = state.lock().await;
        let get = |n: &str| values.iter().find(|v| v.name == n).map(|v| v.value);
        match msg.name.as_str() {
            "ThrottleCommand" => {
                if let Some(t) = get("Throttle") {
                    s.throttle = t.clamp(0.0, 100.0);
                }
            }
            "PumpCommand" => {
                if let Some(sp) = get("SpeedSetpoint") {
                    s.pump_setpoint = sp.clamp(0.0, 3000.0);
                }
                if let Some(e) = get("Enable") {
                    s.pump_enabled = e >= 0.5;
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Direction;

    #[test]
    fn built_in_dbc_parses() {
        let d = Dbc::parse(SIM_DBC).unwrap();
        assert_eq!(d.messages.len(), 19);
        let b = d.message_by_name("BatteryPackFD").unwrap();
        assert_eq!((b.id, b.extended, b.size, b.fd, b.brs, b.cycle_ms), (0x4A0, false, 64, true, true, Some(100)));
        assert_eq!(b.signals.len(), 15 + BATTERY_CELLS);
        // The classic messages stay classic.
        assert!(!d.message_by_name("EEC1").unwrap().fd);
        assert!(!d.message_by_name("PumpDrive").unwrap().brs);
        assert!(d.message(0x0CF0_0400, true).is_some());
        assert_eq!(d.message(0x18FE_EE00, true).unwrap().name, "ET1");
        assert_eq!(d.message_by_name("PumpDrive").unwrap().cycle_ms, Some(50));
    }

    /// The tap sees both sides of the bus: what the genset sends and what other nodes send it.
    #[tokio::test]
    async fn the_tap_sees_both_directions() {
        let bus = VirtualBus::new();
        let (sim, mut tap) = Simulator::start_tapped(bus.attach());
        let me = bus.attach();
        let dbc = Dbc::parse(SIM_DBC).unwrap();
        let thr = dbc.message_by_name("ThrottleCommand").unwrap();
        let data = encode_message(thr, &[("Throttle".to_string(), 55.0)].into_iter().collect(), None).unwrap();
        me.send(CanFrame::new(thr.id, &data).unwrap()).await.unwrap();
        let (mut tx, mut rx) = (false, false);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline && !(tx && rx) {
            let Ok(Some(BusEvent::Frame(f))) = tokio::time::timeout(Duration::from_millis(500), tap.recv()).await else { continue };
            match f.dir {
                Direction::Tx => tx |= f.frame.extended && f.frame.id == 0x0CF0_0400,
                Direction::Rx => rx |= f.frame.id == thr.id,
            }
        }
        assert!(tx && rx, "tx {tx} rx {rx}");
        assert_eq!(sim.state().await.throttle, 55.0);
        sim.stop().await;
    }

    /// On a SocketCAN interface (the host's vcan0, when it is up) another program's frames drive the genset and its
    /// frames reach that program: what a real node on a real bus sees.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn plays_on_socketcan_for_other_programs() {
        let up = std::fs::read_to_string("/sys/class/net/vcan0/flags")
            .ok()
            .and_then(|flags| u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).ok())
            .is_some_and(|flags| flags & 1 != 0);
        if !up {
            eprintln!("skipped: no vcan0 that is up");
            return;
        }
        let cfg = crate::bus::InterfaceConfig::Socketcan { ifname: "vcan0".into() };
        let vbus = VirtualBus::new();
        let (sim, _tap) = Simulator::start_tapped(crate::bus::open(&cfg, &vbus).await.unwrap());
        let mut node = crate::bus::open(&cfg, &vbus).await.unwrap();
        let mut ev = node.take_events().unwrap();
        let dbc = Dbc::parse(SIM_DBC).unwrap();
        let pump = dbc.message_by_name("PumpCommand").unwrap();
        let values = [("Enable".to_string(), 1.0), ("SpeedSetpoint".to_string(), 1200.0)].into_iter().collect();
        let data = encode_message(pump, &values, None).unwrap();
        node.send(CanFrame::new(pump.id, &data).unwrap()).await.unwrap();
        let mut seen_eec1 = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline && !seen_eec1 {
            let Ok(Some(BusEvent::Frame(f))) = tokio::time::timeout(Duration::from_millis(500), ev.recv()).await else { continue };
            seen_eec1 |= f.dir == Direction::Rx && f.frame.extended && f.frame.id == 0x0CF0_0400;
        }
        assert!(seen_eec1, "the genset's EEC1 reached the other socket");
        let state = sim.state().await;
        assert!(state.pump_enabled && state.pump_setpoint == 1200.0, "{state:?}");
        sim.stop().await;
        node.close().await;
    }

    #[tokio::test]
    async fn fd_battery_pack_frames_and_toggle() {
        let bus = VirtualBus::new();
        let sim = Simulator::start(&bus);
        let mut me = bus.attach();
        let mut ev = me.take_events().unwrap();
        let dbc = Dbc::parse(SIM_DBC).unwrap();
        let mut pages = std::collections::BTreeSet::new();
        let mut classic_eec1 = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && (pages.len() < 4 || !classic_eec1) {
            let Ok(Some(BusEvent::Frame(f))) = tokio::time::timeout(Duration::from_millis(500), ev.recv()).await else { continue };
            if f.frame.extended && f.frame.id == 0x0CF0_0400 {
                assert!(!f.frame.fd, "J1939 traffic stays classic CAN");
                classic_eec1 = true;
            }
            if !f.frame.extended && f.frame.id == 0x4A0 {
                assert!(f.frame.fd && f.frame.brs && f.frame.data.len() == 64);
                let (m, v) = dbc.decode(&f.frame).unwrap();
                assert_eq!(m.name, "BatteryPackFD");
                let get = |n: &str| v.iter().find(|s| s.name == n).map(|s| s.value);
                let page = get("CellPage").unwrap() as usize;
                let pack = get("PackVoltage").unwrap();
                assert!((200.0..300.0).contains(&pack), "pack voltage {pack}");
                assert!((0.0..=100.0).contains(&get("SOC").unwrap()));
                // This page's 16 cells decode, and only those.
                let cells: Vec<f64> = (0..16).map(|k| get(&format!("Cell{:02}", page * 16 + k + 1)).unwrap()).collect();
                assert!(cells.iter().all(|c| (3.0..4.4).contains(c)), "{cells:?}");
                assert!(get(&format!("Cell{:02}", ((page + 1) % 4) * 16 + 1)).is_none());
                let min = get("CellVoltMin").unwrap();
                assert!(cells.iter().all(|c| *c >= min - 0.0011));
                pages.insert(page);
            }
        }
        assert_eq!(pages.len(), 4, "all four cell pages went out: {pages:?}");
        assert!(classic_eec1);

        sim.apply(SimAction::SetFdBattery { enabled: false }).await;
        assert!(!sim.state().await.fd_battery);
        tokio::time::sleep(Duration::from_millis(150)).await;
        while ev.try_recv().is_ok() {}
        let quiet_until = tokio::time::Instant::now() + Duration::from_millis(400);
        while let Ok(Some(e)) = tokio::time::timeout_at(quiet_until, ev.recv()).await {
            if let BusEvent::Frame(f) = e {
                assert!(f.frame.id != 0x4A0 || f.frame.extended, "battery frame sent while switched off");
            }
        }
        sim.stop().await;
    }

    #[tokio::test]
    async fn simulator_sends_and_answers() {
        let bus = VirtualBus::new();
        let sim = Simulator::start(&bus);
        let mut me = bus.attach();
        let mut ev = me.take_events().unwrap();
        let dbc = Dbc::parse(SIM_DBC).unwrap();
        let mut seen_eec1 = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        me.send(CanFrame::new(0x7DF, &[2, 1, 0x0C, 0, 0, 0, 0, 0]).unwrap()).await.unwrap();
        me.send(CanFrame::new(0x611, &[0x40, 0x18, 0x10, 0x01, 0, 0, 0, 0]).unwrap()).await.unwrap();
        let thr = dbc.message_by_name("ThrottleCommand").unwrap();
        let data = encode_message(thr, &[("Throttle".to_string(), 80.0)].into_iter().collect(), None).unwrap();
        me.send(CanFrame::new(thr.id, &data).unwrap()).await.unwrap();
        let (mut obd, mut sdo) = (false, false);
        while tokio::time::Instant::now() < deadline && !(seen_eec1 && obd && sdo) {
            let Ok(Some(BusEvent::Frame(f))) = tokio::time::timeout(Duration::from_millis(500), ev.recv()).await else { continue };
            if f.dir == Direction::Tx {
                continue;
            }
            if f.frame.extended && f.frame.id == 0x0CF0_0400 {
                seen_eec1 = true;
            }
            if f.frame.id == 0x7E8 {
                assert_eq!(&f.frame.data[..3], &[4, 0x41, 0x0C]);
                obd = true;
            }
            if f.frame.id == 0x591 {
                assert_eq!(f.frame.data[0], 0x43);
                assert_eq!(&f.frame.data[4..], &0x0A5Au32.to_le_bytes());
                sdo = true;
            }
        }
        assert!(seen_eec1 && obd && sdo, "eec1 {seen_eec1} obd {obd} sdo {sdo}");
        assert_eq!(sim.state().await.throttle, 80.0);
        sim.apply(SimAction::SetFault { active: true }).await;
        assert!(sim.state().await.fault);
        sim.stop().await;
    }

    #[test]
    fn schedule_keeps_the_average_rate() {
        // 5 ms ticks that come late by up to 4 ms: a 20 ms message still goes out 50 times a second, and a 1 ms
        // period (rate 10 on a 10 ms message) 1000 times.
        for (period, rate, want) in [(20u64, 1.0, 50usize), (10, 10.0, 1000), (1000, 1.0, 1)] {
            let mut e = Schedule { name: "x".into(), period_ms: period, next_ms: 0.0 };
            let mut sent = 0;
            let mut t = 0.0;
            while t < 1000.0 {
                sent += e.due(t, rate);
                t += 5.0 + (t * 7.3).sin().abs() * 4.0;
            }
            assert!((sent as i64 - want as i64).abs() <= 1, "period {period} rate {rate}: {sent} sent, {want} wanted");
        }
        // After a stall it resumes from now instead of bursting the backlog.
        let mut e = Schedule { name: "x".into(), period_ms: 10, next_ms: 0.0 };
        assert_eq!(e.due(0.0, 1.0), 1);
        assert_eq!(e.due(5000.0, 1.0), 1);
        assert_eq!(e.due(5004.0, 1.0), 0);
        assert_eq!(e.due(5010.0, 1.0), 1);
    }

    #[tokio::test]
    async fn all_simulator_traffic_decodes() {
        let bus = VirtualBus::new();
        let sim = Simulator::start(&bus);
        let mut me = bus.attach();
        let mut ev = me.take_events().unwrap();
        let dbc = Dbc::parse(SIM_DBC).unwrap();
        for pid in [0x00u8, 0x04, 0x05, 0x0C, 0x0D, 0x11, 0x2F] {
            me.send(CanFrame::new(0x7DF, &[2, 1, pid, 0, 0, 0, 0, 0]).unwrap()).await.unwrap();
        }
        me.send(CanFrame::new(0x611, &[0x40, 0x18, 0x10, 0x01, 0, 0, 0, 0]).unwrap()).await.unwrap();
        me.send(CanFrame::new(0x000, &[0x01, 0x00]).unwrap()).await.unwrap();
        let mut names = std::collections::BTreeSet::new();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1300);
        while let Ok(Some(e)) = tokio::time::timeout_at(deadline, ev.recv()).await {
            let BusEvent::Frame(f) = e else { continue };
            let (m, sigs) = dbc.decode(&f.frame).unwrap_or_else(|| panic!("no DBC message for {:?}", f.frame));
            assert!(!sigs.is_empty(), "{} decoded no signals", m.name);
            if m.name == "OBD2_Response" && f.frame.data[2] == 0x0C {
                let rpm = sigs.iter().find(|s| s.name == "EngineRpm").unwrap().value;
                assert!((0.0..3000.0).contains(&rpm), "{rpm}");
            }
            if m.name == "IO_SDO_Response" {
                assert_eq!(sigs.iter().find(|s| s.name == "SdoData").unwrap().value, 0x0A5A as f64);
            }
            names.insert(m.name.clone());
        }
        for n in ["IO_Heartbeat", "IO_TPDO1", "IO_SDO_Request", "IO_SDO_Response", "OBD2_Request", "OBD2_Response", "NMT_Command", "EEC1", "BatteryPackFD"] {
            assert!(names.contains(n), "{n} not seen: {names:?}");
        }
        sim.stop().await;
    }
}
