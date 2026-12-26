//! Polls a Modbus device and writes to it.

use std::time::{Duration, Instant};

use mt_modbus::{ModbusClient, ModbusConfig, ModbusTag, ModbusValue, RtuSerialConfig};
use mt_protocol::{ProtocolClient, ProtocolError};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use vt_protocol::{
    Area, LogLevel, ModbusLink, ModbusMasterSpec, PointInfo, Quality, Reading, SessionState, Stats,
    ValueFrame,
};

use super::{endianness, parity, register_type, traffic_frame};
use crate::Control;
use crate::emit::{Emitter, now_ms};

/// Fastest poll the engine runs, whatever the spec asks for.
const MIN_POLL: Duration = Duration::from_millis(20);
/// Timeouts in a row that make the master drop the link and reconnect.
const TIMEOUTS_BEFORE_RECONNECT: u32 = 3;
const MAX_BACKOFF: Duration = Duration::from_secs(10);

pub(crate) async fn run(
    spec: ModbusMasterSpec,
    mut control: mpsc::UnboundedReceiver<Control>,
    out: &Emitter,
) {
    let (points, tags, offsets) = layout(&spec);
    out.points(points);
    let poll = Duration::from_millis(spec.poll_ms).max(MIN_POLL);
    let mut stats = Stats::default();
    let mut attempt: u32 = 0;

    'session: loop {
        out.state(SessionState::Connecting);
        let (traffic_tx, mut traffic_rx) = mpsc::unbounded_channel();
        let connected = tokio::select! {
            result = connect(&spec) => result,
            () = until_closed(&mut control, out) => break 'session,
        };
        let client = match connected {
            Ok(mut client) => {
                client.set_traffic_channel(traffic_tx);
                client
            }
            Err(error) => {
                attempt += 1;
                stats.errors += 1;
                if !retry(&mut control, attempt, &error.to_string(), out).await {
                    break 'session;
                }
                continue 'session;
            }
        };
        out.state(SessionState::Connected);
        out.log(LogLevel::Info, format!("Connected to {}", spec.link));

        let mut ticker = tokio::time::interval(poll);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut timeouts = 0;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let started = Instant::now();
                    let mut deferred = Vec::new();
                    let Some(result) = read_or_close(&client, &tags, &mut control, &mut deferred).await else {
                        let _ = client.disconnect().await;
                        break 'session;
                    };
                    let latency_us = u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX);
                    stats.polls += 1;
                    stats.last_latency_us = latency_us;
                    let mut frames = Vec::new();
                    while let Ok(entry) = traffic_rx.try_recv() {
                        frames.push(traffic_frame(entry));
                    }
                    stats.frames += frames.len() as u64;
                    out.traffic(frames);
                    match result {
                        Ok(values) => {
                            timeouts = 0;
                            out.values(frame(&spec, &tags, &offsets, &values, latency_us));
                        }
                        Err(error) => {
                            stats.errors += 1;
                            out.values(ValueFrame {
                                at_ms: now_ms(),
                                latency_us,
                                readings: vec![Reading::bad(); tags.len()],
                            });
                            let lost = match &error {
                                ProtocolError::Timeout(_) => {
                                    timeouts += 1;
                                    timeouts >= TIMEOUTS_BEFORE_RECONNECT
                                }
                                ProtocolError::ConnectionFailed(_) | ProtocolError::NotConnected => true,
                                _ => false,
                            };
                            out.log(if lost { LogLevel::Error } else { LogLevel::Warn }, error.to_string());
                            if lost {
                                for (point, _) in deferred {
                                    out.written(point, Err("Not connected".into()));
                                }
                                out.stats(stats);
                                let _ = client.disconnect().await;
                                attempt = 1;
                                if !retry(&mut control, attempt, &error.to_string(), out).await {
                                    break 'session;
                                }
                                continue 'session;
                            }
                        }
                    }
                    for (point, value) in deferred {
                        write_and_report(&client, &tags, &offsets, point, value, out).await;
                    }
                    out.stats(stats);
                }
                command = control.recv() => match command {
                    None | Some(Control::Close) => {
                        let _ = client.disconnect().await;
                        break 'session;
                    }
                    Some(Control::Write { point, value }) => {
                        write_and_report(&client, &tags, &offsets, point, value, out).await;
                    }
                    // Masters serve nothing, so there is nothing to hold.
                    Some(_) => {}
                },
            }
        }
    }
    out.stats(stats);
    out.state(SessionState::Closed { error: None });
}

