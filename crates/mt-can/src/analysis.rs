//! Finding signals in recordings nobody has a DBC for: compare two recordings bit by bit, statistics of one identifier,
//! a search for smoothly moving values, a search for bits that flip as often as something was done, and traffic over time.
//!
//! Bits are numbered as in DBC files: bit `n` is bit `n % 8` (0 = least significant) of byte `n / 8`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::dbc::{ByteOrder, Signal, ValueType, extract, sign_extend};
use crate::log::LogRecord;

/// The data frames of each identifier, in order; the key is [`crate::frame::frame_key`].
fn by_id<'a>(recs: impl IntoIterator<Item = &'a LogRecord>) -> BTreeMap<u32, Vec<&'a LogRecord>> {
    let mut m: BTreeMap<u32, Vec<&LogRecord>> = BTreeMap::new();
    for r in recs {
        m.entry(r.frame.key()).or_default().push(r);
    }
    m
}

fn split_key(key: u32) -> (u32, bool) {
    (key & 0x1FFF_FFFF, key & 0x8000_0000 != 0)
}

fn bit(data: &[u8], n: usize) -> Option<bool> {
    data.get(n / 8).map(|b| b >> (n % 8) & 1 == 1)
}

// ── Compare ──

/// How a bit behaves on the two sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BitChange {
    /// One steady value in A, the other in B.
    Flips,
    /// Steady in B, but takes the other value at times in A.
    MovesInA,
    /// Steady in A, but takes the other value at times in B.
    MovesInB,
    /// Moves on both sides, but is mostly 1 on one and mostly 0 on the other.
    Leans,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BitDiff {
    pub bit: u16,
    pub change: BitChange,
    /// How often the bit is 1 on each side, 0 to 1.
    pub on_a: f64,
    pub on_b: f64,
}

