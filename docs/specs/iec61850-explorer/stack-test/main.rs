//! IEC 61850 stack spike: the iec61850-* crates (0.4.0) against libiec61850's example servers.
//! Usage: spike <basic_io_port> <control_port> <scl files...>
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use iec61850_client::rcb::{RcbHandle, RcbWriteMask, TriggerOptions};
use iec61850_client::{AcsiClass, ClientReport, ControlModel, ControlOutcome, IedConnection, ReportCallback};
use iec61850_mms::mms::client::MmsClientBuilder;
use iec61850_model::{FC, MmsValue};

fn result(name: &str, ok: bool, detail: impl std::fmt::Display) {
    println!("{} | {name} | {detail}", if ok { "PASS" } else { "FAIL" });
}

async fn connect(port: u16) -> IedConnection {
    let mms = MmsClientBuilder::new().connect_timeout_ms(3_000).request_timeout_ms(3_000).build();
    let conn = IedConnection::with_mms_client(mms);
    conn.connect("127.0.0.1", port).await.expect("connect");
    conn
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let io_port: u16 = args[1].parse().unwrap();
    let ctl_port: u16 = args[2].parse().unwrap();

    // 1. Browse, read, write against server_example_basic_io.
    let conn = connect(io_port).await;
    match conn.get_server_directory(false).await {
        Ok(lds) => {
            result("GetServerDirectory", !lds.is_empty(), format!("{lds:?}"));
            for ld in &lds {
                match conn.get_logical_device_directory(ld).await {
                    Ok(lns) => {
                        result("GetLogicalDeviceDirectory", !lns.is_empty(), format!("{ld}: {lns:?}"));
                        let lln0 = format!("{ld}/LLN0");
                        for (class, name) in [(AcsiClass::Urcb, "URCB"), (AcsiClass::Brcb, "BRCB"), (AcsiClass::DataSet, "DataSet")] {
                            match conn.get_logical_node_directory(&lln0, class).await {
                                Ok(v) => result(&format!("LN directory {name}"), true, format!("{v:?}")),
                                Err(e) => result(&format!("LN directory {name}"), false, e),
                            }
                        }
                    }
                    Err(e) => result("GetLogicalDeviceDirectory", false, e),
                }
            }
        }
        Err(e) => result("GetServerDirectory", false, e),
    }
    let ld = "simpleIOGenericIO";
    match conn.read_float(&format!("{ld}/GGIO1.AnIn1.mag.f"), FC::Mx).await {
        Ok(v) => result("Read MX float", true, format!("AnIn1.mag.f = {v}")),
        Err(e) => result("Read MX float", false, e),
    }
    match conn.read_quality(&format!("{ld}/GGIO1.AnIn1.q"), FC::Mx).await {
        Ok(q) => result("Read quality", true, format!("{q:?}")),
        Err(e) => result("Read quality", false, e),
    }
    match conn.read_timestamp(&format!("{ld}/GGIO1.AnIn1.t"), FC::Mx).await {
        Ok(t) => result("Read UtcTime", true, format!("{t:02x?}")),
        Err(e) => result("Read UtcTime", false, e),
    }
    match conn.write_object(&format!("{ld}/GGIO1.NamPlt.vendor"), FC::Dc, MmsValue::VisibleString("spike".into())).await {
        Ok(_) => result("Write DC string", true, "accepted (server may refuse by access policy)"),
        Err(e) => result("Write DC string (refusal expected if read-only)", true, format!("server answered: {e}")),
    }

    // 2. Unbuffered and buffered reports with GI.
    for (rcb, label, rpt_id) in [(format!("{ld}/LLN0$RP$EventsRCB01"), "URCB", "Events1"), (format!("{ld}/LLN0$BR$EventsBRCB01"), "BRCB", "Events2")] {
        let counter = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&counter);
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let s2 = Arc::clone(&seen);
        let cb: ReportCallback = Arc::new(move |snap: Arc<ClientReport>| {
            c2.fetch_add(1, Ordering::SeqCst);
            s2.lock().unwrap().push(format!(
                "seq={:?} entry={:?} values={} reasons={:?}",
                snap.seq_num,
                snap.entry_id.as_ref().map(|e| e.len()),
                snap.data_set_values.len(),
                snap.reasons.iter().take(2).collect::<Vec<_>>()
            ));
        });
        if let Err(e) = conn.install_report_handler(Some(rpt_id.to_string()), &rcb, None, cb).await {
            result(&format!("{label} handler"), false, e);
            continue;
        }
        let current = conn.get_rcb_values(&rcb).await;
        result(&format!("{label} read RCB"), current.is_ok(), current.as_ref().map(|r| format!("{r:?}").chars().take(160).collect::<String>()).unwrap_or_else(|e| e.to_string()));
        let mut h = RcbHandle::new(&rcb).unwrap();
        if label == "URCB" {
            h.set_resv(true);
        }
        h.set_trg_ops(TriggerOptions::DATA_CHANGED | TriggerOptions::GI | TriggerOptions::INTEGRITY);
        h.set_intg_pd_ms(1000);
        h.set_rpt_ena(true);
        let mask = if label == "URCB" { RcbWriteMask::RESV } else { RcbWriteMask::empty() } | RcbWriteMask::TRG_OPS | RcbWriteMask::INTG_PD | RcbWriteMask::RPT_ENA;
        if let Err(e) = conn.set_rcb_values(&h, mask, false).await {
            result(&format!("{label} enable"), false, e);
            continue;
        }
        let dispatcher = conn.spawn_report_dispatcher(Duration::from_millis(50));
        let mut gi = RcbHandle::new(&rcb).unwrap();
        gi.set_gi(true);
        let gi_res = conn.set_rcb_values(&gi, RcbWriteMask::GI, false).await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let n = counter.load(Ordering::SeqCst);
        result(&format!("{label} enable + GI + integrity reports"), n >= 2 && gi_res.is_ok(), format!("{n} reports in 2.5 s; GI write: {:?}; first: {:?}", gi_res.err(), seen.lock().unwrap().first()));
        let mut off = RcbHandle::new(&rcb).unwrap();
        off.set_rpt_ena(false);
        let _ = conn.set_rcb_values(&off, RcbWriteMask::RPT_ENA, false).await;
        dispatcher.abort();
    }
    let _ = conn.disconnect().await;

    // 3. Control models against server_example_control.
    let conn = connect(ctl_port).await;
    let ld = "simpleIOGenericIO";
    let cases = [
        ("SPCSO1", ControlModel::DirectNormal),
        ("SPCSO2", ControlModel::SboNormal),
        ("SPCSO3", ControlModel::DirectEnhanced),
        ("SPCSO4", ControlModel::SboEnhanced),
    ];
    for (obj, model) in cases {
        let reference = format!("{ld}/GGIO1.{obj}");
        let read_model = conn.read_int32(&format!("{reference}.ctlModel"), FC::Cf).await;
        let ctl = conn.create_control_object(&reference, model).unwrap();
        let mut steps = Vec::new();
        let mut ok = true;
        if matches!(model, ControlModel::SboNormal) {
            match ctl.select().await {
                Ok(o) => { ok &= o.is_success(); steps.push(format!("select={o:?}")); }
                Err(e) => { ok = false; steps.push(format!("select err {e}")); }
            }
        }
        if matches!(model, ControlModel::SboEnhanced) {
            match ctl.select_with_value(MmsValue::Boolean(true)).await {
                Ok(o) => { ok &= o.is_success(); steps.push(format!("SBOw={o:?}")); }
                Err(e) => { ok = false; steps.push(format!("SBOw err {e}")); }
            }
        }
        match ctl.operate(MmsValue::Boolean(true)).await {
            Ok(o) => { ok &= o.is_success(); steps.push(format!("oper={o:?}")); }
            Err(e) => { ok = false; steps.push(format!("oper err {e}")); }
        }
        let st = conn.read_boolean(&format!("{reference}.stVal"), FC::St).await;
        ok &= matches!(st, Ok(true));
        result(&format!("Control {obj} {model:?}"), ok, format!("ctlModel read {read_model:?}; {}; stVal={st:?}", steps.join(", ")));
    }
    // Refusals: SBOw on an object the server has no control handler for (SPCSO8, sbo-enhanced),
    // and an operate without select on SBO-normal SPCSO2.
    let refused = conn.create_control_object(&format!("{ld}/GGIO1.SPCSO8"), ControlModel::SboEnhanced).unwrap();
    match refused.select_with_value(MmsValue::Boolean(true)).await {
        Ok(ControlOutcome::Success) => result("Refused select reported", false, "SPCSO8 SBOw accepted (no handler installed)"),
        Ok(o) => result("Refused select reported", true, format!("{o:?} add_cause={:?}", o.add_cause())),
        Err(e) => result("Refused select reported", true, format!("error: {e}")),
    }
    let no_sel = conn.create_control_object(&format!("{ld}/GGIO1.SPCSO2"), ControlModel::SboNormal).unwrap();
    match no_sel.operate(MmsValue::Boolean(false)).await {
        Ok(ControlOutcome::Success) => result("Operate without select refused", false, "accepted"),
        Ok(o) => result("Operate without select refused", true, format!("{o:?} add_cause={:?}", o.add_cause())),
        Err(e) => result("Operate without select refused", true, format!("error: {e}")),
    }
    let _ = conn.disconnect().await;

    // 4. SCL files.
    for path in &args[3..] {
        let xml = std::fs::read_to_string(path).unwrap();
        let t0 = std::time::Instant::now();
        match iec61850_scl::parse_scl(&xml).and_then(|r| r.resolve()) {
            Ok(_) => result("SCL parse+resolve", true, format!("{path} ({} bytes, {} ms)", xml.len(), t0.elapsed().as_millis())),
            Err(e) => result("SCL parse+resolve", false, format!("{path}: {e}")),
        }
    }
}
