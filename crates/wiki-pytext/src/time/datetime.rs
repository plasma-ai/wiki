//! Wiki timestamps with optional UTC offsets.

use std::fmt;
use std::fmt::Write as _;
use std::ops::RangeInclusive;
use std::sync::Arc;

use jiff_core::Timestamp;
use jiff_core::civil;
use jiff_core::tz::Offset;

use crate::re::CompileError;
use crate::time;
use crate::time::CYCLE_YEARS;
use crate::time::Format;
use crate::time::SECONDS_PER_DAY;
use crate::time::TimeZone;
use crate::time::format::Directive;
use crate::time::format::Item;
use crate::unicode::DECIMAL_VALUE;

const MICROS_PER_SECOND: i64 = 1_000_000;

/// Stamps have four-digit years and no year zero.
const YEARS: RangeInclusive<i16> = 1..=9999;

/// February 29 is a valid month and day when no year is given. Use a leap
/// year only for the calendar check. Never attach it to the stamp.
const LEAP_YEAR: i16 = 2000;

/// A civil date and time to the second, with an optional UTC offset.
///
/// Compare local clocks with [`Self::naive_micros`] or instants with
/// [`Self::timestamp_micros`].
#[derive(Debug, Clone, Copy)]
pub struct DateTime {
    civil: civil::DateTime,
    offset: Option<UtcOffset>,
}

impl DateTime {
    /// Returns a local date and time without an offset, or `None` for
    /// invalid fields or a year outside 1 to 9999.
    pub fn new(year: i16, month: i8, day: i8, hour: i8, minute: i8, second: i8) -> Option<Self> {
        if !YEARS.contains(&year) {
            return None;
        }
        let civil = civil::DateTime::new(year, month, day, hour, minute, second, 0).ok()?;
        Some(Self {
            civil,
            offset: None,
        })
    }