/// Values of a byte seen on one side only.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ByteDiff {
    pub byte: u16,
    pub only_a: Vec<u8>,
    pub only_b: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdDiff {
    pub id: u32,
    pub ext: bool,
    pub count_a: usize,
    pub count_b: usize,
    /// 0 to 1: how well this identifier tells the two sides apart.
    pub score: f64,
    pub bits: Vec<BitDiff>,
    pub bytes: Vec<ByteDiff>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdCount {
    pub id: u32,
    pub ext: bool,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub frames_a: usize,
    pub frames_b: usize,
    pub ids_a: usize,
    pub ids_b: usize,
    pub only_a: Vec<IdCount>,
    pub only_b: Vec<IdCount>,
    /// Identifiers on both sides with a difference, best candidates first.
    pub changed: Vec<IdDiff>,
    /// Identifiers on both sides without one.
    pub same: usize,
}

/// A bit that moves on both sides counts as leaning from this difference in how often it is 1.
const LEAN: f64 = 0.8;
/// Fewer frames than this on a side make "steady" weak evidence.
const ENOUGH: f64 = 8.0;

/// Compares recording `a` (while the thing happens) with `b` (without it, or in the other state).
pub fn compare(a: &[LogRecord], b: &[LogRecord]) -> Comparison {
    let (ma, mb) = (by_id(a), by_id(b));
    let only = |x: &BTreeMap<u32, Vec<&LogRecord>>, y: &BTreeMap<u32, Vec<&LogRecord>>| {
        let mut v: Vec<IdCount> = x
            .iter()
            .filter(|(k, _)| !y.contains_key(k))
            .map(|(k, r)| IdCount { id: split_key(*k).0, ext: split_key(*k).1, count: r.len() })
            .collect();
        v.sort_by_key(|c| std::cmp::Reverse(c.count));
        v
    };
    let mut changed: Vec<IdDiff> = Vec::new();
    let mut same = 0;
    for (k, ra) in &ma {
        let Some(rb) = mb.get(k) else { continue };
        match diff_id(*k, ra, rb) {
            Some(d) => changed.push(d),
            None => same += 1,
        }
    }
    changed.sort_by(|p, q| q.score.total_cmp(&p.score).then(p.bits.len().cmp(&q.bits.len())).then(p.id.cmp(&q.id)));
    Comparison { frames_a: a.len(), frames_b: b.len(), ids_a: ma.len(), ids_b: mb.len(), only_a: only(&ma, &mb), only_b: only(&mb, &ma), changed, same }
}

/// Per bit: frames that carry it, and frames in which it is 1.
fn ones(recs: &[&LogRecord], bits: usize) -> Vec<(u32, u32)> {
    let mut v = vec![(0, 0); bits];
    for r in recs {
        for (n, c) in v.iter_mut().enumerate() {
            if let Some(on) = bit(&r.frame.data, n) {
                c.0 += 1;
                c.1 += on as u32;
            }
        }
    }
    v
}

fn diff_id(key: u32, a: &[&LogRecord], b: &[&LogRecord]) -> Option<IdDiff> {
    let len = a.iter().chain(b).map(|r| r.frame.data.len()).max().unwrap_or(0);
    let (oa, ob) = (ones(a, len * 8), ones(b, len * 8));
    let mut bits = Vec::new();
    let mut score: f64 = 0.0;
    for (n, (&(na, a1), &(nb, b1))) in oa.iter().zip(&ob).enumerate() {
        if na == 0 || nb == 0 {
            continue;
        }
        let (on_a, on_b) = (a1 as f64 / na as f64, b1 as f64 / nb as f64);
        let (steady_a, steady_b) = (a1 == 0 || a1 == na, b1 == 0 || b1 == nb);
        let d = (on_a - on_b).abs();
        let (change, s) = match (steady_a, steady_b) {
            (true, true) if d == 1.0 => (BitChange::Flips, 1.0),
            (true, true) => continue,
            (false, true) => (BitChange::MovesInA, 0.4 + 0.5 * d),
            (true, false) => (BitChange::MovesInB, 0.3 + 0.5 * d),
            (false, false) if d >= LEAN => (BitChange::Leans, 0.9 * d),
            _ => continue,
        };
        score = score.max(s * (na.min(nb) as f64 / ENOUGH).min(1.0));
        bits.push(BitDiff { bit: n as u16, change, on_a, on_b });
    }
    let mut bytes = Vec::new();
    for i in 0..len {
        let seen = |recs: &[&LogRecord]| {
            let mut s = [false; 256];
            recs.iter().filter_map(|r| r.frame.data.get(i)).for_each(|b| s[*b as usize] = true);
            s
        };
        let (sa, sb) = (seen(a), seen(b));
        let only = |x: &[bool; 256], y: &[bool; 256]| (0..=255u8).filter(|v| x[*v as usize] && !y[*v as usize]).collect::<Vec<u8>>();
        let (only_a, only_b) = (only(&sa, &sb), only(&sb, &sa));
        if !only_a.is_empty() || !only_b.is_empty() {
            bytes.push(ByteDiff { byte: i as u16, only_a, only_b });
        }
    }
    if bits.is_empty() && bytes.is_empty() {
        return None;
    }
    let (id, ext) = split_key(key);
    Some(IdDiff { id, ext, count_a: a.len(), count_b: b.len(), score, bits, bytes })
}

// ── One identifier ──

/// What a byte looks like it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ByteKind {
    Steady,
    /// Counts up by one, frame by frame (the byte, or one half of it).
    Counter,
    /// Jumps to an unrelated value nearly every frame, as checksums do.
    Scrambled,
    Changing,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ByteStats {
    pub kind: ByteKind,
    pub min: u8,
    pub max: u8,
    pub distinct: usize,
    /// The most frequent values with their counts, at most 16.
    pub top: Vec<(u8, u32)>,
    /// Values over time, thinned out to at most [`SERIES_MAX`] points: `[ts, value]`.
    pub series: Vec<(u64, f64)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdDetails {
    pub id: u32,
    pub ext: bool,
    pub count: usize,
    pub first_ts: u64,
    pub last_ts: u64,
    pub lengths: Vec<usize>,
    /// Time between frames, ms; `None` for a single frame.
    pub min_ms: Option<f64>,
    pub mean_ms: Option<f64>,
    pub max_ms: Option<f64>,
    /// Frames per interval class: up to `ms` milliseconds.
    pub intervals: Vec<(f64, u32)>,
    pub bytes: Vec<ByteStats>,
    /// Per bit: how often it changes from one frame to the next, 0 to 1.
    pub flips: Vec<f64>,
    /// Per bit: how often it is 1, 0 to 1.
    pub on: Vec<f64>,
}

/// Most points of a series sent to the screen.
pub const SERIES_MAX: usize = 1500;

/// Thins `v` out, keeping the lowest and highest value of each stretch so that peaks stay visible.
fn thin(v: Vec<(u64, f64)>) -> Vec<(u64, f64)> {
    if v.len() <= SERIES_MAX {
        return v;
    }
    let step = v.len().div_ceil(SERIES_MAX / 2);
    let mut out = Vec::with_capacity(SERIES_MAX);
    for c in v.chunks(step) {
        let mut lo = c[0];
        let mut hi = c[0];
        for p in c {
            if p.1 < lo.1 {
                lo = *p;
            }
            if p.1 > hi.1 {
                hi = *p;
            }
        }
        if lo.0 <= hi.0 {
            out.extend([lo, hi]);
        } else {
            out.extend([hi, lo]);
        }
    }
    out
}

const INTERVALS_MS: [f64; 13] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0];

pub fn details(recs: &[LogRecord], key: u32) -> Option<IdDetails> {
    let recs: Vec<&LogRecord> = recs.iter().filter(|r| r.frame.key() == key).collect();
    let (first, last) = (recs.first()?, recs.last()?);
    let len = recs.iter().map(|r| r.frame.data.len()).max().unwrap_or(0);
    let mut lengths: Vec<usize> = recs.iter().map(|r| r.frame.data.len()).collect::<HashSet<_>>().into_iter().collect();
    lengths.sort_unstable();
    let gaps: Vec<f64> = recs.windows(2).map(|w| w[1].ts_us.saturating_sub(w[0].ts_us) as f64 / 1000.0).collect();
    let mut intervals: Vec<(f64, u32)> = INTERVALS_MS.iter().map(|m| (*m, 0)).collect();
    intervals.push((f64::MAX, 0));
    for g in &gaps {
        if let Some(c) = intervals.iter_mut().find(|c| *g <= c.0) {
            c.1 += 1;
        }
    }
    let mut flips = vec![0u32; len * 8];
    let mut pairs = vec![0u32; len * 8];
    for w in recs.windows(2) {
        for n in 0..len * 8 {
            if let (Some(p), Some(q)) = (bit(&w[0].frame.data, n), bit(&w[1].frame.data, n)) {
                pairs[n] += 1;
                flips[n] += (p != q) as u32;
            }
        }
    }
    let bytes = (0..len)
        .map(|i| {
            let v: Vec<(u64, u8)> = recs.iter().filter_map(|r| r.frame.data.get(i).map(|b| (r.ts_us, *b))).collect();
            let mut hist = [0u32; 256];
            v.iter().for_each(|(_, b)| hist[*b as usize] += 1);
            let mut top: Vec<(u8, u32)> = (0..=255u8).filter(|b| hist[*b as usize] > 0).map(|b| (b, hist[b as usize])).collect();
            let (min, max, distinct) = (top.first().map_or(0, |t| t.0), top.last().map_or(0, |t| t.0), top.len());
            top.sort_by(|p, q| q.1.cmp(&p.1).then(p.0.cmp(&q.0)));
            top.truncate(16);
            let values: Vec<u8> = v.iter().map(|p| p.1).collect();
            ByteStats { kind: byte_kind(&values, distinct), min, max, distinct, top, series: thin(v.into_iter().map(|(t, b)| (t, b as f64)).collect()) }
        })
        .collect();
    let (id, ext) = split_key(key);
    Some(IdDetails {
        id,
        ext,
        count: recs.len(),
        first_ts: first.ts_us,
        last_ts: last.ts_us,
        lengths,
        min_ms: gaps.iter().copied().reduce(f64::min),
        mean_ms: (!gaps.is_empty()).then(|| gaps.iter().sum::<f64>() / gaps.len() as f64),
        max_ms: gaps.iter().copied().reduce(f64::max),
        intervals: intervals.into_iter().filter(|c| c.1 > 0).map(|c| (if c.0 == f64::MAX { 0.0 } else { c.0 }, c.1)).collect(),
        bytes,
        flips: flips.iter().zip(&pairs).map(|(f, n)| if *n == 0 { 0.0 } else { *f as f64 / *n as f64 }).collect(),
        on: ones(&recs, len * 8).into_iter().map(|(n, o)| if n == 0 { 0.0 } else { o as f64 / n as f64 }).collect(),
    })
}

fn byte_kind(v: &[u8], distinct: usize) -> ByteKind {
    if distinct <= 1 {
        return ByteKind::Steady;
    }
    let pairs = v.len().saturating_sub(1).max(1) as f64;
    let share = |f: &dyn Fn(u8, u8) -> bool| v.windows(2).filter(|w| f(w[0], w[1])).count() as f64 / pairs;
    if v.len() >= 8 {
        let whole = share(&|p, q| q == p.wrapping_add(1));
        let low = share(&|p, q| q & 15 == (p.wrapping_add(1)) & 15);
        let high = share(&|p, q| q >> 4 == ((p >> 4) + 1) & 15);
        if whole.max(low).max(high) >= 0.9 {
            return ByteKind::Counter;
        }
    }
    // A checksum takes many values and moves far between frames; a real value moves in small steps.
    let far = share(&|p, q| p.abs_diff(q) > 24);
    if v.len() >= 32 && distinct >= 12 && far >= 0.6 { ByteKind::Scrambled } else { ByteKind::Changing }
}

// ── Values of a field ──

/// A field of a frame, as in a DBC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldSpec {
    pub start_bit: u16,
    pub length: u16,
    pub motorola: bool,
    pub signed: bool,
}

