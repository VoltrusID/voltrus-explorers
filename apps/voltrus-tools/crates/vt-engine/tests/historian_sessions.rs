//! A historian session through the engine, the way the app will drive it, against the Ignition
//! fixture database (`tests/historian/docker-compose.yml`, service `ignition-pg`).
//!
//! Needs the `historian` feature and `HISTORIAN_IT=1`:
//!
//! ```sh
//! docker compose -f tests/historian/docker-compose.yml up -d --wait
//! HISTORIAN_IT=1 cargo test -p vt-engine --features historian --test historian_sessions
//! ```
#![cfg(feature = "historian")]

use std::time::Duration;

use vt_protocol::{
    Command, Direction, EventKind, HistorianEvent, HistorianReadMode, HistorianRequest,
    HistorianRows, HistorianSpec, HistorianTags, HistorianTls, SessionId, SessionSpec,
    SessionState,
};

const NOV_10: i64 = 1_794_268_800_000;
const HOUR: i64 = 3_600_000;

fn spec() -> HistorianSpec {
    let addr = std::env::var("HISTORIAN_IGNITION_PG").unwrap_or_else(|_| "127.0.0.1:55432".into());
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let mut spec = HistorianSpec::ignition(host, "ignition", "historian_ro");
    spec.db.port = port.parse().expect("port");
    spec.db.password = Some("ro pass with spaces".into());
    spec.db.tls = HistorianTls::Off;
    spec.latest_poll_ms = Some(500);
    spec
}

#[test]
fn search_pick_read_and_close() {
    if std::env::var("HISTORIAN_IT").is_ok_and(|v| v == "1") {
        run();
    } else {
        eprintln!("skipped: set HISTORIAN_IT=1 and start tests/historian/docker-compose.yml");
    }
}

fn run() {
    let (engine, events) = vt_engine::start().expect("engine");
    let session = SessionId(1);
    let next = |want: &dyn Fn(&EventKind) -> bool| -> EventKind {
        loop {
            let event = events.recv_blocking().expect("engine running");
            assert_eq!(event.session, session);
            if let EventKind::State(SessionState::Closed { error: Some(e) }) = &event.kind {
                panic!("closed: {e}");
            }
            if want(&event.kind) {
                return event.kind;
            }
        }
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let send = |request| assert!(engine.send(Command::Historian { session, request }));

    assert!(engine.send(Command::Open {
        session,
        spec: SessionSpec::HistorianClient(Box::new(spec()))
    }));
    next(&|k| matches!(k, EventKind::State(SessionState::Connected)));
    let info = next(&|k| matches!(k, EventKind::Historian(HistorianEvent::Info(_))));
    assert!(
        matches!(&info, EventKind::Historian(HistorianEvent::Info(Ok(i))) if i.tag_count == 6),
        "{info:?}"
    );

    send(HistorianRequest::Search {
        text: "pump3/p".into(),
        include_retired: false,
    });
    let EventKind::Historian(HistorianEvent::Tags(Ok(HistorianTags::Tags { tags }))) =
        next(&|k| matches!(k, EventKind::Historian(HistorianEvent::Tags(_))))
    else {
        panic!("tags")
    };
    assert_eq!(
        tags.iter().map(|t| t.path.as_str()).collect::<Vec<_>>(),
        ["line1/pump3/pressure"]
    );

    send(HistorianRequest::Pick { tags: tags.clone() });
    let EventKind::Values(frame) = next(&|k| matches!(k, EventKind::Values(_))) else {
        unreachable!()
    };
    assert!(frame.readings[0].value.is_finite());

    send(HistorianRequest::Read {
        id: 1,
        tags,
        start_ms: NOV_10 - HOUR,
        end_ms: NOV_10 + 7 * HOUR,
        mode: HistorianReadMode::Raw {
            seed: false,
            row_cap: None,
        },
    });
    let mut rows = 0;
    let mut sql_seen = false;
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "the read took too long"
        );
        match next(&|k| {
            matches!(
                k,
                EventKind::Historian(HistorianEvent::Chunk { .. } | HistorianEvent::Done { .. })
            ) || matches!(k, EventKind::Traffic(_))
        }) {
            EventKind::Historian(HistorianEvent::Chunk {
                id: 1,
                rows: HistorianRows::Samples(s),
                ..
            }) => rows += s.len(),
            EventKind::Historian(HistorianEvent::Done {
                id: 1,
                rows: total,
                truncated: false,
            }) => {
                assert_eq!(total, 120);
                break;
            }
            EventKind::Traffic(frames) => {
                sql_seen |= frames.iter().any(|f| {
                    f.direction == Direction::Tx && f.detail.contains("sqlt_data_1_2026_11")
                });
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(rows, 120);
    assert!(sql_seen, "the read's SQL shows in Traffic");

    assert!(engine.send(Command::Write {
        session,
        point: 0,
        value: 1.0
    }));
    let written = next(&|k| matches!(k, EventKind::Written { .. }));
    assert!(matches!(written, EventKind::Written { result: Err(_), .. }));

    assert!(engine.send(Command::Close { session }));
    next(&|k| matches!(k, EventKind::State(SessionState::Closed { .. })));
    assert!(engine.send(Command::Shutdown));
}
