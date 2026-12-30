//! IEC 61850 (MMS, IEC 61850-8-1) server for the intake substation SS-01, the same model the DNP3
//! and IEC 104 stations serve (src/utility.rs). Runs on loopback (the `iec61850-server` crate);
//! the public port (10102: 102 is the S7 server's) is the admission proxy in main.rs.
//!
//! IED `VoltrusSS01`, three logical devices:
//! - `CTRL`: LLN0, LPHD1, XCBR1-7 (CB-01, CB-02, CB-11, CB-12, CB-21, CB-22, CB-23; status only),
//!   XSWI1-3 (DS-01 incomer disconnector, DS-02 TX-1 disconnector, ES-01 earth switch; status
//!   only), sandbox breaker CB-99: CSWI99.Pos (select before operate, enhanced security) moves
//!   XCBR99.Pos. Data set `LLN0$dsBreakers`, reports `urcbBreakers01-04`, `brcbBreakers01-02`.
//! - `MEAS`: LLN0, MMXU1 (TX-1 400 V main: TotW, TotVAr, TotPF, Hz, PhV, A), MMXU2 (20 kV
//!   incomer: PhV, A), MMTR1 (TotWh, kWh), STMP1/STMP2 (TX-1 oil and winding °C). Data set
//!   `LLN0$dsMeas`, reports `urcbMeas01-04` (data change + integrity 10 s).
//! - `PROT`: LLN0, PTOC1 (CB-12 feeder overcurrent: Str, Op), PTRC1 (trip conditioning: Tr).
//!   Data set `LLN0$dsProt`, reports `urcbProt01-04`, `brcbProt01-02`.
//!
//! Nothing a client writes reaches the plant: settings and configuration are read-only (no
//! functional constraint is writable), the plant breakers accept no control, CB-99 resets to open
//! every sandbox period.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use iec61850_model::cb::OptFlds;
use iec61850_model::utc_time::UtcTime;
use iec61850_model::{
    ControlModel, ControlOptions, DataAttribute, DataAttributeType, DataObjectBuilder, DataSet,
    DataSetEntry, FC, IedModel, IedModelBuilder, LogicalDeviceBuilder, LogicalNode,
    LogicalNodeBuilder, MmsValue, NodeRef, ObjectRef, ReportControlBlock, TrgOps, cdc,
};
use iec61850_server::control::{
    AlwaysAcceptCheckHandler, AlwaysAcceptWaitHandler, ControlAction, ControlAddCause,
    ControlHandler, ControlObject, ControlObjectConfig, ControlObjectEntry,
    WaitForExecutionHandler,
};
use iec61850_server::{IedServer, IedServerConfig, WriteAccessPolicies};

use crate::utility;

pub const IED: &str = "VoltrusSS01";

/// XCBR instance, breaker name, index in utility::BREAKERS.
const BREAKERS: [(&str, &str); 7] = [
    ("XCBR1", "CB-01 20 kV incomer"),
    ("XCBR2", "CB-02 TX-1 400 V main"),
    ("XCBR3", "CB-11 intake pump P-101A"),
    ("XCBR4", "CB-12 intake pump P-101B"),
    ("XCBR5", "CB-21 high-lift pump P-501A"),
    ("XCBR6", "CB-22 high-lift pump P-501B"),
    ("XCBR7", "CB-23 high-lift pump P-501C"),
];
const SWITCHES: [(&str, &str, bool); 3] = [
    ("XSWI1", "DS-01 20 kV incomer disconnector", true),
    ("XSWI2", "DS-02 TX-1 disconnector", true),
    ("XSWI3", "ES-01 20 kV earth switch", false),
];

/// Dbpos as the 2-bit value `update_bit_string_from_int` takes: 1 = off (open), 2 = on (closed).
fn dbpos(closed: bool) -> u32 {
    if closed { 2 } else { 1 }
}

fn status_only() -> ControlOptions {
    ControlOptions::NONE.with_model(ControlModel::StatusOnly)
}