impl FieldSpec {
    /// The bits it covers, in DBC numbering.
    pub fn bits(self) -> impl Iterator<Item = u32> {
        crate::dbc::bit_positions(&self.signal()).collect::<Vec<_>>().into_iter()
    }

    fn signal(self) -> Signal {
        Signal {
            name: String::new(),
            start_bit: self.start_bit,
            length: self.length,
            byte_order: if self.motorola { ByteOrder::Motorola } else { ByteOrder::Intel },
            value_type: if self.signed { ValueType::Signed } else { ValueType::Unsigned },
            factor: 1.0,
            offset: 0.0,
            min: 0.0,
            max: 0.0,
            unit: String::new(),
            receivers: Vec::new(),
            multiplex: None,
            mux_switch: None,
            mux_values: Vec::new(),
            comment: String::new(),
            values: Vec::new(),
            mux_idx: None,
        }
    }
}

/// The raw values of a field over time, thinned out for the screen.
pub fn series(recs: &[LogRecord], key: u32, field: FieldSpec) -> Vec<(u64, f64)> {
    let s = field.signal();
    thin(
        recs.iter()
            .filter(|r| r.frame.key() == key)
            .filter_map(|r| extract(&r.frame.data, &s).map(|v| (r.ts_us, if field.signed { sign_extend(v, field.length) as f64 } else { v as f64 })))
            .collect(),
    )
}

