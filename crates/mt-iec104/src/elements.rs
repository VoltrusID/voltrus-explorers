//! Information elements of IEC 60870-5-101/104 (defined in IEC 60870-5-4 and the companion
//! standards): quality descriptors, the CP56Time2a time tag, command and interrogation
//! qualifiers, and normalised values.

use serde::{Deserialize, Serialize};

/// Quality descriptor bits shared by SIQ, DIQ, QDS and QDP (bit 8 = 0x80).
pub mod quality {
    /// IV: invalid.
    pub const IV: u8 = 0x80;
    /// NT: not topical (the value was not updated successfully during a specified time).
    pub const NT: u8 = 0x40;
    /// SB: substituted (by an operator or an automatic source).
    pub const SB: u8 = 0x20;
    /// BL: blocked for transmission.
    pub const BL: u8 = 0x10;
    /// EI: elapsed time invalid (QDP of protection events only).
    pub const EI: u8 = 0x08;
    /// OV: overflow (QDS of measured values only).
    pub const OV: u8 = 0x01;
}

/// Names of the quality bits set in `q`, as engineers write them. `with_ov` and `with_ei` say
/// whether bit 1 means OV (QDS) and bit 4 means EI (QDP); in SIQ and DIQ those bits are the value
/// or reserved.
pub fn quality_names(q: u8, with_ov: bool, with_ei: bool) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (bit, name) in [
        (quality::IV, "IV"),
        (quality::NT, "NT"),
        (quality::SB, "SB"),
        (quality::BL, "BL"),
    ] {
        if q & bit != 0 {
            out.push(name);
        }
    }
    if with_ei && q & quality::EI != 0 {
        out.push("EI");
    }
    if with_ov && q & quality::OV != 0 {
        out.push("OV");
    }
    out
}

/// Double point information (DPI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Dpi {
    /// 0: indeterminate or intermediate state (for example a breaker travelling).
    Intermediate,
    /// 1: determined state OFF (open).
    Off,
    /// 2: determined state ON (closed).
    On,
    /// 3: indeterminate state (faulty).
    Indeterminate,
}

impl Dpi {
    pub fn from_bits(bits: u8) -> Self {
        match bits & 0x03 {
            0 => Self::Intermediate,
            1 => Self::Off,
            2 => Self::On,
            _ => Self::Indeterminate,
        }
    }

    pub fn bits(self) -> u8 {
        match self {
            Self::Intermediate => 0,
            Self::Off => 1,
            Self::On => 2,
            Self::Indeterminate => 3,
        }
    }
}

/// Command qualifier of single, double and regulating step commands (SCO, DCO, RCO): the state
/// bits (bit 1 for SCO, bits 1-2 for DCO and RCO), QU in bits 3-7 and S/E in bit 8.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandQualifier {
    /// SCS (0/1) for a single command; DCS (1 = OFF, 2 = ON) for a double command; RCS (1 = next
    /// step lower, 2 = next step higher) for a regulating step command.
    pub state: u8,
    /// QU: 0 no additional definition, 1 short pulse, 2 long pulse, 3 persistent output.
    pub qu: u8,
    /// S/E: true = select, false = execute.
    pub select: bool,
}

impl CommandQualifier {
    pub fn from_byte(b: u8, state_bits: u8) -> Self {
        Self {
            state: b & state_bits,
            qu: (b >> 2) & 0x1F,
            select: b & 0x80 != 0,
        }
    }

    pub fn to_byte(self, state_bits: u8) -> u8 {
        (self.state & state_bits) | ((self.qu & 0x1F) << 2) | if self.select { 0x80 } else { 0 }
    }
}

/// Qualifier of set point commands (QOS): QL in bits 1-7, S/E in bit 8.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetpointQualifier {
    pub ql: u8,
    pub select: bool,
}

impl SetpointQualifier {
    pub fn from_byte(b: u8) -> Self {
        Self {
            ql: b & 0x7F,
            select: b & 0x80 != 0,
        }
    }

    pub fn to_byte(self) -> u8 {
        (self.ql & 0x7F) | if self.select { 0x80 } else { 0 }
    }
}

/// Qualifier of interrogation (QOI): 20 = station interrogation (global), 21-36 = group 1-16.
pub mod qoi {
    pub const STATION: u8 = 20;
    /// QOI of interrogation group `n` (1-16).
    pub const fn group(n: u8) -> u8 {
        20 + n
    }
}

/// Qualifier of counter interrogation (QCC): RQT in bits 1-6 (1-4 group, 5 general), FRZ in
/// bits 7-8 (0 read, 1 freeze without reset, 2 freeze with reset, 3 reset).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterQualifier {
    pub rqt: u8,
    pub frz: u8,
}

impl CounterQualifier {
    pub const GENERAL: u8 = 5;