fn name_plate(desc: &str, version: &str) -> Result<iec61850_model::DataObject> {
    let vs = |v: &str| MmsValue::VisibleString(v.into());
    Ok(DataObjectBuilder::scalar("NamPlt")
        .add_da(
            "vendor",
            FC::Dc,
            DataAttributeType::VisibleString(255),
            TrgOps::NONE,
            vs("Voltrus"),
        )
        .add_da(
            "swRev",
            FC::Dc,
            DataAttributeType::VisibleString(255),
            TrgOps::NONE,
            vs(version),
        )
        .add_da(
            "d",
            FC::Dc,
            DataAttributeType::VisibleString(255),
            TrgOps::NONE,
            vs(desc),
        )
        .add_da(
            "configRev",
            FC::Dc,
            DataAttributeType::VisibleString(255),
            TrgOps::NONE,
            vs("1"),
        )
        .build()?)
}

fn rcb(
    name: &str,
    dataset: &str,
    buffered: bool,
    intg_ms: u32,
    instances: u32,
) -> ReportControlBlock {
    let mut r = ReportControlBlock::new(name, dataset);
    r.is_buffered = buffered;
    r.conf_rev = 1;
    r.trg_ops = TrgOps::DCHG | TrgOps::QCHG | TrgOps::GI | TrgOps::INTEGRITY;
    r.opt_flds = OptFlds::SEQ_NUM
        | OptFlds::TIME_STAMP
        | OptFlds::DATA_SET
        | OptFlds::REASON
        | OptFlds::DATA_REFERENCE
        | OptFlds::CONF_REV
        | if buffered {
            OptFlds::ENTRY_ID | OptFlds::BUFFER_OVERFLOW
        } else {
            OptFlds(0)
        };
    r.buf_tm_ms = if buffered { 500 } else { 1000 };
    r.intg_pd_ms = intg_ms;
    r.indexed = true;
    r.max_instances = instances;
    r
}

fn lln0(
    desc: &str,
    version: &str,
    ds: DataSet,
    rcbs: Vec<ReportControlBlock>,
) -> Result<LogicalNode> {
    let mut b = LogicalNodeBuilder::lln0()
        .add_do(cdc::ens("Mod", cdc::CdcOptions::NONE))
        .add_do(cdc::ens("Beh", cdc::CdcOptions::NONE))
        .add_do(cdc::ens("Health", cdc::CdcOptions::NONE))
        .add_do(name_plate(desc, version)?)
        .add_dataset(ds);
    for r in rcbs {
        b = b.add_rcb(r);
    }
    Ok(b.build()?)
}

fn fcd(ln: &str, fc: FC, path: &[&str]) -> DataSetEntry {
    DataSetEntry::new(ln, fc, path.iter().map(|s| s.to_string()).collect())
}

fn ln_with(
    prefix: &str,
    class: &str,
    inst: &str,
    dos: Vec<iec61850_model::DataObject>,
) -> Result<LogicalNode> {
    let mut b =
        LogicalNodeBuilder::new(prefix, class, inst).add_do(cdc::ens("Beh", cdc::CdcOptions::NONE));
    for d in dos {
        b = b.add_do(d);
    }
    Ok(b.build()?)
}

