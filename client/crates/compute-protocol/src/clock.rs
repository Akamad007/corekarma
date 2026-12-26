//! Canonical wire clocks. Signed timestamps preserve 0, 3, 6 or 9 fractional
//! digits. JSON uses Z for UTC while query cursors use an explicit +00:00.
use anyhow::{Context, Result, ensure};
use schemars::{
    JsonSchema,
    r#gen::SchemaGenerator,
    schema::{InstanceType, Schema, SchemaObject},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    fmt,
    ops::{Add, AddAssign, Sub, SubAssign},
    str::FromStr,
    time::SystemTime,
};
use time::{
    Date, Duration, OffsetDateTime, Time, UtcOffset, format_description::well_known::Rfc3339,
    macros::format_description,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "postgres", derive(sqlx::Type), sqlx(transparent))]
pub struct UtcInstant(OffsetDateTime);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "postgres", derive(sqlx::Type), sqlx(transparent))]
pub struct CalendarDate(pub(crate) Date);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WallTime(pub(crate) Time);

/// Local display of a policy transition, retaining the offset at that instant.
#[derive(Clone, Copy, Debug)]
pub struct LocalInstant(OffsetDateTime);

impl UtcInstant {
    pub fn now() -> Self {
        Self(OffsetDateTime::now_utc())
    }

    pub fn from_timestamp(seconds: i64, nanos: u32) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp(seconds)
            .ok()?
            .replace_nanosecond(nanos)
            .ok()
            .map(Self)
    }

    pub fn from_timestamp_millis(millis: i64) -> Option<Self> {
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000)
            .ok()
            .map(Self)
    }

    pub fn timestamp(self) -> i64 {
        self.0.unix_timestamp()
    }

    pub fn timestamp_millis(self) -> i64 {
        self.timestamp() * 1_000 + i64::from(self.0.millisecond())
    }

    pub fn truncate_to_micros(self) -> Self {
        Self(
            self.0
                .replace_microsecond(self.0.microsecond())
                .expect("valid microsecond"),
        )
    }

    pub fn to_rfc3339(self) -> String {
        TimestampText(self.0, false).to_string()
    }

    pub(crate) fn at_offset(self, seconds: i32) -> Result<LocalInstant> {
        let offset = UtcOffset::from_whole_seconds(seconds)?;
        self.0
            .checked_to_offset(offset)
            .map(LocalInstant)
            .context("local time out of range")
    }
}

impl From<SystemTime> for UtcInstant {
    fn from(time: SystemTime) -> Self {
        Self(time.into())
    }
}

impl Add<Duration> for UtcInstant {
    type Output = Self;
    fn add(self, rhs: Duration) -> Self {
        Self(self.0 + rhs)
    }
}

impl Sub<Duration> for UtcInstant {
    type Output = Self;
    fn sub(self, rhs: Duration) -> Self {
        Self(self.0 - rhs)
    }
}

impl AddAssign<Duration> for UtcInstant {
    fn add_assign(&mut self, rhs: Duration) {
        self.0 += rhs;
    }
}

impl SubAssign<Duration> for UtcInstant {
    fn sub_assign(&mut self, rhs: Duration) {
        self.0 -= rhs;
    }
}

impl Sub for UtcInstant {
    type Output = Duration;
    fn sub(self, rhs: Self) -> Duration {
        self.0 - rhs.0
    }
}

// The time parser accepts and truncates digits beyond nanoseconds.
// Only count the fraction, never digits in a following UTC offset.
fn check_precision(raw: &str) -> Result<()> {
    const MAX_FRACTION_DIGITS: usize = 9;
    if let Some((_, suffix)) = raw.split_once('.') {
        let digits = suffix.bytes().take_while(u8::is_ascii_digit).count();
        ensure!(
            (1..=MAX_FRACTION_DIGITS).contains(&digits),
            "invalid fractional seconds"
        );
    }
    Ok(())
}