    pub fn from_byte(b: u8) -> Self {
        Self {
            rqt: b & 0x3F,
            frz: b >> 6,
        }
    }

    pub fn to_byte(self) -> u8 {
        (self.rqt & 0x3F) | (self.frz << 6)
    }
}

/// Binary counter reading (BCR): a signed 32-bit count, a 5-bit sequence number and the CY
/// (carry), CA (counter adjusted) and IV (invalid) bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterReading {
    pub value: i32,
    pub sequence: u8,
    pub carry: bool,
    pub adjusted: bool,
    pub invalid: bool,
}

impl CounterReading {
    pub fn decode(b: &[u8]) -> Self {
        let value = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let s = b[4];
        Self {
            value,
            sequence: s & 0x1F,
            carry: s & 0x20 != 0,
            adjusted: s & 0x40 != 0,
            invalid: s & 0x80 != 0,
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.value.to_le_bytes());
        out.push(
            (self.sequence & 0x1F)
                | if self.carry { 0x20 } else { 0 }
                | if self.adjusted { 0x40 } else { 0 }
                | if self.invalid { 0x80 } else { 0 },
        );
    }
}

/// A normalised value (NVA, -1 to 1 - 2^-15) as the 16-bit integer it is sent as.
pub fn normalized_to_f64(raw: i16) -> f64 {
    f64::from(raw) / 32768.0
}

/// The 16-bit integer for a normalised value, saturating at the ends of the range.
pub fn f64_to_normalized(v: f64) -> i16 {
    (v * 32768.0)
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

/// Seven-octet binary time (CP56Time2a). Calendar fields as sent; [`Self::to_unix_ms`] and
/// [`Self::from_unix_ms`] convert, reading the fields in a fixed offset from UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cp56Time2a {
    /// Milliseconds within the minute, 0-59999.
    pub ms: u16,
    pub minute: u8,
    /// IV: the time is invalid.
    pub invalid: bool,
    pub hour: u8,
    /// SU: summer time.
    pub summer: bool,
    /// Day of month 1-31.
    pub day: u8,
    /// Day of week 1-7 (Monday = 1), 0 when not used.
    pub weekday: u8,
    /// Month 1-12.
    pub month: u8,
    /// Year 0-99 (2000-2099 here).
    pub year: u8,
}

impl Cp56Time2a {
    pub const LEN: usize = 7;

    pub fn decode(b: &[u8]) -> Self {
        Self {
            ms: u16::from_le_bytes([b[0], b[1]]),
            minute: b[2] & 0x3F,
            invalid: b[2] & 0x80 != 0,
            hour: b[3] & 0x1F,
            summer: b[3] & 0x80 != 0,
            day: b[4] & 0x1F,
            weekday: b[4] >> 5,
            month: b[5] & 0x0F,
            year: b[6] & 0x7F,
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.ms.to_le_bytes());
        out.push((self.minute & 0x3F) | if self.invalid { 0x80 } else { 0 });
        out.push((self.hour & 0x1F) | if self.summer { 0x80 } else { 0 });
        out.push((self.day & 0x1F) | ((self.weekday & 0x07) << 5));
        out.push(self.month & 0x0F);
        out.push(self.year & 0x7F);
    }

    /// The time `unix_ms` (ms since 1970-01-01 UTC) as it reads in a zone `offset_minutes` from
    /// UTC. Years outside 2000-2099 are not representable; they wrap modulo 100.
    pub fn from_unix_ms(unix_ms: i64, offset_minutes: i32) -> Self {
        let local = unix_ms + i64::from(offset_minutes) * 60_000;
        let days = local.div_euclid(86_400_000);
        let ms_of_day = local.rem_euclid(86_400_000);
        let (year, month, day) = civil_from_days(days);
        // 1970-01-01 was a Thursday (ISO weekday 4).
        let weekday = ((days + 3).rem_euclid(7) + 1) as u8;
        let minute_of_day = ms_of_day / 60_000;
        Self {
            ms: (ms_of_day % 60_000) as u16,
            minute: (minute_of_day % 60) as u8,
            invalid: false,
            hour: (minute_of_day / 60) as u8,
            summer: false,
            day,
            weekday,
            month,
            year: year.rem_euclid(100) as u8,
        }
    }

    /// Milliseconds since 1970-01-01 UTC, reading the fields as local time `offset_minutes` from
    /// UTC; `None` when a field is out of range. The IV and SU bits are not applied: callers
    /// decide what an invalid time means, and SU only labels the offset the station used.
    pub fn to_unix_ms(&self, offset_minutes: i32) -> Option<i64> {
        if self.ms > 59_999 || self.minute > 59 || self.hour > 23 || !(1..=12).contains(&self.month)
        {
            return None;
        }
        let year = 2000 + i64::from(self.year);
        if self.day == 0 || self.day > days_in_month(year, self.month) {
            return None;
        }
        let days = days_from_civil(year, self.month, self.day);
        let local = days * 86_400_000
            + i64::from(self.hour) * 3_600_000
            + i64::from(self.minute) * 60_000
            + i64::from(self.ms);
        Some(local - i64::from(offset_minutes) * 60_000)
    }
}

