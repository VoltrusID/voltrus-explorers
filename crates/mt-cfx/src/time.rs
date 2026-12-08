//! CFX times and durations as the SDK writes them: ISO 8601 date-times with an offset
//! (`2026-12-08T11:25:18.400123+07:00`) and .NET `TimeSpan`s in their constant format (`00:00:04.5000000`,
//! `1.02:03:04` with days).

use std::fmt;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// A CFX date-time. Serialized with microseconds and the offset it was made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub DateTime<FixedOffset>);

impl Timestamp {
    /// Now, in this computer's offset (as the SDK's `DateTime.Now`).
    pub fn now() -> Self {
        Self(Local::now().fixed_offset())
    }

    pub fn from_millis(ms: i64) -> Self {
        let utc = Utc.timestamp_millis_opt(ms).single().unwrap_or_default();
        Self(utc.fixed_offset())
    }

    /// `ms` since the epoch in this computer's offset, as an endpoint stamps its messages.
    pub fn local_from_millis(ms: i64) -> Self {
        let local = Local.timestamp_millis_opt(ms).single().unwrap_or_default();
        Self(local.fixed_offset())
    }

    pub fn millis(&self) -> i64 {
        self.0.timestamp_millis()
    }

    /// Parse an ISO 8601 date-time. A time without an offset is read as UTC; `naive` tells the caller so.
    pub fn parse(text: &str) -> Option<(Self, bool)> {
        let text = text.trim();
        if let Ok(time) = DateTime::parse_from_rfc3339(text) {
            return Some((Self(time), false));
        }
        for format in [
            "%Y-%m-%dT%H:%M:%S%.f",
            "%Y-%m-%dT%H:%M:%S",
            "%Y-%m-%d %H:%M:%S%.f",
        ] {
            if let Ok(naive) = NaiveDateTime::parse_from_str(text, format) {
                return Some((Self(naive.and_utc().fixed_offset()), true));
            }
        }
        None
    }

    pub fn to_iso(&self) -> String {
        self.0.to_rfc3339_opts(SecondsFormat::Micros, false)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_iso())
    }
}

impl Serialize for Timestamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_iso())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .map(|(time, _)| time)
            .ok_or_else(|| de::Error::custom(format!("“{text}” is not an ISO 8601 date-time")))
    }
}

/// A .NET `TimeSpan`, `[-][d.]hh:mm:ss[.fffffff]`. CFX durations are never negative; a negative one reads as zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeSpan(pub Duration);

impl TimeSpan {
    pub fn from_millis(ms: u64) -> Self {
        Self(Duration::from_millis(ms))
    }

    pub fn from_secs_f64(secs: f64) -> Self {
        Self(Duration::from_secs_f64(secs.max(0.0)))
    }

    pub fn as_secs_f64(&self) -> f64 {
        self.0.as_secs_f64()
    }

    /// Parse the forms `TimeSpan.Parse` takes that CFX uses: `hh:mm:ss`, `d.hh:mm:ss`, `d:hh:mm:ss` and a fraction
    /// of up to seven digits.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (negative, text) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (main, fraction) = match text.rsplit_once('.') {
            // `d.hh:mm:ss` has its dot before the first colon: that one is the day separator.
            Some((head, tail)) if !tail.contains(':') => (head, Some(tail)),
            _ => (text, None),
        };
        let (days, clock) = match main.split_once('.') {
            Some((days, clock)) => (days.parse::<u64>().ok()?, clock),
            None => (0, main),
        };
        let parts: Vec<&str> = clock.split(':').collect();
        let numbers: Option<Vec<u64>> = parts.iter().map(|part| part.parse::<u64>().ok()).collect();
        let numbers = numbers?;
        let (days, hours, minutes, seconds) = match numbers.as_slice() {
            [h, m, s] => (days, *h, *m, *s),
            [d, h, m, s] if days == 0 => (*d, *h, *m, *s),
            [h, m] => (days, *h, *m, 0),
            _ => return None,
        };
        if hours > 23 || minutes > 59 || seconds > 59 {
            return None;
        }
        let nanos = match fraction {
            Some(digits)
                if !digits.is_empty()
                    && digits.len() <= 7
                    && digits.bytes().all(|b| b.is_ascii_digit()) =>
            {
                let padded = format!("{digits:0<9}");
                padded.parse::<u32>().ok()?
            }
            Some(_) => return None,
            None => 0,
        };
        let secs = ((days * 24 + hours) * 60 + minutes) * 60 + seconds;
        if negative {
            return Some(Self::default());
        }
        Some(Self(Duration::new(secs, nanos)))
    }

    /// The constant ("c") format, as the SDK writes it.
    pub fn to_dotnet(&self) -> String {
        let total = self.0.as_secs();
        let ticks = self.0.subsec_nanos() / 100;
        let days = total / 86_400;
        let hours = (total / 3600) % 24;
        let minutes = (total / 60) % 60;
        let seconds = total % 60;
        let mut out = String::new();
        if days > 0 {
            out.push_str(&format!("{days}."));
        }
        out.push_str(&format!("{hours:02}:{minutes:02}:{seconds:02}"));
        if ticks > 0 {
            out.push_str(&format!(".{ticks:07}"));
        }
        out
    }
}

impl fmt::Display for TimeSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_dotnet())
    }
}

impl Serialize for TimeSpan {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_dotnet())
    }
}

impl<'de> Deserialize<'de> for TimeSpan {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| {
            de::Error::custom(format!("“{text}” is not a duration (hh:mm:ss.fffffff)"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timespans_round_trip_in_the_dotnet_format() {
        for (text, ms) in [
            ("00:00:00.4020000", 402),
            ("00:00:04.5000000", 4500),
            ("01:00:00", 3_600_000),
            ("1.02:03:04", 93_784_000),
        ] {
            let span = TimeSpan::parse(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(span.0.as_millis(), ms, "{text}");
            assert_eq!(TimeSpan::parse(&span.to_dotnet()), Some(span));
        }
        assert_eq!(TimeSpan::from_millis(402).to_dotnet(), "00:00:00.4020000");
        assert_eq!(TimeSpan::from_millis(93_784_000).to_dotnet(), "1.02:03:04");
        for bad in ["", "4.5", "00:61:00", "PT4S", "00:00:00.12345678", "a:b:c"] {
            assert_eq!(TimeSpan::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn timestamps_keep_their_offset_and_flag_a_missing_one() {
        let (time, naive) = Timestamp::parse("2026-12-08T11:25:18.4001234+07:00").expect("parses");
        assert!(!naive);
        assert_eq!(time.to_iso(), "2026-12-08T11:25:18.400123+07:00");
        let (utc, naive) = Timestamp::parse("2026-12-08T04:25:18.400").expect("parses");
        assert!(naive);
        assert_eq!(utc.millis(), time.millis());
        assert!(Timestamp::parse("yesterday").is_none());
    }
}
