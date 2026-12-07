//! Master against the simulator over localhost TCP.

use std::time::Duration;

use mt_iec104::elements::{CounterQualifier, Cp56Time2a, Dpi, qoi, quality};
use mt_iec104::{
    Asdu, CommandKind, CommandMode, CommandRequest, ControlPoint, Master, MasterConfig,
    MasterEvent, ObjectData, Outstation, OutstationConfig, OutstationHandle, Point, PointValue,
    SessionConfig, TypeId, cause,
};
use tokio::sync::mpsc::UnboundedReceiver;

fn point(ioa: u32, value: PointValue) -> Point {
    Point {
        ca: 1,
        ioa,
        name: String::new(),
        value,
        quality: 0,
        time_tagged: true,
        deadband: 0.0,
        group: 0,
        cyclic: false,
    }
}

fn station_config() -> OutstationConfig {
    let mut counter = point(3001, PointValue::Counter(1000));
    counter.group = 1;
    let mut voltage = point(101, PointValue::Float(20.4));
    voltage.deadband = 0.5;
    voltage.group = 2;
    OutstationConfig {
        bind_addr: "127.0.0.1".into(),
        port: 0,
        points: vec![
            voltage,
            point(102, PointValue::Scaled(-12)),
            point(1001, PointValue::Double(Dpi::Off)),
            point(1002, PointValue::Single(true)),
            counter,
        ],
        controls: vec![
            ControlPoint {
                ca: 1,
                ioa: 2001,
                name: "breaker".into(),
                type_id: TypeId::C_DC_NA_1,
                select_required: true,
                feedback_ioa: Some(1001),
                refuse: false,
                operate_ms: 200,
            },
            ControlPoint {
                ca: 1,
                ioa: 2002,
                name: "set point".into(),
                type_id: TypeId::C_SE_NC_1,
                select_required: false,
                feedback_ioa: Some(101),
                refuse: false,
                operate_ms: 50,
            },
        ],
        select_timeout_ms: 500,
        ..OutstationConfig::default()
    }
}

async fn start(
    config: OutstationConfig,
    session: SessionConfig,
) -> (OutstationHandle, Master, UnboundedReceiver<MasterEvent>) {
    let (station, _events) = Outstation::start(config, None).await.unwrap();
    let mut cfg = MasterConfig::new("localhost", station.local_addr().port());
    cfg.session = session;
    let (master, mut events) = Master::connect(cfg, None).await.unwrap();
    wait_for(&mut events, |e| matches!(e, MasterEvent::Started)).await;
    (station, master, events)
}

/// The next event that matches, within 5 s; the others are dropped.
async fn wait_for(
    events: &mut UnboundedReceiver<MasterEvent>,
    want: impl Fn(&MasterEvent) -> bool,
) -> MasterEvent {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = events.recv().await.expect("events end");
            if want(&e) {
                return e;
            }
        }
    })
    .await
    .expect("event within 5 s")
}