impl std::fmt::Display for Cp56Time2a {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "20{:02}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}{}{}",
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.ms / 1000,
            self.ms % 1000,
            if self.summer { " SU" } else { "" },
            if self.invalid { " IV" } else { "" }
        )
    }
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: u8) -> u8 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(y) => 29,
        _ => 28,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(y: i64, m: u8, d: u8) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cp56_round_trips_through_unix_time() {
        // 2026-12-07 10:15:30.250 UTC, a Monday.
        let unix = 1_796_638_530_250;
        let t = Cp56Time2a::from_unix_ms(unix, 0);
        assert_eq!(
            (t.year, t.month, t.day, t.hour, t.minute, t.ms, t.weekday),
            (26, 12, 7, 10, 15, 30_250, 1)
        );
        assert_eq!(t.to_unix_ms(0), Some(unix));
        let mut bytes = Vec::new();
        t.encode(&mut bytes);
        assert_eq!(bytes.len(), Cp56Time2a::LEN);
        assert_eq!(Cp56Time2a::decode(&bytes), t);
        // The same instant read in UTC+7 (WIB) is 17:15 local.
        let wib = Cp56Time2a::from_unix_ms(unix, 7 * 60);
        assert_eq!(wib.hour, 17);
        assert_eq!(wib.to_unix_ms(7 * 60), Some(unix));
    }

    #[test]
    fn cp56_flags_and_bad_fields() {
        let b = [0x10, 0x27, 0x85, 0x8C, 0x27, 0x02, 0x1A];
        let t = Cp56Time2a::decode(&b);
        assert_eq!(
            (
                t.ms, t.minute, t.invalid, t.hour, t.summer, t.day, t.weekday, t.month, t.year
            ),
            (10_000, 5, true, 12, true, 7, 1, 2, 26)
        );
        assert_eq!(t.to_string(), "2026-02-07 12:05:10.000 SU IV");
        assert_eq!(
            Cp56Time2a { day: 30, ..t }.to_unix_ms(0),
            None,
            "30 February"
        );
        assert_eq!(Cp56Time2a { ms: 60_000, ..t }.to_unix_ms(0), None);
        assert!(
            Cp56Time2a {
                year: 28,
                month: 2,
                day: 29,
                ..t
            }
            .to_unix_ms(0)
            .is_some(),
            "2028 is a leap year"
        );
    }

    #[test]
    fn qualifiers_pack_their_bits() {
        let dco = CommandQualifier {
            state: 2,
            qu: 1,
            select: true,
        };
        assert_eq!(dco.to_byte(0x03), 0x86);
        assert_eq!(CommandQualifier::from_byte(0x86, 0x03), dco);
        let sco = CommandQualifier {
            state: 1,
            qu: 0,
            select: false,
        };
        assert_eq!(sco.to_byte(0x01), 0x01);
        assert_eq!(CounterQualifier { rqt: 5, frz: 1 }.to_byte(), 0x45);
        assert_eq!(
            CounterQualifier::from_byte(0x45),
            CounterQualifier { rqt: 5, frz: 1 }
        );
        assert_eq!(
            SetpointQualifier::from_byte(0x80),
            SetpointQualifier {
                ql: 0,
                select: true
            }
        );
        assert_eq!(qoi::group(1), 21);
    }

    #[test]
    fn counter_reading_and_normalized_values() {
        let bcr = CounterReading {
            value: -5,
            sequence: 31,
            carry: true,
            adjusted: false,
            invalid: true,
        };
        let mut out = Vec::new();
        bcr.encode(&mut out);
        assert_eq!(out, [0xFB, 0xFF, 0xFF, 0xFF, 0xBF]);
        assert_eq!(CounterReading::decode(&out), bcr);
        assert_eq!(normalized_to_f64(-32768), -1.0);
        assert_eq!(f64_to_normalized(0.5), 16384);
        assert_eq!(f64_to_normalized(2.0), i16::MAX);
    }

    #[test]
    fn quality_names_depend_on_the_descriptor() {
        assert_eq!(quality_names(0x81, true, false), ["IV", "OV"]);
        assert_eq!(
            quality_names(0x81, false, false),
            ["IV"],
            "bit 1 of an SIQ is the value"
        );
        assert_eq!(quality_names(0x28, false, true), ["SB", "EI"]);
        assert!(quality_names(0, true, true).is_empty());
    }
}