pub fn build_model(version: &str) -> Result<IedModel> {
    let none = cdc::CdcOptions::NONE;
    // CTRL
    let mut ds = Vec::new();
    for (ln, _) in BREAKERS {
        ds.push(fcd(ln, FC::St, &["Pos"]));
    }
    for (ln, _, _) in SWITCHES {
        ds.push(fcd(ln, FC::St, &["Pos"]));
    }
    ds.push(fcd("XCBR99", FC::St, &["Pos"]));
    let mut ctrl = LogicalDeviceBuilder::new("CTRL").add_ln(lln0(
        "Intake substation SS-01 switchgear",
        version,
        DataSet::new("dsBreakers", ds),
        vec![
            rcb("urcbBreakers", "LLN0$dsBreakers", false, 60_000, 4),
            rcb("brcbBreakers", "LLN0$dsBreakers", true, 60_000, 2),
        ],
    )?);
    ctrl = ctrl.add_ln(
        LogicalNodeBuilder::new("", "LPHD", "1")
            .add_do(cdc::dpl("PhyNam", none))
            .add_do(cdc::ens("PhyHealth", none))
            .add_do(cdc::sps("Proxy", none))
            .build()?,
    );
    for (ln, _) in BREAKERS
        .iter()
        .chain([("XCBR99", "CB-99 sandbox breaker")].iter())
    {
        let inst = ln.trim_start_matches("XCBR");
        ctrl = ctrl.add_ln(ln_with(
            "",
            "XCBR",
            inst,
            vec![
                cdc::dpc("Pos", none, status_only()),
                cdc::sps("Loc", none),
                cdc::ins("OpCnt", none),
                cdc::spc("BlkOpn", none, status_only()),
                cdc::spc("BlkCls", none, status_only()),
            ],
        )?);
    }
    for (ln, _, _) in SWITCHES {
        let inst = ln.trim_start_matches("XSWI");
        ctrl = ctrl.add_ln(ln_with(
            "",
            "XSWI",
            inst,
            vec![
                cdc::dpc("Pos", none, status_only()),
                cdc::sps("Loc", none),
                cdc::ins("OpCnt", none),
            ],
        )?);
    }
    let sbo = ControlOptions::HAS_CANCEL
        | ControlOptions::ORIGIN
        | ControlOptions::CTL_NUM
        | ControlOptions::ST_SELD;
    ctrl = ctrl.add_ln(ln_with(
        "",
        "CSWI",
        "99",
        vec![cdc::dpc(
            "Pos",
            none,
            sbo.with_model(ControlModel::SboEnhanced),
        )],
    )?);

    // MEAS
    let meas_ds = DataSet::new(
        "dsMeas",
        vec![
            fcd("MMXU1", FC::Mx, &["TotW"]),
            fcd("MMXU1", FC::Mx, &["TotVAr"]),
            fcd("MMXU1", FC::Mx, &["TotPF"]),
            fcd("MMXU1", FC::Mx, &["Hz"]),
            fcd("MMXU1", FC::Mx, &["PhV"]),
            fcd("MMXU1", FC::Mx, &["A"]),
            fcd("MMXU2", FC::Mx, &["PhV"]),
            fcd("MMXU2", FC::Mx, &["A"]),
            fcd("STMP1", FC::Mx, &["Tmp"]),
            fcd("STMP2", FC::Mx, &["Tmp"]),
        ],
    );
    let meas = LogicalDeviceBuilder::new("MEAS")
        .add_ln(lln0(
            "Intake substation SS-01 measurements",
            version,
            meas_ds,
            vec![rcb("urcbMeas", "LLN0$dsMeas", false, 10_000, 4)],
        )?)
        .add_ln(ln_with(
            "",
            "MMXU",
            "1",
            vec![
                cdc::mv("TotW", none, false),
                cdc::mv("TotVAr", none, false),
                cdc::mv("TotPF", none, false),
                cdc::mv("Hz", none, false),
                cdc::wye("PhV", cdc::CdcOptions::PHASES_ABC),
                cdc::wye("A", cdc::CdcOptions::PHASES_ABC),
            ],
        )?)
        .add_ln(ln_with(
            "",
            "MMXU",
            "2",
            vec![
                cdc::wye("PhV", cdc::CdcOptions::PHASES_ABC),
                cdc::wye("A", cdc::CdcOptions::PHASES_ABC),
            ],
        )?)
        .add_ln(ln_with("", "MMTR", "1", vec![cdc::bcr("TotWh", none)])?)
        .add_ln(ln_with("", "STMP", "1", vec![cdc::mv("Tmp", none, false)])?)
        .add_ln(ln_with("", "STMP", "2", vec![cdc::mv("Tmp", none, false)])?);

    // PROT
    let prot_ds = DataSet::new(
        "dsProt",
        vec![
            fcd("PTOC1", FC::St, &["Str"]),
            fcd("PTOC1", FC::St, &["Op"]),
            fcd("PTRC1", FC::St, &["Tr"]),
        ],
    );
    let prot = LogicalDeviceBuilder::new("PROT")
        .add_ln(lln0(
            "Intake substation SS-01 protection",
            version,
            prot_ds,
            vec![
                rcb("urcbProt", "LLN0$dsProt", false, 60_000, 4),
                rcb("brcbProt", "LLN0$dsProt", true, 60_000, 2),
            ],
        )?)
        .add_ln(ln_with(
            "",
            "PTOC",
            "1",
            vec![cdc::acd("Str", none), cdc::act("Op", none)],
        )?)
        .add_ln(ln_with(
            "",
            "PTRC",
            "1",
            vec![cdc::act("Tr", none), cdc::act("Op", none)],
        )?);

    Ok(IedModelBuilder::new(IED)
        .add_ld(ctrl.build()?)?
        .add_ld(meas.build()?)?
        .add_ld(prot.build()?)?
        .build()?)
}