/// Report a lost link and wait before the next attempt. Returns `false` when
/// the app closed the session while waiting.
async fn retry(
    control: &mut mpsc::UnboundedReceiver<Control>,
    attempt: u32,
    reason: &str,
    out: &Emitter,
) -> bool {
    let wait = backoff(attempt);
    out.state(SessionState::Reconnecting {
        attempt,
        retry_in_ms: u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
        reason: reason.to_owned(),
    });
    tokio::select! {
        () = tokio::time::sleep(wait) => true,
        () = until_closed(control, out) => false,
    }
}

/// Wait for the app to close the session while there is no link, refusing
/// writes in the meantime.
async fn until_closed(control: &mut mpsc::UnboundedReceiver<Control>, out: &Emitter) {
    loop {
        match control.recv().await {
            None | Some(Control::Close) => return,
            Some(Control::Write { point, .. }) => {
                out.written(point, Err("Not connected".into()));
            }
            Some(_) => {}
        }
    }
}

/// Read every tag, unless the app closes the session first (`None`). Writes
/// that arrive meanwhile are kept in `deferred` for after the read.
async fn read_or_close(
    client: &ModbusClient,
    tags: &[ModbusTag],
    control: &mut mpsc::UnboundedReceiver<Control>,
    deferred: &mut Vec<(u32, f64)>,
) -> Option<Result<Vec<ModbusValue>, ProtocolError>> {
    let read = client.read(tags);
    tokio::pin!(read);
    loop {
        tokio::select! {
            result = &mut read => return Some(result),
            command = control.recv() => match command {
                None | Some(Control::Close) => return None,
                Some(Control::Write { point, value }) => deferred.push((point, value)),
                // Masters serve nothing, so there is nothing to hold.
                Some(_) => {}
            },
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(5);
    (Duration::from_millis(500) * 2u32.pow(exponent)).min(MAX_BACKOFF)
}

async fn connect(spec: &ModbusMasterSpec) -> Result<ModbusClient, ProtocolError> {
    let order = endianness(spec.word_order);
    let timeout = Duration::from_millis(spec.timeout_ms.max(100));
    match &spec.link {
        ModbusLink::Tcp { host, port } => {
            // The client takes an IP literal; resolve names here so hosts like
            // `plc-1.local` work too.
            let address =
                tokio::time::timeout(timeout, tokio::net::lookup_host((host.as_str(), *port)))
                    .await
                    .map_err(|_| ProtocolError::Timeout(format!("Resolving {host} timed out")))?
                    .map_err(|error| {
                        ProtocolError::ConnectionFailed(format!("Cannot resolve {host}: {error}"))
                    })?
                    .min_by_key(|address| address.is_ipv6())
                    .ok_or_else(|| {
                        ProtocolError::ConnectionFailed(format!("{host} has no address"))
                    })?;
            let ip = match address.ip() {
                std::net::IpAddr::V4(ip) => ip.to_string(),
                std::net::IpAddr::V6(ip) => format!("[{ip}]"),
            };
            ModbusClient::connect(ModbusConfig {
                ip,
                port: address.port(),
                unit_id: spec.unit_id,
                interval_ms: spec.poll_ms,
                timeout_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
                endianness: order,
            })
            .await
        }
        ModbusLink::Rtu(serial) => {
            ModbusClient::connect_rtu(
                RtuSerialConfig {
                    port_name: serial.port.clone(),
                    baud_rate: serial.baud,
                    data_bits: serial.data_bits,
                    stop_bits: serial.stop_bits,
                    parity: parity(serial.parity),
                },
                spec.unit_id,
                order,
                timeout,
            )
            .await
        }
    }
}

/// One point and one read tag per value of every block, in block order, with
/// the offset added to each tag's scaled value (0 for bits).
pub(crate) fn layout(spec: &ModbusMasterSpec) -> (Vec<PointInfo>, Vec<ModbusTag>, Vec<f64>) {
    let mut points = Vec::with_capacity(spec.point_count());
    let mut tags = Vec::with_capacity(spec.point_count());
    let mut offsets = Vec::with_capacity(spec.point_count());
    for block in &spec.blocks {
        for index in 0..block.count {
            let Some(address) = block.address_of(index) else {
                break;
            };
            let id = u32::try_from(points.len()).unwrap_or(u32::MAX);
            let name = if block.count == 1 {
                block.name.clone()
            } else {
                format!("{} {}", block.name, index + 1)
            };
            points.push(PointInfo {
                id,
                name: name.clone(),
                address: block.area.modicon_label(address),
                data_type: if block.area.is_bit() {
                    "Bool".into()
                } else {
                    block.data_type.name().into()
                },
                unit: block.unit.clone(),
                writable: block.area.writable(),
                boolean: block.area.is_bit(),
                states: Vec::new(),
            });
            tags.push(ModbusTag {
                name,
                address,
                reg_type: register_type(block.data_type),
                scale: if block.area.is_bit() || !block.scale.is_finite() || block.scale == 0.0 {
                    1.0
                } else {
                    block.scale
                },
                register_area: area_name(block.area).into(),
            });
            offsets.push(if block.area.is_bit() || !block.offset.is_finite() {
                0.0
            } else {
                block.offset
            });
        }
    }
    (points, tags, offsets)
}

fn area_name(area: Area) -> &'static str {
    match area {
        Area::Coil => "coil",
        Area::Discrete => "discrete",
        Area::Input => "input",
        Area::Holding => "holding",
    }
}

fn frame(
    spec: &ModbusMasterSpec,
    tags: &[ModbusTag],
    offsets: &[f64],
    values: &[ModbusValue],
    latency_us: u32,
) -> ValueFrame {
    let order = endianness(spec.word_order);
    let readings = tags
        .iter()
        .zip(values)
        .zip(offsets)
        .map(|((tag, value), offset)| match value {
            ModbusValue::Failed(_) => Reading::bad(),
            value => {
                let scaled = value.as_f64();
                let value = scaled + offset;
                let mut raw = [0u16; 4];
                let raw_len = if tag.is_bit_area() {
                    raw[0] = u16::from(value != 0.0);
                    1
                } else {
                    let words =
                        mt_modbus::value_to_words(unscaled(tag, scaled), &tag.reg_type, &order);
                    for (slot, word) in raw.iter_mut().zip(&words) {
                        *slot = *word;
                    }
                    words.len().min(4)
                };
                Reading {
                    value,
                    raw,
                    raw_len: u8::try_from(raw_len).unwrap_or(4),
                    quality: Quality::Good,
                }
            }
        })
        .collect();
    ValueFrame {
        at_ms: now_ms(),
        latency_us,
        readings,
    }
}

/// The register value behind an engineering value (`value / scale`),
/// rounded for integer registers.
#[allow(clippy::float_cmp)]
fn unscaled(tag: &ModbusTag, value: f64) -> f64 {
    if tag.is_bit_area() || tag.scale == 1.0 {
        return value;
    }
    let raw = value / tag.scale;
    match tag.reg_type {
        mt_modbus::RegisterType::Float32 | mt_modbus::RegisterType::Float64 => raw,
        _ => raw.round(),
    }
}

/// The registers a write of `value` (engineering units) to `point` sends, as
/// they go on the wire, or why it is refused. The same steps as [`write`], so
/// a confirmation shows what is sent. `None` for coils and unknown points.
pub fn write_registers(
    spec: &ModbusMasterSpec,
    point: u32,
    value: f64,
) -> Option<Result<Vec<u16>, String>> {
    let (_, tags, offsets) = layout(spec);
    let index = usize::try_from(point).ok()?;
    let tag = tags.get(index).filter(|tag| !tag.is_bit_area())?;
    let raw = unscaled(tag, value - offsets.get(index).copied().unwrap_or(0.0));
    Some(
        mt_modbus::check_writable(raw, &tag.reg_type)
            .map(|()| mt_modbus::value_to_words(raw, &tag.reg_type, &endianness(spec.word_order)))
            .map_err(|error| error.to_string()),
    )
}

async fn write_and_report(
    client: &ModbusClient,
    tags: &[ModbusTag],
    offsets: &[f64],
    point: u32,
    value: f64,
    out: &Emitter,
) {
    let result = write(client, tags, offsets, point, value).await;
    if let Err(error) = &result {
        out.log(LogLevel::Warn, error.clone());
    }
    out.written(point, result);
}

async fn write(
    client: &ModbusClient,
    tags: &[ModbusTag],
    offsets: &[f64],
    point: u32,
    value: f64,
) -> Result<(), String> {
    let index = usize::try_from(point).map_err(|_| format!("No point {point}"))?;
    let tag = tags.get(index).ok_or_else(|| format!("No point {point}"))?;
    let offset = offsets.get(index).copied().unwrap_or(0.0);
    client
        .write(tag, ModbusValue::Float64(unscaled(tag, value - offset)))
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use vt_protocol::{DataType, RegisterBlock, WordOrder};

    use super::*;

    #[test]
    fn layout_numbers_points_by_modicon_address() {
        let spec = ModbusMasterSpec {
            blocks: vec![
                RegisterBlock {
                    name: "Power".into(),
                    area: Area::Holding,
                    start: 10,
                    count: 2,
                    data_type: DataType::F32,
                    unit: "kW".into(),
                    scale: 1.0,
                    offset: 0.0,
                },
                RegisterBlock {
                    name: "Run".into(),
                    area: Area::Coil,
                    start: 0,
                    count: 1,
                    data_type: DataType::U16,
                    unit: String::new(),
                    scale: 1.0,
                    offset: 0.0,
                },
            ],
            word_order: WordOrder::Big,
            ..ModbusMasterSpec::default()
        };
        let (points, tags, _) = layout(&spec);
        let addresses: Vec<_> = points.iter().map(|point| point.address.as_str()).collect();
        assert_eq!(addresses, ["40011", "40013", "000001"]);
        assert_eq!(tags[1].address, 12);
        assert_eq!(points[1].unit, "kW");
        assert!(points[2].boolean && points[2].writable);
    }

    #[test]
    fn scaled_blocks_read_and_write_in_engineering_units() {
        let spec = ModbusMasterSpec {
            blocks: vec![
                RegisterBlock {
                    name: "Frequency".into(),
                    area: Area::Holding,
                    start: 3109,
                    count: 1,
                    data_type: DataType::U16,
                    unit: "Hz".into(),
                    scale: 0.01,
                    offset: 0.0,
                },
                RegisterBlock {
                    name: "Relay".into(),
                    area: Area::Coil,
                    start: 0,
                    count: 1,
                    data_type: DataType::U16,
                    unit: String::new(),
                    scale: 0.01,
                    offset: 0.0,
                },
            ],
            ..ModbusMasterSpec::default()
        };
        let (_, tags, offsets) = layout(&spec);
        assert!((tags[0].scale - 0.01).abs() < 1e-12);
        assert!(
            (tags[1].scale - 1.0).abs() < f64::EPSILON,
            "bits are never scaled"
        );
        // 50.01 Hz is register value 5001, rounded for an integer register.
        assert!((unscaled(&tags[0], 50.01) - 5001.0).abs() < f64::EPSILON);
        assert!((unscaled(&tags[1], 1.0) - 1.0).abs() < f64::EPSILON);
        let frame = frame(
            &spec,
            &tags,
            &offsets,
            &[ModbusValue::Float64(50.01), ModbusValue::Float64(1.0)],
            0,
        );
        assert_eq!(frame.readings[0].raw[0], 5001);
        assert_eq!(frame.readings[1].raw[0], 1);
    }

    #[test]
    fn write_registers_are_the_ones_sent() {
        let block = |area, data_type, scale, offset| RegisterBlock {
            name: "Value".into(),
            area,
            start: 0,
            count: 1,
            data_type,
            unit: String::new(),
            scale,
            offset,
        };
        let spec = ModbusMasterSpec {
            blocks: vec![
                block(Area::Holding, DataType::U16, 0.1, 0.0),
                block(Area::Holding, DataType::I16, 0.1, -40.0),
                block(Area::Holding, DataType::F32, 1.0, 0.0),
                block(Area::Coil, DataType::U16, 1.0, 0.0),
            ],
            word_order: WordOrder::Little,
            ..ModbusMasterSpec::default()
        };
        // 45.0 at scale 0.1 is register value 450, not 45.
        assert_eq!(write_registers(&spec, 0, 45.0), Some(Ok(vec![0x01C2])));
        // 25.0 with offset -40 is (25 + 40) / 0.1 = 650.
        assert_eq!(write_registers(&spec, 1, 25.0), Some(Ok(vec![650])));
        assert_eq!(
            write_registers(&spec, 2, 55.0),
            Some(Ok(vec![0x0000, 0x425C]))
        );
        assert!(write_registers(&spec, 0, 7_000.0).is_some_and(|words| words.is_err()));
        assert_eq!(write_registers(&spec, 3, 1.0), None);
        assert_eq!(write_registers(&spec, 9, 1.0), None);
    }

    #[test]
    fn offsets_shift_engineering_values_and_writes_take_them_off() {
        let spec = ModbusMasterSpec {
            blocks: vec![
                RegisterBlock {
                    name: "Temperature".into(),
                    area: Area::Input,
                    start: 0,
                    count: 1,
                    data_type: DataType::U16,
                    unit: "°C".into(),
                    scale: 0.1,
                    offset: -40.0,
                },
                RegisterBlock {
                    name: "Energy".into(),
                    area: Area::Holding,
                    start: 10,
                    count: 1,
                    data_type: DataType::U64,
                    unit: "Wh".into(),
                    scale: 1.0,
                    offset: 0.0,
                },
            ],
            word_order: WordOrder::Reversed,
            ..ModbusMasterSpec::default()
        };
        let (points, tags, offsets) = layout(&spec);
        assert_eq!(points[1].data_type, "UInt64");
        assert_eq!(tags[1].reg_type, mt_modbus::RegisterType::Uint64);
        assert_eq!(offsets, [-40.0, 0.0]);
        // The client returns raw x scale: 650 x 0.1 = 65.0, so 25.0 °C.
        let frame = frame(
            &spec,
            &tags,
            &offsets,
            &[
                ModbusValue::Float64(65.0),
                ModbusValue::Float64(5_000_000_123.0),
            ],
            0,
        );
        assert!((frame.readings[0].value - 25.0).abs() < 1e-9);
        assert_eq!(frame.readings[0].raw[0], 650);
        assert_eq!(frame.readings[1].raw_len, 4);
        assert_eq!(
            vt_protocol::decode_registers(
                &frame.readings[1].raw,
                DataType::U64,
                WordOrder::Reversed
            ),
            Some(5_000_000_123.0)
        );
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(1), Duration::from_millis(500));
        assert_eq!(backoff(3), Duration::from_secs(2));
        assert_eq!(backoff(40), MAX_BACKOFF);
    }
}