    /// Converts Unix seconds to local time in the given zone.
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRangeError`] if either the UTC or the local year falls
    /// outside the range 1 to 9999.
    pub fn from_unix_seconds(timestamp: i64, zone: &TimeZone) -> Result<Self, OutOfRangeError> {
        // Jiff reserves room for all offsets at the end of year 9999.
        // Look up the remaining seconds one Gregorian cycle earlier. TZif
        // validation rules out explicit transitions between the two dates.
        let (seconds, years) = if timestamp > Timestamp::MAX.as_second() {
            (timestamp - time::cycle_seconds(), CYCLE_YEARS)
        } else {
            (timestamp, 0)
        };
        let instant = Timestamp::from_second(seconds).map_err(|_error| OutOfRangeError)?;
        let offset = zone.offset_at(instant);
        let local = offset.to_datetime(instant);
        let year = local.date().year() + years;
        let utc_year = Offset::UTC.to_datetime(instant).date().year() + years;
        if !YEARS.contains(&year) || !YEARS.contains(&utc_year) {
            return Err(OutOfRangeError);
        }
        let civil = if years == 0 {
            local
        } else {
            let date = civil::Date::new(year, local.date().month(), local.date().day())
                .expect("a date repeats after a full Gregorian cycle");
            civil::DateTime::from_parts(date, local.time())
        };
        Ok(Self {
            civil,
            offset: Some(UtcOffset::from_seconds(offset.seconds())),
        })
    }

    /// Validates the fields of a stamp. Without a year, returns `Ok(None)`.
    /// With a year, omitted month and day default to January and the first
    /// day of the month. Omitted clock fields default to zero.
    ///
    /// # Errors
    ///
    /// Returns [`StrptimeError::Uncompiled`] if the regex engine rejects the pattern.
    /// A failed match gives [`StrptimeError::Unmatched`] and a partial match
    /// gives [`StrptimeError::Unconverted`]. Inconsistent offset separators
    /// give [`StrptimeError::Colons`]. Invalid offsets and calendar fields give
    /// [`StrptimeError::OffsetOutOfRange`] and [`StrptimeError::OutOfRange`].
    pub fn strptime(text: &str, format: &Format) -> Result<Option<Self>, StrptimeError> {
        // The fixed directives and escaped literals need no lookaround or
        // backreferences, so matching cannot exhaust a backtracking stack.
        let found = format
            .compiled()?
            .match_start(text)
            .ok_or(StrptimeError::Unmatched)?;
        if found.end() != text.len() {
            return Err(StrptimeError::Unconverted);
        }
        let offset = found.name("z").map(UtcOffset::parse).transpose()?;
        let year = found
            .name("Y")
            .map(|digits| i16::try_from(decimal(digits)).expect("the year is four digits"));
        let field = |name, default| {
            found.name(name).map_or(default, |digits| {
                i8::try_from(decimal(digits)).expect("the pattern matches at most two digits")
            })
        };
        let stamp = Self::new(
            year.unwrap_or(LEAP_YEAR),
            field("m", 1),
            field("d", 1),
            field("H", 0),
            field("M", 0),
            field("S", 0),
        )
        .ok_or(StrptimeError::OutOfRange)?;
        Ok(year.map(|_| Self { offset, ..stamp }))
    }

    /// Writes a stamp with a four-digit year and two-digit date and time
    /// fields. A naive datetime leaves both offset directives empty.
    #[must_use]
    pub fn strftime(&self, format: &Format) -> String {
        let mut text = String::new();
        for item in format.items() {
            // Writing into a String cannot fail.
            let _ = match item {
                Item::Literal(literal) => text.write_str(literal),
                Item::Directive(Directive::Year) => write!(text, "{:04}", self.year()),
                Item::Directive(Directive::Month) => write!(text, "{:02}", self.month()),
                Item::Directive(Directive::Day) => write!(text, "{:02}", self.day()),
                Item::Directive(Directive::Hour) => write!(text, "{:02}", self.hour()),
                Item::Directive(Directive::Minute) => write!(text, "{:02}", self.minute()),
                Item::Directive(Directive::Second) => write!(text, "{:02}", self.second()),
                Item::Directive(directive @ (Directive::Offset | Directive::ColonOffset)) => {
                    let Some(offset) = self.offset else {
                        continue;
                    };
                    let separator = if *directive == Directive::ColonOffset {
                        ":"
                    } else {
                        ""
                    };
                    offset.write(&mut text, separator)
                }
            };
        }
        text
    }

    /// Attaches `zone` without changing the date or time of day.
    ///
    /// A skipped or repeated local time takes the offset in force before
    /// the clock changes.
    #[must_use]
    pub fn assume_zone(&self, zone: &TimeZone) -> Self {
        Self {
            civil: self.civil,
            offset: Some(UtcOffset::from_seconds(zone.wall_offset(self.civil))),
        }
    }

    /// Returns microseconds since local midnight on 1970-01-01, ignoring the offset.
    pub fn naive_micros(&self) -> i64 {
        // A civil date can include the last full day of year 9999, beyond
        // the last instant that can be converted to every time zone.
        let days = self.civil.date().to_unix_epoch_day().day();
        let seconds = self.civil.time().to_second().second();
        (i64::from(days) * i64::from(SECONDS_PER_DAY) + i64::from(seconds)) * MICROS_PER_SECOND
    }

    /// Returns Unix microseconds, or `None` for a local time without an offset.
    pub fn timestamp_micros(&self) -> Option<i64> {
        self.offset
            .map(|offset| self.naive_micros() - offset.microseconds())
    }

    /// Returns the year, from 1 to 9999.
    pub fn year(&self) -> i16 {
        self.civil.date().year()
    }

    /// Returns the month, from 1 to 12.
    pub fn month(&self) -> i8 {
        self.civil.date().month()
    }

    /// Number of days in this calendar month.
    pub fn days_in_month(&self) -> i8 {
        self.civil.date().days_in_month()
    }

    /// Returns the day of the month, from 1.
    pub fn day(&self) -> i8 {
        self.civil.date().day()
    }

    /// Returns the hour, from 0 to 23.
    pub fn hour(&self) -> i8 {
        self.civil.time().hour()
    }

    /// Returns the minute, from 0 to 59.
    pub fn minute(&self) -> i8 {
        self.civil.time().minute()
    }

    /// Returns the second, from 0 to 59.
    pub fn second(&self) -> i8 {
        self.civil.time().second()
    }

    /// Returns the offset from UTC, or `None` for a naive datetime.
    pub fn offset(&self) -> Option<UtcOffset> {
        self.offset
    }
}

/// A UTC offset strictly between minus and plus 24 hours.
///
/// `%z` writes a sign, hours and minutes, adding seconds and microseconds
/// as needed, for example `+0530`, `-001730` or `+053000.500000`. `%:z`
/// separates the clock fields with colons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcOffset(i64);

impl UtcOffset {
    fn from_seconds(seconds: i32) -> Self {
        Self(i64::from(seconds) * MICROS_PER_SECOND)
    }

    /// Returns the offset in microseconds, east of UTC.
    pub fn microseconds(self) -> i64 {
        self.0
    }

    /// Parses the matched `%z` group. An offset with seconds uses either
    /// two colons or none.
    fn parse(text: &str) -> Result<Self, StrptimeError> {
        if text == "Z" {
            return Ok(Self(0));
        }
        let (sign, rest) = text.split_at(1);
        let (hours, rest) = two_digits(rest);
        let colon = rest.starts_with(':');
        let (minutes, rest) = two_digits(rest.strip_prefix(':').unwrap_or(rest));
        let mut micros = (hours * 60 + minutes) * 60 * MICROS_PER_SECOND;
        if !rest.is_empty() {
            if rest.starts_with(':') != colon {
                return Err(StrptimeError::Colons);
            }
            let (seconds, rest) = two_digits(rest.strip_prefix(':').unwrap_or(rest));
            micros += seconds * MICROS_PER_SECOND;
            if let Some(fraction) = rest.strip_prefix('.') {
                let mut value = decimal(fraction);
                for _ in fraction.chars().count()..6 {
                    value *= 10;
                }
                micros += value;
            }
        }
        if micros >= i64::from(SECONDS_PER_DAY) * MICROS_PER_SECOND {
            return Err(StrptimeError::OffsetOutOfRange);
        }
        Ok(Self(if sign == "-" { -micros } else { micros }))
    }

    fn write(self, text: &mut String, separator: &str) -> fmt::Result {
        let sign = if self.0 < 0 { '-' } else { '+' };
        let magnitude = self.0.abs();
        let micros = magnitude % MICROS_PER_SECOND;
        let seconds = magnitude / MICROS_PER_SECOND;
        let minutes = seconds / 60;
        let (hours, minutes, seconds) = (minutes / 60, minutes % 60, seconds % 60);
        write!(text, "{sign}{hours:02}{separator}{minutes:02}")?;
        if seconds != 0 || micros != 0 {
            write!(text, "{separator}{seconds:02}")?;
        }
        if micros != 0 {
            write!(text, ".{micros:06}")?;
        }
        Ok(())
    }
}

/// A failure to parse a timestamp using [`DateTime::strptime`].
#[derive(Debug, Clone, thiserror::Error)]
pub enum StrptimeError {
    /// The text does not match the format from its start.
    #[error("the text does not match the format")]
    Unmatched,
    /// Text remains after the matched prefix.
    #[error("text remains after what the format reads")]
    Unconverted,
    /// The offset has only one colon between three clock fields.
    #[error("the offset puts a colon in one place and not the other")]
    Colons,
    /// The date or time falls outside the supported range, for example year
    /// zero, February 30 or a leap second.
    #[error("the date or the time is out of range")]
    OutOfRange,
    /// The offset is a day or more.
    #[error("the offset is a day or more")]
    OffsetOutOfRange,
    /// The format's pattern exceeds the regex engine's limits.
    #[error("the pattern of the format does not compile")]
    Uncompiled(#[source] Arc<CompileError>),
}

/// An instant outside years 1 through 9999.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the instant falls outside the years 1 to 9999")]
pub struct OutOfRangeError;

/// Splits a pair of decimal digits, which may occupy more than two bytes.
fn two_digits(text: &str) -> (i64, &str) {
    let end = text.char_indices().nth(2).map_or(text.len(), |(at, _)| at);
    (decimal(&text[..end]), &text[end..])
}

/// Reads a decimal field in any script, with optional space padding.
fn decimal(digits: &str) -> i64 {
    let digits = digits.strip_prefix(' ').unwrap_or(digits);
    digits.chars().fold(0, |number, digit| {
        let value = DECIMAL_VALUE
            .get(digit)
            .expect("the pattern should match a decimal digit here");
        number * 10 + i64::from(value)
    })
}