/// Owned handle on a model attribute's shared value.
fn da(model: &IedModel, path: &str) -> Result<DataAttribute> {
    let r = ObjectRef::parse_iec(path).map_err(|e| anyhow!("{path}: {e}"))?;
    match model.node_by_object_ref(&r) {
        Some(NodeRef::Da(d)) => Ok(DataAttribute::with_shared_value(
            d.name.clone(),
            d.fc,
            d.ty,
            d.trg_ops,
            d.value.clone(),
        )),
        _ => Err(anyhow!("{path} is not a data attribute of the model")),
    }
}

fn dup(d: &DataAttribute) -> DataAttribute {
    DataAttribute::with_shared_value(d.name.clone(), d.fc, d.ty, d.trg_ops, d.value.clone())
}

/// Handles on what the updater writes.
struct Points {
    breakers: Vec<(DataAttribute, DataAttribute)>,
    cb99: (DataAttribute, DataAttribute, DataAttribute, DataAttribute), // CSWI stVal, t, XCBR stVal, t
    cb99_opcnt: DataAttribute,
    breaker_opcnt: Vec<DataAttribute>,
    /// (mag.f, t, deadband, source)
    analogs: Vec<(DataAttribute, DataAttribute, f32, Source)>,
    tot_wh: (DataAttribute, DataAttribute),
    prot: Vec<(DataAttribute, DataAttribute)>, // general, t
}

#[derive(Clone, Copy)]
enum Source {
    Analog(usize, f32),
    /// Phase value: analog index, scale, phase offset (imbalance)
    Phase(usize, f32, f32),
}

pub struct Iec61850 {
    server: IedServer,
    points: Points,
    last: std::sync::Mutex<Vec<f32>>,
    last_breakers: std::sync::Mutex<Vec<bool>>,
}

fn now_utc() -> MmsValue {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let q = iec61850_model::utc_time::TimeQuality::new(
        true,
        false,
        false,
        iec61850_model::utc_time::TimeAccuracy::bits(10).unwrap_or_else(|_| unreachable!()),
    );
    MmsValue::UtcTime(
        UtcTime::from_duration_since_epoch(d, q)
            .map(|t| t.to_bytes())
            .unwrap_or([0; 8]),
    )
}

fn set_t(t: &DataAttribute) {
    if let Ok(mut v) = t.value.write() {
        *v = now_utc();
    }
}

/// The sandbox breaker's operate handler: the CSWI99 command moves XCBR99 (through the
/// intermediate position for a moment, as a real breaker does).
struct Cb99 {
    server: IedServer,
    cswi: (DataAttribute, DataAttribute),
    xcbr: (DataAttribute, DataAttribute),
    opcnt: DataAttribute,
}