// ── Smooth signals ──

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmoothSearch {
    /// Identifiers to search (keys); all when empty.
    #[serde(default)]
    pub keys: Vec<u32>,
    pub min_bits: u16,
    pub max_bits: u16,
    /// Bits to move on between two tries.
    pub step: u16,
    /// 0 (finds more) to 1 (only the smoothest).
    pub strictness: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmoothSignal {
    pub id: u32,
    pub ext: bool,
    #[serde(flatten)]
    pub field: FieldSpec,
    pub min: f64,
    pub max: f64,
    pub distinct: usize,
    /// 0 to 1, 1 for a value that moves in tiny steps over a wide range.
    pub score: f64,
}

/// Frames per identifier that are looked at, a contiguous stretch in the middle of the busiest part.
const SMOOTH_FRAMES: usize = 6000;
/// Most candidates returned.
const SMOOTH_MAX: usize = 300;

/// Looks for fields that move the way physical values do: over a range, in steps small compared to it.
/// Of overlapping candidates of one identifier only the best is kept.
pub fn find_smooth(recs: &[LogRecord], q: &SmoothSearch) -> Vec<SmoothSignal> {
    let (min_bits, max_bits, step) = (q.min_bits.clamp(2, 32), q.max_bits.clamp(2, 32), q.step.clamp(1, 32));
    let loose = 1.0 - q.strictness.clamp(0.0, 1.0);
    // The mean step, and the share of big jumps, a value may have.
    let limit = (0.12 * loose + 0.004, 0.03 * loose);
    let mut out = Vec::new();
    for (key, rs) in by_id(recs) {
        if !q.keys.is_empty() && !q.keys.contains(&key) || rs.len() < 20 {
            continue;
        }
        let skip = rs.len().saturating_sub(SMOOTH_FRAMES) / 2;
        let rs = &rs[skip..rs.len().min(skip + SMOOTH_FRAMES)];
        let bits = rs.iter().map(|r| r.frame.data.len()).max().unwrap_or(0) as u16 * 8;
        let mut found: Vec<(SmoothSignal, u128, u128)> = Vec::new();
        let mut len = max_bits;
        while len >= min_bits {
            for at in (0..bits).step_by(step as usize) {
                for motorola in [false, true] {
                    // Inside one byte both orders are the same field.
                    if motorola && len <= 8 && at % 8 + len <= 8 {
                        continue;
                    }
                    // `at` counts from the first bit on the wire for Motorola fields: 0 is bit 7 of byte 0.
                    let start_bit = if motorola { at / 8 * 8 + 7 - at % 8 } else { at };
                    if at + len > bits {
                        continue;
                    }
                    let field = FieldSpec { start_bit, length: len, motorola, signed: false };
                    if let Some((s, pos)) = smooth_field(key, field, rs, limit) {
                        found.push(s_with(s, pos));
                    }
                }
            }
            len -= 1;
        }
        found.sort_by(|p, q| q.0.score.total_cmp(&p.0.score).then(q.0.field.length.cmp(&p.0.field.length)));
        let mut taken = [0u128; 2];
        for (s, lo, hi) in found {
            if taken[0] & lo == 0 && taken[1] & hi == 0 {
                taken[0] |= lo;
                taken[1] |= hi;
                out.push(s);
            }
        }
    }
    out.sort_by(|p: &SmoothSignal, q| q.score.total_cmp(&p.score));
    out.truncate(SMOOTH_MAX);
    out
}

/// The bits a field covers as two masks (bits 0-127 and 128-255; the rest of a long CAN FD frame shares the last bit).
fn s_with(s: SmoothSignal, pos: Vec<u32>) -> (SmoothSignal, u128, u128) {
    let (mut lo, mut hi) = (0, 0);
    for p in pos {
        if p < 128 { lo |= 1u128 << p } else { hi |= 1u128 << (p - 128).min(127) }
    }
    (s, lo, hi)
}

fn smooth_field(key: u32, field: FieldSpec, rs: &[&LogRecord], limit: (f64, f64)) -> Option<(SmoothSignal, Vec<u32>)> {
    let sig = field.signal();
    let raw: Vec<u64> = rs.iter().filter_map(|r| extract(&r.frame.data, &sig)).collect();
    if raw.len() < 20 {
        return None;
    }
    // Idle bits at the bottom mean the value starts further up: a shorter field describes it.
    let varies = raw.iter().fold(0, |m, v| m | (v ^ raw[0]));
    if varies & 0xF == 0 {
        return None;
    }
    let try_as = |signed: bool| {
        let v: Vec<f64> = raw.iter().map(|b| if signed { sign_extend(*b, field.length) as f64 } else { *b as f64 }).collect();
        let (min, max) = v.iter().fold((f64::MAX, f64::MIN), |(lo, hi), x| (lo.min(*x), hi.max(*x)));
        let range = max - min;
        // The values have to use a fair part of the field, or it is a smaller field with idle bits above.
        if range < 6.0 || range < (1u64 << field.length) as f64 / 24.0 {
            return None;
        }
        // Large steps weigh most: a counter that wraps or a byte boundary crossed the wrong way gives itself away.
        let moved = v.windows(2).filter(|w| w[0] != w[1]).count();
        if moved < 6 {
            return None;
        }
        let rough = (v.windows(2).map(|w| ((w[1] - w[0]) / range).powi(2)).sum::<f64>() / moved as f64).sqrt();
        let jumps = v.windows(2).filter(|w| (w[1] - w[0]).abs() > range * 0.4).count() as f64 / moved as f64;
        // A counter climbs by the same step all the time and drops back: smooth by the numbers, but not a value.
        let mut steps: BTreeMap<i64, usize> = BTreeMap::new();
        v.windows(2).filter(|w| w[0] != w[1]).for_each(|w| *steps.entry((w[1] - w[0]) as i64).or_default() += 1);
        let common = steps.values().max().copied().unwrap_or(0) as f64 / moved as f64;
        if rough > limit.0 || jumps > limit.1 || common > 0.9 && jumps > 0.0 {
            return None;
        }
        Some((rough, min, max, v))
    };
    let u = try_as(false);
    let s = try_as(true);
    let (signed, (rough, min, max, v)) = match (u, s) {
        (Some(u), Some(s)) if s.0 < u.0 * 0.9 => (true, s),
        (Some(u), _) => (false, u),
        (None, Some(s)) => (true, s),
        _ => return None,
    };
    let distinct = v.iter().map(|x| *x as i64).collect::<HashSet<_>>().len();
    if distinct < 6 {
        return None;
    }
    let (id, ext) = split_key(key);
    // A wider field with the same shape carries more detail; prefer it slightly.
    let detail = ((distinct as f64).log2() / 16.0).min(1.0);
    let score = ((1.0 - rough / 0.125) * 0.7 + detail * 0.3).clamp(0.0, 1.0);
    let pos = crate::dbc::bit_positions(&sig).collect();
    Some((SmoothSignal { id, ext, field: FieldSpec { signed, ..field }, min, max, distinct, score }, pos))
}

// ── On/off signals ──

/// A bit that goes on and off about as often as something was done.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToggleBit {
    pub id: u32,
    pub ext: bool,
    pub bit: u16,
    /// The value it rests at: the one the recording starts with.
    pub idle: bool,
    /// How many times it left that value.
    pub times: usize,
    /// When it changed, µs, first to last.
    pub changes: Vec<u64>,
    /// 0 to 1.
    pub score: f64,
}

