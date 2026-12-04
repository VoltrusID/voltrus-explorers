//! Every simulator started on a port another program holds must stop with a
//! clear reason, soon, and never claim to be listening.

use std::net::{TcpListener, UdpSocket};
use std::time::{Duration, Instant};

use vt_protocol::{
    BacnetDeviceSpec, Command, Dnp3OutstationSpec, EnipAdapterSpec, EventKind, FocasSimulatorSpec,
    ModbusSlaveSpec, MqttBrokerSpec, MtconnectAgentSpec, NatsServerSpec, OpcuaServerSpec,
    S7ServerSpec, SecsGemSimulatorSpec, SessionId, SessionSpec, SessionState,
};

const LOOPBACK: &str = "127.0.0.1";

/// The simulators that listen on TCP, on `port` of the loopback address.
fn tcp_simulators(port: u16) -> Vec<(&'static str, SessionSpec)> {
    let bind = || LOOPBACK.to_owned();
    vec![
        (
            "Modbus",
            SessionSpec::ModbusSlave(ModbusSlaveSpec {
                bind: bind(),
                port,
                template: Some("pm5560".into()),
                ..ModbusSlaveSpec::default()
            }),
        ),
        (
            "MQTT",
            SessionSpec::MqttBroker(MqttBrokerSpec {
                bind: bind(),
                port,
                ..MqttBrokerSpec::default()
            }),
        ),
        (
            "OPC UA",
            SessionSpec::OpcuaServer(OpcuaServerSpec {
                bind: bind(),
                port,
                ..OpcuaServerSpec::default()
            }),
        ),
        (
            "S7",
            SessionSpec::S7Server(S7ServerSpec {
                bind: bind(),
                port,
                ..S7ServerSpec::default()
            }),
        ),
        (
            "EtherNet/IP",
            SessionSpec::EnipAdapter(EnipAdapterSpec {
                bind: bind(),
                port,
                ..EnipAdapterSpec::default()
            }),
        ),
        (
            "DNP3",
            SessionSpec::Dnp3Outstation(Dnp3OutstationSpec {
                bind: bind(),
                port,
                ..Dnp3OutstationSpec::default()
            }),
        ),
        (
            "NATS",
            SessionSpec::NatsServer(NatsServerSpec {
                bind: bind(),
                port,
                ..NatsServerSpec::default()
            }),
        ),
        (
            "MTConnect",
            SessionSpec::MtconnectAgent(MtconnectAgentSpec {
                bind: bind(),
                port,
                ..MtconnectAgentSpec::default()
            }),
        ),
        (
            "FOCAS",
            SessionSpec::FocasSimulator(FocasSimulatorSpec {
                bind: bind(),
                port,
                ..FocasSimulatorSpec::default()
            }),
        ),
        (
            "SECS/GEM",
            SessionSpec::SecsGemSimulator(SecsGemSimulatorSpec {
                bind: bind(),
                port,
                ..SecsGemSimulatorSpec::default()
            }),
        ),
    ]
}

/// Open `spec` and return the error it closed with; fails if it listens or
/// takes longer than its bind retry and then some.
fn refused(
    engine: &vt_engine::EngineHandle,
    events: &async_channel::Receiver<vt_protocol::Event>,
    session: SessionId,
    name: &str,
    spec: SessionSpec,
) -> String {
    assert!(engine.send(Command::Open { session, spec }));
    let started = Instant::now();
    let deadline = started + Duration::from_secs(20);
    loop {
        assert!(
            Instant::now() < deadline,
            "{name} neither listened nor failed"
        );
        match events.try_recv() {
            Ok(event) if event.session == session => match event.kind {
                EventKind::State(SessionState::Listening { address }) => {
                    panic!("{name} claims to listen on a taken port: {address}")
                }
                EventKind::State(SessionState::Closed { error }) => {
                    let error = error.unwrap_or_else(|| panic!("{name} closed without a reason"));
                    eprintln!(
                        "{name}: {error} (after {:.1} s)",
                        started.elapsed().as_secs_f64()
                    );
                    return error;
                }
                _ => {}
            },
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

#[test]
fn every_simulator_on_a_taken_port_says_so() {
    let pki = std::env::temp_dir().join(format!("vt-engine-taken-ports-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&pki);
    vt_engine::opcua::set_pki_root(pki);
    let (engine, events) = vt_engine::start().expect("the engine starts");

    let holder = TcpListener::bind((LOOPBACK, 0)).expect("a port to hold");
    let port = holder.local_addr().expect("its address").port();
    for (index, (name, spec)) in tcp_simulators(port).into_iter().enumerate() {
        let session = SessionId(u64::try_from(index).expect("an id") + 1);
        let error = refused(&engine, &events, session, name, spec);
        assert!(
            error.contains("in use") && error.contains(&port.to_string()),
            "{name} names the port and why: {error}"
        );
    }

    // BACnet/IP devices answer on UDP, on every interface.
    let held = UdpSocket::bind(("0.0.0.0", 0)).expect("a UDP port to hold");
    let port = held.local_addr().expect("its address").port();
    let error = refused(
        &engine,
        &events,
        SessionId(100),
        "BACnet/IP",
        SessionSpec::BacnetDevice(BacnetDeviceSpec {
            port,
            device_instance: 2001,
            template: "ahu".into(),
        }),
    );
    assert!(
        error.contains("in use") && error.contains(&port.to_string()),
        "{error}"
    );

    // Once the other program lets go, the same port serves.
    drop(holder);
    let free = TcpListener::bind((LOOPBACK, 0)).expect("a port");
    let port = free.local_addr().expect("its address").port();
    drop(free);
    let (_, spec) = tcp_simulators(port).swap_remove(1);
    assert!(engine.send(Command::Open {
        session: SessionId(200),
        spec,
    }));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(Instant::now() < deadline, "the broker listens");
        match events.try_recv() {
            Ok(event) if event.session == SessionId(200) => match event.kind {
                EventKind::State(SessionState::Listening { .. }) => break,
                EventKind::State(SessionState::Closed { error }) => panic!("{error:?}"),
                _ => {}
            },
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert!(engine.send(Command::Shutdown));
}