impl ControlHandler for Cb99 {
    fn operate<'a>(
        &'a self,
        _action: &'a ControlAction,
        ctl_val: &'a MmsValue,
        _test: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ControlAddCause>> + Send + 'a>>
    {
        Box::pin(async move {
            let close = matches!(ctl_val, MmsValue::Boolean(true));
            for (st, t) in [&self.cswi, &self.xcbr] {
                set_t(t);
                let _ = self.server.update_bit_string_from_int(st, 0);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            for (st, t) in [&self.cswi, &self.xcbr] {
                set_t(t);
                let _ = self.server.update_bit_string_from_int(st, dbpos(close));
            }
            let n = match self.opcnt.value.read().map(|v| v.clone()) {
                Ok(MmsValue::Integer(n)) => n as i32,
                _ => 0,
            };
            let _ = self.server.update_int32(&self.opcnt, n.wrapping_add(1));
            Ok::<(), ControlAddCause>(())
        })
    }
}

pub async fn start(internal: SocketAddr, version: &str) -> Result<Arc<Iec61850>> {
    let model = Arc::new(build_model(version)?);
    let mut config = IedServerConfig::default();
    config.max_mms_connections = 32;
    config.association_idle_timeout_ms = Some(5 * 60 * 1000);
    config.max_dynamic_datasets = 32;
    config.max_dynamic_datasets_per_association = 4;
    let mut write_access = WriteAccessPolicies::default();
    for fc in [FC::Sp, FC::Sv, FC::Se, FC::Dc, FC::Cf] {
        write_access.set(fc, false);
    }
    config.write_access_policies = write_access;
    config.vendor_name = Some("Voltrus".into());
    config.model_name = Some("Voltrus public IEC 61850 test server".into());
    config.revision = Some(version.to_owned());
    let server = IedServer::builder()
        .model(model.clone())
        .bind(internal)
        .config(config)
        .build()
        .map_err(|e| anyhow!("IEC 61850 server: {e}"))?;
    server
        .register_from_model()
        .map_err(|e| anyhow!("IEC 61850 control blocks: {e}"))?;

    let ctrl = format!("{IED}CTRL");
    let meas = format!("{IED}MEAS");
    let prot = format!("{IED}PROT");
    let m = &model;
    let mut breakers = Vec::new();
    let mut breaker_opcnt = Vec::new();
    for (ln, _) in BREAKERS {
        breakers.push((
            da(m, &format!("{ctrl}/{ln}.Pos.stVal"))?,
            da(m, &format!("{ctrl}/{ln}.Pos.t"))?,
        ));
        breaker_opcnt.push(da(m, &format!("{ctrl}/{ln}.OpCnt.stVal"))?);
    }
    let cb99 = (
        da(m, &format!("{ctrl}/CSWI99.Pos.stVal"))?,
        da(m, &format!("{ctrl}/CSWI99.Pos.t"))?,
        da(m, &format!("{ctrl}/XCBR99.Pos.stVal"))?,
        da(m, &format!("{ctrl}/XCBR99.Pos.t"))?,
    );
    let cb99_opcnt = da(m, &format!("{ctrl}/XCBR99.OpCnt.stVal"))?;
    let mag = |ln: &str, d: &str| da(m, &format!("{meas}/{ln}.{d}.mag.f"));
    let t = |ln: &str, d: &str| da(m, &format!("{meas}/{ln}.{d}.t"));
    let mut analogs = vec![
        (
            mag("MMXU1", "TotW")?,
            t("MMXU1", "TotW")?,
            2000.0,
            Source::Analog(0, 1000.0),
        ),
        (
            mag("MMXU1", "TotVAr")?,
            t("MMXU1", "TotVAr")?,
            2000.0,
            Source::Analog(1, 1000.0),
        ),
        (
            mag("MMXU1", "TotPF")?,
            t("MMXU1", "TotPF")?,
            0.005,
            Source::Analog(2, 1.0),
        ),
        (
            mag("MMXU1", "Hz")?,
            t("MMXU1", "Hz")?,
            0.005,
            Source::Analog(6, 1.0),
        ),
        (
            mag("STMP1", "Tmp")?,
            t("STMP1", "Tmp")?,
            0.2,
            Source::Analog(7, 1.0),
        ),
        (
            mag("STMP2", "Tmp")?,
            t("STMP2", "Tmp")?,
            0.2,
            Source::Analog(8, 1.0),
        ),
    ];
    let inv_sqrt3 = 1.0 / 3f32.sqrt();
    for (i, ph) in ["phsA", "phsB", "phsC"].iter().enumerate() {
        let imb = [0.0, -0.004, 0.003][i];
        let w = |ln: &str, d: &str, part: &str| da(m, &format!("{meas}/{ln}.{d}.{ph}.cVal.{part}"));
        let wt = |ln: &str, d: &str| da(m, &format!("{meas}/{ln}.{d}.{ph}.t"));
        analogs.push((
            w("MMXU1", "PhV", "mag.f")?,
            wt("MMXU1", "PhV")?,
            0.5,
            Source::Phase(5, inv_sqrt3, imb),
        ));
        analogs.push((
            w("MMXU1", "A", "mag.f")?,
            wt("MMXU1", "A")?,
            1.0,
            Source::Phase(3, 1.0, -imb),
        ));
        analogs.push((
            w("MMXU2", "PhV", "mag.f")?,
            wt("MMXU2", "PhV")?,
            20.0,
            Source::Phase(4, 1000.0 * inv_sqrt3, imb),
        ));
        // 20 kV side current: the 400 V current through the 20 kV / 400 V ratio.
        analogs.push((
            w("MMXU2", "A", "mag.f")?,
            wt("MMXU2", "A")?,
            0.05,
            Source::Phase(3, 0.02, -imb),
        ));
    }
    let tot_wh = (
        da(m, &format!("{meas}/MMTR1.TotWh.actVal"))?,
        da(m, &format!("{meas}/MMTR1.TotWh.t"))?,
    );
    let prot_pts = vec![
        (
            da(m, &format!("{prot}/PTOC1.Str.general"))?,
            da(m, &format!("{prot}/PTOC1.Str.t"))?,
        ),
        (
            da(m, &format!("{prot}/PTOC1.Op.general"))?,
            da(m, &format!("{prot}/PTOC1.Op.t"))?,
        ),
        (
            da(m, &format!("{prot}/PTRC1.Tr.general"))?,
            da(m, &format!("{prot}/PTRC1.Tr.t"))?,
        ),
    ];

    // Fixed values: behaviour on, health ok, switch positions, sandbox breaker open.
    for ld in [&ctrl, &meas, &prot] {
        for d in ["Mod", "Beh", "Health"] {
            if let Ok(a) = da(m, &format!("{ld}/LLN0.{d}.stVal")) {
                let _ = server.update_int32(&a, 1);
            }
        }
    }
    for (ln, _, closed) in SWITCHES {
        let st = da(m, &format!("{ctrl}/{ln}.Pos.stVal"))?;
        set_t(&da(m, &format!("{ctrl}/{ln}.Pos.t"))?);
        let _ = server.update_bit_string_from_int(&st, dbpos(closed));
    }

    // Sandbox breaker control.
    let handler = Arc::new(Cb99 {
        server: server.clone(),
        cswi: (dup(&cb99.0), dup(&cb99.1)),
        xcbr: (dup(&cb99.2), dup(&cb99.3)),
        opcnt: dup(&cb99_opcnt),
    });
    let mut cfg =
        ControlObjectConfig::new("Pos", "CSWI99", ctrl.as_str(), ControlModel::SboEnhanced);
    cfg.sbo_timeout_ms = 30_000;
    let entry = ControlObjectEntry::new(ControlObject::new(cfg))
        .with_check(Arc::new(AlwaysAcceptCheckHandler))
        .with_wait(Arc::new(AlwaysAcceptWaitHandler) as Arc<dyn WaitForExecutionHandler>)
        .with_operate(handler as Arc<dyn ControlHandler>);
    server.control_objects().register(entry);

    let handle = server
        .start()
        .await
        .map_err(|e| anyhow!("IEC 61850 server on {internal}: {e}"))?;
    tracing::info!("IEC 61850 server {IED} on {}", handle.bound_addr);
    // The handle stops the server when dropped: keep it for the life of the process.
    std::mem::forget(handle);

    let me = Arc::new(Iec61850 {
        server,
        points: Points {
            breakers,
            cb99,
            cb99_opcnt,
            breaker_opcnt,
            analogs,
            tot_wh,
            prot: prot_pts,
        },
        last: std::sync::Mutex::new(Vec::new()),
        last_breakers: std::sync::Mutex::new(Vec::new()),
    });
    me.reset_sandbox();
    Ok(me)
}

impl Iec61850 {
    /// Copy the substation snapshot in (values past their deadband, breaker changes).
    pub fn update(&self, substation: &utility::Shared) {
        let snap = substation.read().unwrap().snap.clone();
        let p = &self.points;
        let Ok(_guard) = self.server.lock_data_model() else {
            return;
        };
        {
            let mut last = self.last_breakers.lock().unwrap();
            let first = last.is_empty();
            if first {
                *last = vec![!snap.breakers[0]; snap.breakers.len()];
            }
            for (i, ((st, t), &closed)) in p.breakers.iter().zip(snap.breakers.iter()).enumerate() {
                if first || last[i] != closed {
                    set_t(t);
                    let _ = self.server.update_bit_string_from_int(st, dbpos(closed));
                    if !first {
                        let n = match p.breaker_opcnt[i].value.read().map(|v| v.clone()) {
                            Ok(MmsValue::Integer(n)) => n as i32,
                            _ => 0,
                        };
                        let _ = self
                            .server
                            .update_int32(&p.breaker_opcnt[i], n.wrapping_add(1));
                    }
                    last[i] = closed;
                }
            }
        }
        {
            let mut last = self.last.lock().unwrap();
            if last.len() != p.analogs.len() {
                *last = vec![f32::NAN; p.analogs.len()];
            }
            for (i, (mag, t, db, src)) in p.analogs.iter().enumerate() {
                let v = match *src {
                    Source::Analog(k, scale) => snap.analogs[k] as f32 * scale,
                    Source::Phase(k, scale, imb) => snap.analogs[k] as f32 * scale * (1.0 + imb),
                };
                if last[i].is_nan() || (v - last[i]).abs() >= *db {
                    set_t(t);
                    let _ = self.server.update_float32(mag, v);
                    last[i] = v;
                }
            }
        }
        let kwh = snap.counters[0] as i64;
        if !matches!(p.tot_wh.0.value.read().map(|v| v.clone()), Ok(MmsValue::Integer(n)) if n == kwh)
        {
            set_t(&p.tot_wh.1);
            let _ = self.server.update_int64(&p.tot_wh.0, kwh);
        }
        let trip = snap.singles[0];
        for (general, t) in &p.prot {
            if !matches!(general.value.read().map(|v| v.clone()), Ok(MmsValue::Boolean(b)) if b == trip)
            {
                set_t(t);
                let _ = self.server.update_boolean(general, trip);
            }
        }
    }

    pub fn reset_sandbox(&self) {
        let (cs, ct, xs, xt) = &self.points.cb99;
        let _ = &self.points.cb99_opcnt;
        for (st, t) in [(cs, ct), (xs, xt)] {
            set_t(t);
            let _ = self.server.update_bit_string_from_int(st, dbpos(false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_builds_with_the_documented_names() {
        let m = build_model("0.0.0").unwrap();
        for p in [
            "VoltrusSS01CTRL/XCBR4.Pos.stVal",
            "VoltrusSS01CTRL/CSWI99.Pos.ctlModel",
            "VoltrusSS01MEAS/MMXU1.PhV.phsA.cVal.mag.f",
            "VoltrusSS01MEAS/MMTR1.TotWh.actVal",
            "VoltrusSS01PROT/PTOC1.Op.general",
        ] {
            da(&m, p).unwrap();
        }
    }
}