const TOGGLES_MAX: usize = 300;

/// Bits that left their idle value about `times` times in the recording: press a button four times, look for four.
/// Changes shorter than two frames count too; allows one more or less.
pub fn find_toggles(recs: &[LogRecord], times: usize) -> Vec<ToggleBit> {
    let mut out = Vec::new();
    if times == 0 {
        return out;
    }
    // One more change than wanted is enough to rule a bit out.
    let limit = (times + 1) * 2;
    for (key, rs) in by_id(recs) {
        let bits = rs.iter().map(|r| r.frame.data.len()).max().unwrap_or(0) * 8;
        let (id, ext) = split_key(key);
        for n in 0..bits {
            let mut idle = None;
            let mut last = false;
            let mut changes = Vec::new();
            for r in &rs {
                let Some(v) = bit(&r.frame.data, n) else { continue };
                if idle.is_none() {
                    idle = Some(v);
                } else if v != last {
                    changes.push(r.ts_us);
                    if changes.len() > limit {
                        break;
                    }
                }
                last = v;
            }
            let (Some(idle), 1..) = (idle, changes.len()) else { continue };
            if changes.len() > limit {
                continue;
            }
            let left = changes.len().div_ceil(2);
            if left.abs_diff(times) > 1 || left.abs_diff(times) == 1 && times == 1 {
                continue;
            }
            // Best: the right number of times, and back to idle at the end.
            let mut score: f64 = if left == times { 1.0 } else { 0.5 };
            if changes.len() % 2 == 1 {
                score -= 0.15;
            }
            out.push(ToggleBit { id, ext, bit: n as u16, idle, times: left, changes, score });
        }
    }
    out.sort_by(|p, q| q.score.total_cmp(&p.score).then(p.id.cmp(&q.id)).then(p.bit.cmp(&q.bit)));
    out.truncate(TOGGLES_MAX);
    out
}