impl FromStr for UtcInstant {
    type Err = anyhow::Error;
    fn from_str(raw: &str) -> Result<Self> {
        check_precision(raw)?;
        // Reject leap seconds instead of clamping them to the previous second.
        ensure!(
            matches!(raw.as_bytes().get(10), Some(b'T' | b't')) && raw.get(17..19) != Some("60"),
            "expected RFC 3339 timestamp without a leap second"
        );
        let utc = OffsetDateTime::parse(raw, &Rfc3339)?
            .checked_to_offset(UtcOffset::UTC)
            .context("UTC timestamp out of range")?;
        ensure!((0..=9999).contains(&utc.year()), "UTC year out of range");
        Ok(Self(utc))
    }
}

impl CalendarDate {
    pub fn previous_day(self) -> Option<Self> {
        self.0.previous_day().map(Self)
    }
    pub fn next_day(self) -> Option<Self> {
        self.0.next_day().map(Self)
    }
}

impl FromStr for CalendarDate {
    type Err = time::error::Parse;
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Date::parse(raw, format_description!("[year]-[month]-[day]")).map(Self)
    }
}

impl fmt::Display for CalendarDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for WallTime {
    type Err = anyhow::Error;
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        check_precision(raw)?;
        Ok(Self(Time::parse(
            raw,
            format_description!("[hour]:[minute]:[second][optional [.[subsecond]]]"),
        )?))
    }
}

impl WallTime {
    pub(crate) fn seconds_since_midnight(self) -> u32 {
        u32::from(self.0.hour()) * 3600
            + u32::from(self.0.minute()) * 60
            + u32::from(self.0.second())
    }
}

impl fmt::Display for WallTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (h, m, s, nanos) = self.0.as_hms_nano();
        write!(f, "{h:02}:{m:02}:{s:02}")?;
        if nanos == 0 {
            Ok(())
        } else if nanos.is_multiple_of(1_000_000) {
            write!(f, ".{:03}", self.0.millisecond())
        } else if nanos.is_multiple_of(1_000) {
            write!(f, ".{:06}", self.0.microsecond())
        } else {
            write!(f, ".{nanos:09}")
        }
    }
}

impl LocalInstant {
    pub fn to_utc(self) -> UtcInstant {
        UtcInstant(self.0.to_offset(UtcOffset::UTC))
    }
    pub fn to_rfc3339(self) -> String {
        TimestampText(self.0, false).to_string()
    }
    pub(crate) fn date(self) -> CalendarDate {
        CalendarDate(self.0.date())
    }
}

struct TimestampText(OffsetDateTime, bool);

impl fmt::Display for TimestampText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = self.0;
        write!(f, "{}T{}", t.date(), WallTime(t.time()))?;
        if self.1 && t.offset().is_utc() {
            return f.write_str("Z");
        }
        let minutes = t.offset().whole_minutes();
        let sign = if minutes < 0 { '-' } else { '+' };
        write!(
            f,
            "{sign}{:02}:{:02}",
            minutes.abs() / 60,
            minutes.abs() % 60
        )
    }
}

impl fmt::Display for UtcInstant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        TimestampText(self.0, true).fmt(f)
    }
}

impl fmt::Display for LocalInstant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        TimestampText(self.0, true).fmt(f)
    }
}

impl Serialize for LocalInstant {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

// Inline formatted strings keep generated job schemas and URL parameters stable.
macro_rules! wire_string {
    ($ty:ident,$format:literal) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                String::deserialize(d)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
        impl JsonSchema for $ty {
            fn schema_name() -> String {
                stringify!($ty).into()
            }
            fn is_referenceable() -> bool {
                false
            }
            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                SchemaObject {
                    instance_type: Some(InstanceType::String.into()),
                    format: Some($format.into()),
                    ..Default::default()
                }
                .into()
            }
        }
    };
}
wire_string!(UtcInstant, "date-time");
wire_string!(CalendarDate, "date");
wire_string!(WallTime, "partial-date-time");