async fn asdu_where(
    events: &mut UnboundedReceiver<MasterEvent>,
    want: impl Fn(&Asdu) -> bool,
) -> Asdu {
    match wait_for(events, |e| matches!(e, MasterEvent::Asdu(a) if want(a))).await {
        MasterEvent::Asdu(a) => a,
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn end_of_init_then_general_interrogation_returns_every_point() {
    let (_station, master, mut events) = start(station_config(), SessionConfig::default()).await;
    let ei = asdu_where(&mut events, |a| a.type_id == TypeId::M_EI_NA_1).await;
    assert_eq!(ei.cot.cause, cause::INITIALIZED);

    let term = master
        .interrogation_complete(1, qoi::STATION, 5_000)
        .await
        .unwrap();
    assert_eq!(term.cot.cause, cause::ACTIVATION_TERM);
    // The data came before the termination, with COT 20, plain types, counters excluded.
    let mut seen = Vec::new();
    while let Ok(e) = events.try_recv() {
        if let MasterEvent::Asdu(a) = e
            && a.cot.cause == cause::INTERROGATED_STATION
        {
            seen.extend(a.objects.iter().map(|o| (a.type_id, o.ioa)));
        }
    }
    seen.sort();
    assert_eq!(
        seen,
        [
            (TypeId::M_SP_NA_1, 1002),
            (TypeId::M_DP_NA_1, 1001),
            (TypeId::M_ME_NB_1, 102),
            (TypeId::M_ME_NC_1, 101)
        ]
    );
    // Group 2 holds only the voltage.
    master.interrogation(1, qoi::group(2)).unwrap();
    let g = asdu_where(&mut events, |a| a.cot.cause == 22).await;
    assert_eq!(g.objects.len(), 1);
    assert_eq!(g.objects[0].ioa, 101);
}

#[tokio::test]
async fn spontaneous_changes_carry_time_tags_and_respect_the_deadband() {
    let (station, _master, mut events) = start(station_config(), SessionConfig::default()).await;
    assert!(
        station.set_value(1, 101, 20.6),
        "within the 0.5 deadband: not reported"
    );
    assert!(station.set_value(1, 101, 21.2));
    let a = asdu_where(&mut events, |a| a.cot.cause == cause::SPONTANEOUS).await;
    assert_eq!(a.type_id, TypeId::M_ME_TF_1);
    assert_eq!(
        a.objects[0].data,
        ObjectData::Float {
            value: 21.2,
            quality: 0
        }
    );
    let t = a.objects[0]
        .time
        .expect("CP56Time2a")
        .to_unix_ms(0)
        .unwrap();
    assert!(
        (t - std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64)
            .abs()
            < 5_000
    );
    // A quality change is reported even without a value change.
    station.set_quality(1, 1002, quality::IV);
    let a = asdu_where(&mut events, |a| a.type_id == TypeId::M_SP_TB_1).await;
    assert_eq!(
        a.objects[0].data,
        ObjectData::Single {
            value: true,
            quality: quality::IV
        }
    );
}

#[tokio::test]
async fn select_execute_operates_the_breaker_and_feedback_follows() {
    let (_station, master, mut events) = start(station_config(), SessionConfig::default()).await;
    let close = CommandRequest {
        ca: 1,
        ioa: 2001,
        command: CommandKind::Double { on: true },
        mode: CommandMode::SelectExecute,
        time_tag: false,
        qu: 0,
        actcon_timeout_ms: 2_000,
        actterm_timeout_ms: 2_000,
    };
    let outcome = master.command(&close).await;
    assert!(outcome.ok, "{outcome:?}");
    let causes: Vec<&str> = outcome.steps.iter().map(|s| s.cause.as_str()).collect();
    assert_eq!(causes, ["actcon", "actcon", "actterm"]);
    // The breaker goes through intermediate to ON, reported as return information (COT 11).
    let travel = asdu_where(&mut events, |a| a.cot.cause == cause::RETURN_REMOTE).await;
    assert_eq!(
        travel.objects[0].data,
        ObjectData::Double {
            value: Dpi::Intermediate,
            quality: 0
        }
    );
    let done = asdu_where(&mut events, |a| a.cot.cause == cause::RETURN_REMOTE).await;
    assert_eq!(
        done.objects[0].data,
        ObjectData::Double {
            value: Dpi::On,
            quality: 0
        }
    );
}

#[tokio::test]
async fn execute_without_select_unknown_ioa_and_interlock_are_refused() {
    let (station, master, _events) = start(station_config(), SessionConfig::default()).await;
    let mut cmd = CommandRequest {
        ca: 1,
        ioa: 2001,
        command: CommandKind::Double { on: true },
        mode: CommandMode::Direct,
        time_tag: false,
        qu: 0,
        actcon_timeout_ms: 2_000,
        actterm_timeout_ms: 0,
    };
    let outcome = master.command(&cmd).await;
    assert!(!outcome.ok);
    assert!(outcome.error.unwrap().contains("execute refused"));

    cmd.ioa = 2999;
    let outcome = master.command(&cmd).await;
    assert_eq!(outcome.steps[0].cause, "unknown IOA");
    assert!(outcome.steps[0].negative);

    cmd.ioa = 2001;
    cmd.mode = CommandMode::SelectExecute;
    station.set_refuse(1, 2001, true);
    let outcome = master.command(&cmd).await;
    assert!(outcome.error.unwrap().contains("select refused"));
    assert_eq!(outcome.steps.len(), 1, "no execute after a refused select");
}

#[tokio::test]
async fn an_execute_after_the_select_timeout_is_refused() {
    let (_station, master, _events) = start(station_config(), SessionConfig::default()).await;
    let cmd = CommandRequest {
        ca: 1,
        ioa: 2001,
        command: CommandKind::Double { on: false },
        mode: CommandMode::SelectExecute,
        time_tag: false,
        qu: 0,
        actcon_timeout_ms: 2_000,
        actterm_timeout_ms: 0,
    };
    let select = master
        .command_phase(&cmd, mt_iec104::CommandPhase::Select)
        .await
        .unwrap();
    assert!(!select.negative);
    tokio::time::sleep(Duration::from_millis(700)).await; // select timeout is 500 ms
    let execute = master
        .command_phase(&cmd, mt_iec104::CommandPhase::Execute)
        .await
        .unwrap();
    assert!(execute.negative, "the selection expired");
}

#[tokio::test]
async fn time_tagged_set_point_and_a_stale_time_tag() {
    let (station, master, _events) = start(station_config(), SessionConfig::default()).await;
    let set = CommandRequest {
        ca: 1,
        ioa: 2002,
        command: CommandKind::SetpointFloat { value: 19.5 },
        mode: CommandMode::Direct,
        time_tag: true,
        qu: 0,
        actcon_timeout_ms: 2_000,
        actterm_timeout_ms: 2_000,
    };
    let outcome = master.command(&set).await;
    assert!(outcome.ok, "{outcome:?}");
    let v = station
        .points()
        .into_iter()
        .find(|p| p.ioa == 101)
        .unwrap()
        .value;
    assert_eq!(v, PointValue::Float(19.5));
    // A command stamped a minute ago is refused.
    let mut old = set.asdu(mt_iec104::CommandPhase::Execute, 0);
    let minute_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        - 60_000;
    old.objects[0].time = Some(Cp56Time2a::from_unix_ms(minute_ago, 0));
    let reply = master
        .exchange(&old, &[cause::ACTIVATION_CON], 2_000, "actcon")
        .await
        .unwrap();
    assert!(reply.cot.negative);
}

#[tokio::test]
async fn counter_interrogation_freeze_then_read_and_read_command() {
    let (station, master, mut events) = start(station_config(), SessionConfig::default()).await;
    // Freeze with reset (FRZ 2) of counter group 1, then read the frozen value.
    master
        .counter_interrogation(1, CounterQualifier { rqt: 1, frz: 2 }.to_byte())
        .unwrap();
    asdu_where(&mut events, |a| {
        a.type_id == TypeId::C_CI_NA_1 && a.cot.cause == cause::ACTIVATION_TERM
    })
    .await;
    assert_eq!(
        station
            .points()
            .into_iter()
            .find(|p| p.ioa == 3001)
            .unwrap()
            .value,
        PointValue::Counter(0)
    );
    master
        .counter_interrogation(1, CounterQualifier { rqt: 5, frz: 0 }.to_byte())
        .unwrap();
    let it = asdu_where(&mut events, |a| a.type_id == TypeId::M_IT_NA_1).await;
    assert_eq!(it.cot.cause, cause::COUNTER_GENERAL);
    let ObjectData::Counter { reading } = it.objects[0].data else {
        panic!()
    };
    assert_eq!(reading.value, 1000, "the frozen value");
    // Read of one point, and of an unknown one.
    master.read(1, 102).unwrap();
    let r = asdu_where(&mut events, |a| a.cot.cause == cause::REQUEST).await;
    assert_eq!(
        r.objects[0].data,
        ObjectData::Scaled {
            value: -12,
            quality: 0
        }
    );
    master.read(1, 9999).unwrap();
    let r = asdu_where(&mut events, |a| a.type_id == TypeId::C_RD_NA_1).await;
    assert_eq!((r.cot.cause, r.cot.negative), (cause::UNKNOWN_IOA, true));
}

#[tokio::test]
async fn clock_sync_test_command_and_unknown_common_address() {
    let (_station, master, mut events) = start(station_config(), SessionConfig::default()).await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let reply = master
        .clock_sync(1, Cp56Time2a::from_unix_ms(now, 0), 2_000)
        .await
        .unwrap();
    assert!(!reply.cot.negative);
    let reply = master.test_command(1, 0x55AA, 2_000).await.unwrap();
    assert_eq!(
        reply.objects[0].data,
        ObjectData::TestCommand { counter: 0x55AA }
    );
    master.interrogation(7, qoi::STATION).unwrap();
    let r = asdu_where(&mut events, |a| a.type_id == TypeId::C_IC_NA_1).await;
    assert_eq!((r.cot.cause, r.cot.negative), (cause::UNKNOWN_CA, true));
}

#[tokio::test]
async fn events_buffered_while_stopped_arrive_after_startdt() {
    let (station, master, mut events) = start(station_config(), SessionConfig::default()).await;
    master.stop_dt().unwrap();
    wait_for(&mut events, |e| matches!(e, MasterEvent::Stopped)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    station.set_value(1, 1002, 0.0);
    station.set_value(1, 1002, 1.0);
    assert_eq!(station.buffered_events(), 2);
    master.start_dt().unwrap();
    let first = asdu_where(&mut events, |a| a.type_id == TypeId::M_SP_TB_1).await;
    let second = asdu_where(&mut events, |a| a.type_id == TypeId::M_SP_TB_1).await;
    assert_eq!(
        first.objects[0].data,
        ObjectData::Single {
            value: false,
            quality: 0
        }
    );
    assert_eq!(
        second.objects[0].data,
        ObjectData::Single {
            value: true,
            quality: 0
        }
    );
    let t1 = first.objects[0].time.unwrap().to_unix_ms(0).unwrap();
    let t2 = second.objects[0].time.unwrap().to_unix_ms(0).unwrap();
    assert!(t1 <= t2, "source order kept");
}

#[tokio::test]
async fn a_station_that_stops_acknowledging_is_dropped_after_t1() {
    let session = SessionConfig {
        t1_ms: 600,
        t2_ms: 300,
        t3_ms: 5_000,
        ..SessionConfig::default()
    };
    let (station, master, mut events) = start(station_config(), session).await;
    station.set_withhold_acks(true);
    tokio::time::sleep(Duration::from_millis(150)).await;
    master.interrogation(1, qoi::STATION).unwrap();
    let closed = wait_for(&mut events, |e| matches!(e, MasterEvent::Closed { .. })).await;
    let MasterEvent::Closed { reason } = closed else {
        unreachable!()
    };
    assert!(reason.starts_with("t1 expired"), "{reason}");
}

#[tokio::test]
async fn an_event_burst_reaches_the_master_whole() {
    let (station, _master, mut events) = start(station_config(), SessionConfig::default()).await;
    assert_eq!(station.event_burst(300), 300);
    let mut spontaneous = 0;
    while spontaneous < 300 {
        if let MasterEvent::Asdu(a) =
            wait_for(&mut events, |e| matches!(e, MasterEvent::Asdu(_))).await
            && a.cot.cause == cause::SPONTANEOUS
        {
            spontaneous += a.objects.len();
        }
    }
    assert_eq!(spontaneous, 300, "through the k window, nothing lost");
}

#[tokio::test]
async fn a_guarded_command_stops_before_the_execute_when_the_guard_says_no() {
    let (_station, master, _events) = start(station_config(), SessionConfig::default()).await;
    let cmd = CommandRequest {
        ca: 1,
        ioa: 2001,
        command: CommandKind::Double { on: true },
        mode: CommandMode::SelectExecute,
        time_tag: false,
        qu: 0,
        actcon_timeout_ms: 2_000,
        actterm_timeout_ms: 2_000,
    };
    let calls = std::sync::atomic::AtomicUsize::new(0);
    // Allowed for the select, refused for the execute (as a node demoted in between).
    let outcome = master
        .command_guarded(&cmd, &|| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 1
        })
        .await;
    assert!(!outcome.ok);
    assert_eq!(outcome.steps.len(), 1, "select only");
    assert!(outcome.error.unwrap().contains("execute not sent"));
    let outcome = master.command_guarded(&cmd, &|| false).await;
    assert!(outcome.steps.is_empty());
}