// ── Traffic over time ──

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub first_ts: u64,
    pub last_ts: u64,
    pub rows: Vec<ActivityRow>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityRow {
    pub id: u32,
    pub ext: bool,
    pub count: usize,
    /// Frames in each slice of the time.
    pub bins: Vec<u32>,
}

/// Frames of every identifier in `bins` equal slices of the recording.
pub fn activity(recs: &[LogRecord], bins: usize) -> Activity {
    let bins = bins.clamp(1, 2000);
    let first_ts = recs.iter().map(|r| r.ts_us).min().unwrap_or(0);
    let last_ts = recs.iter().map(|r| r.ts_us).max().unwrap_or(0);
    let span = (last_ts - first_ts + 1) as u128;
    let rows = by_id(recs)
        .into_iter()
        .map(|(key, rs)| {
            let mut b = vec![0; bins];
            for r in &rs {
                b[((r.ts_us - first_ts) as u128 * bins as u128 / span) as usize] += 1;
            }
            let (id, ext) = split_key(key);
            ActivityRow { id, ext, count: rs.len(), bins: b }
        })
        .collect();
    Activity { first_ts, last_ts, rows }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{CanFrame, Direction, frame_key};

    fn rec(ts: u64, id: u32, data: &[u8]) -> LogRecord {
        LogRecord { ts_us: ts, iface: String::new(), dir: Direction::Rx, frame: CanFrame::new(id, data).unwrap() }
    }

    /// A made-up car: 0x100 speed (16 bit big-endian) with counter and checksum, 0x200 brake bit 5 of byte 2, 0x300 steady.
    fn drive(brake: impl Fn(usize) -> bool) -> Vec<LogRecord> {
        let mut v = Vec::new();
        for i in 0..2000usize {
            let t = i as u64 * 10_000;
            let speed = (6000.0 + 5000.0 * (i as f64 / 180.0).sin()) as u16;
            let [h, l] = speed.to_be_bytes();
            let n = (i % 16) as u8;
            v.push(rec(t, 0x100, &[h, l, 0x40 | n, h.wrapping_mul(31) ^ l.wrapping_mul(77) ^ n.wrapping_mul(53)]));
            v.push(rec(t + 100, 0x200, &[0, 0x7F, if brake(i) { 0x21 } else { 0x01 }]));
            v.push(rec(t + 200, 0x300, &[1, 2, 3]));
        }
        v
    }

    #[test]
    fn compare_finds_the_brake_bit() {
        let (mut on, off) = (drive(|_| true), drive(|_| false));
        on.push(rec(1, 0x400, &[1]));
        let c = compare(&on, &off);
        assert_eq!((c.only_a.len(), c.only_a[0].id, c.only_b.len(), c.same), (1, 0x400, 0, 2), "speed, counter and checksum take the same values on both sides");
        let top = &c.changed[0];
        assert_eq!((top.id, top.score, top.bits.len()), (0x200, 1.0, 1));
        assert_eq!((top.bits[0].bit, top.bits[0].change, top.bits[0].on_a), (21, BitChange::Flips, 1.0));
        assert_eq!((top.bytes[0].byte, top.bytes[0].only_a.as_slice(), top.bytes[0].only_b.as_slice()), (2, &[0x21][..], &[0x01][..]));
        // Pressed only now and then against a background without it.
        let c = compare(&drive(|i| i % 400 < 40), &off);
        assert_eq!((c.changed[0].id, c.changed[0].bits[0].change), (0x200, BitChange::MovesInA));
        // Marked by hand, a little late: the bit is not clean but still leans.
        let c = compare(&drive(|i| i > 100), &drive(|i| i < 100));
        assert_eq!((c.changed[0].id, c.changed[0].bits[0].change), (0x200, BitChange::Leans));
        assert!(compare(&off, &off).changed.is_empty());
        assert_eq!(compare(&[], &off).only_b.len(), 3);
    }

    #[test]
    fn details_name_the_bytes() {
        let d = details(&drive(|_| false), 0x100).unwrap();
        assert_eq!((d.count, d.lengths.as_slice()), (2000, &[4][..]));
        assert_eq!((d.min_ms, d.mean_ms, d.max_ms), (Some(10.0), Some(10.0), Some(10.0)));
        assert_eq!(d.intervals, vec![(10.0, 1999)]);
        assert_eq!(d.bytes[2].kind, ByteKind::Counter);
        assert_eq!(d.bytes[3].kind, ByteKind::Scrambled);
        assert_eq!(d.bytes[0].kind, ByteKind::Changing);
        assert!(d.bytes[1].series.len() <= SERIES_MAX);
        assert_eq!((d.flips[16], d.on[22]), (1.0, 1.0), "lowest counter bit, and a steady 1");
        assert_eq!(details(&drive(|_| false), 0x300).unwrap().bytes[0].kind, ByteKind::Steady);
        assert!(details(&[], 0x100).is_none());
        assert!(details(&[rec(5, 1, &[])], 1).unwrap().mean_ms.is_none());
        assert!(details(&drive(|_| false), frame_key(0x100, true)).is_none());
    }

    #[test]
    fn smooth_search_finds_the_speed() {
        let recs = drive(|i| i % 50 < 25);
        let q = SmoothSearch { keys: vec![], min_bits: 8, max_bits: 16, step: 8, strictness: 0.5 };
        let found = find_smooth(&recs, &q);
        let f = &found[0];
        assert_eq!((f.id, f.field), (0x100, FieldSpec { start_bit: 7, length: 16, motorola: true, signed: false }), "{found:?}");
        assert!((f.min - 1000.0).abs() < 10.0 && (f.max - 11_000.0).abs() < 10.0);
        assert!(found.iter().all(|s| s.id == 0x100), "no counter, checksum or on/off byte: {found:?}");
        assert!(found.len() == 1, "{found:?}");
        let s = series(&recs, 0x100, f.field);
        assert_eq!(s[0].1, 6000.0);
        assert!(s.len() <= SERIES_MAX && s.windows(2).all(|w| w[0].0 <= w[1].0));
        // A signed little-endian steering angle around zero.
        let steer: Vec<LogRecord> = (0..1000).map(|i| rec(i * 1000, 0x25, &[0xFF, ((i as f64 / 60.0).sin() * 900.0) as i16 as u8, (((i as f64 / 60.0).sin() * 900.0) as i16 >> 8) as u8])).collect();
        let found = find_smooth(&steer, &SmoothSearch { max_bits: 12, min_bits: 12, ..q });
        assert_eq!(found[0].field, FieldSpec { start_bit: 8, length: 12, motorola: false, signed: true });
    }

    #[test]
    fn toggles_match_the_number_of_presses() {
        let recs = drive(|i| i % 400 >= 100 && i % 400 < 150);
        let found = find_toggles(&recs, 5);
        assert_eq!((found[0].id, found[0].bit, found[0].idle, found[0].times, found[0].changes.len(), found[0].score), (0x200, 21, false, 5, 10, 1.0));
        assert!(found.iter().skip(1).all(|t| t.score < 1.0 || t.id == 0x100), "{found:?}");
        assert!(find_toggles(&recs, 0).is_empty());
        assert!(!find_toggles(&recs, 9).iter().any(|t| t.id == 0x200));
    }

    #[test]
    fn activity_counts_every_frame() {
        let recs = drive(|_| false);
        let a = activity(&recs, 100);
        assert_eq!(a.rows.len(), 3);
        assert!(a.rows.iter().all(|r| r.count == 2000 && r.bins.iter().sum::<u32>() == 2000 && r.bins.len() == 100));
        assert_eq!(activity(&[], 10).rows.len(), 0);
        assert_eq!(activity(&recs[..1], 10).rows[0].bins[0], 1);
    }
}
