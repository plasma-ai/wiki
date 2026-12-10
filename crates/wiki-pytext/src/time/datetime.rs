//! Python's `datetime` as v1 holds a timestamp: written in a format with
//! `strftime`, and read from one with `strptime`.

use std::fmt;
use std::ops::RangeInclusive;
use std::sync::Arc;

use jiff::Timestamp;
use jiff::civil;
use jiff::tz::AmbiguousOffset;
use jiff::tz::Offset;

use crate::re::CompileError;
use crate::time::format::Directive;
use crate::time::format::Format;
use crate::time::format::Item;
use crate::time::zone::TzInfo;
use crate::unicode::DECIMAL_VALUE;

/// Microseconds in a second.
const MICROSECONDS: i64 = 1_000_000;

/// Microseconds in a day, which no offset from UTC reaches.
const DAY: i64 = 86_400 * MICROSECONDS;

/// The years Python's `datetime` holds.
const YEARS: RangeInclusive<i16> = 1..=9999;

/// The years after which the Gregorian calendar repeats, its days of the
/// week among them.
const CYCLE_YEARS: i16 = 400;

/// The seconds of those years.
pub(super) const CYCLE: i64 = 146_097 * 86_400;

/// Python's `datetime` as v1 holds a timestamp: a date and a time of day to
/// the second, and the offset from UTC of an aware one.
///
/// It has no equality: Python compares two aware datetimes by the instant
/// each stands for and two naive ones by their fields, and a comparison of
/// the fields alone answers otherwise for two aware ones.
#[derive(Debug, Clone, Copy)]
pub struct DateTime {
    /// The date and the time of day, in a year Python holds.
    civil: civil::DateTime,
    /// The offset from UTC, or `None` for a naive datetime.
    offset: Option<UtcOffset>,
}

impl DateTime {
    /// Returns the instant `timestamp`, in seconds since the epoch, as a
    /// datetime in the zone `tz`, as `datetime.fromtimestamp(timestamp, tz)`
    /// returns it.
    ///
    /// # Errors
    ///
    /// Returns [`OutOfRangeError`] where the instant falls outside the years
    /// 1 to 9999 in UTC or in the zone, which Python's `datetime` does not
    /// hold.
    pub fn fromtimestamp(timestamp: i64, tz: &TzInfo) -> Result<Self, OutOfRangeError> {
        // NOTE: jiff's instants end about a day before the last second of
        // 9999, so that every offset leaves a date it holds. An instant past
        // that end is read 400 years before, when the calendar and a zone's
        // rule repeat: the engine refuses a zone file with a transition after
        // that earlier instant, so the offset comes from the zone's rule or
        // its last type at both.
        let (shifted, years) = if timestamp > Timestamp::MAX.as_second() {
            (timestamp - CYCLE, CYCLE_YEARS)
        } else {
            (timestamp, 0)
        };
        let instant = Timestamp::from_second(shifted)
            .ok()
            .ok_or(OutOfRangeError)?;
        let offset = tz.zone().to_offset(instant);
        let later = |civil: civil::DateTime| civil.with().year(civil.year() + years).build().ok();
        let civil = later(offset.to_datetime(instant)).ok_or(OutOfRangeError)?;
        let utc = later(Offset::UTC.to_datetime(instant)).ok_or(OutOfRangeError)?;
        if !(YEARS.contains(&utc.year()) && YEARS.contains(&civil.year())) {
            return Err(OutOfRangeError);
        }
        Ok(Self {
            civil,
            offset: Some(UtcOffset(i64::from(offset.seconds()) * MICROSECONDS)),
        })
    }

    /// Reads the datetime that `text` states in `format`, as
    /// `datetime.strptime(text, format)` reads it.
    ///
    /// The text must match, whole, the pattern `_strptime` builds from the
    /// format ([`Format::pattern`]), which reads a letter without regard to
    /// its case and a number in the decimal digits of any script. A value
    /// the format does not state is Python's default: the year 1900,
    /// January, the first day, midnight, and no offset.
    ///
    /// # Errors
    ///
    /// Returns a [`StrptimeError`] wherever Python raises: for a format that
    /// names a directive twice, a text the format does not read whole, an
    /// offset whose colons do not agree, and a date, a time or an offset that
    /// Python's `datetime` does not hold. It also returns
    /// [`StrptimeError::Uncompiled`] for a format whose pattern the regex
    /// gateway does not compile, which Python reads by.
    pub fn strptime(text: &str, format: &Format) -> Result<Self, StrptimeError> {
        if let Some(directive) = format.repeated() {
            return Err(StrptimeError::Repeated(directive));
        }
        // NOTE: Nothing in the pattern looks around, so it runs on the
        // automaton, and a search of it never runs out of the backtracking
        // engine's stack.
        let found = format
            .compiled()
            .map_err(StrptimeError::Uncompiled)?
            .match_start(text)
            .ok_or(StrptimeError::Unmatched)?;
        if found.end() != text.len() {
            return Err(StrptimeError::Unconverted);
        }
        let field = |name, default| {
            found
                .name(name)
                .map_or(default, |digits| small(int(digits)))
        };
        let offset = found.name("z").map(offset).transpose()?;
        let year = found.name("Y").map_or(1900, int);
        let date = i16::try_from(year)
            .ok()
            .filter(|year| YEARS.contains(year))
            .and_then(|year| civil::Date::new(year, field("m", 1), field("d", 1)).ok())
            .ok_or(StrptimeError::OutOfRange)?;
        let time = civil::Time::new(field("H", 0), field("M", 0), field("S", 0), 0)
            .ok()
            .ok_or(StrptimeError::OutOfRange)?;
        Ok(Self {
            civil: date.to_datetime(time),
            offset,
        })
    }

    /// Writes the datetime in `format`, as `datetime.strftime(format)` does:
    /// the year in four digits and each other number in two, and the offset
    /// as [`UtcOffset`] writes it, or nothing for a naive datetime.
    ///
    /// # Errors
    ///
    /// Returns [`StrftimeError`] where the format names `%z` and the offset
    /// is a day or more, which Python's `utcoffset()` rejects. Only a zone
    /// gives such an offset; a stamp `strptime` reads holds none.
    pub fn strftime(&self, format: &Format) -> Result<String, StrftimeError> {
        let mut text = String::new();
        for item in format.items() {
            match item {
                Item::Literal(literal) => text.push_str(literal),
                Item::Directive(Directive::Year) => {
                    text.push_str(&format!("{:04}", self.civil.year()));
                }
                Item::Directive(Directive::Month) => {
                    text.push_str(&format!("{:02}", self.civil.month()));
                }
                Item::Directive(Directive::Day) => {
                    text.push_str(&format!("{:02}", self.civil.day()));
                }
                Item::Directive(Directive::Hour) => {
                    text.push_str(&format!("{:02}", self.civil.hour()));
                }
                Item::Directive(Directive::Minute) => {
                    text.push_str(&format!("{:02}", self.civil.minute()));
                }
                Item::Directive(Directive::Second) => {
                    text.push_str(&format!("{:02}", self.civil.second()));
                }
                Item::Directive(directive @ (Directive::Offset | Directive::ColonOffset)) => {
                    if let Some(offset) = self.offset {
                        if offset.0.abs() >= DAY {
                            return Err(StrftimeError);
                        }
                        let separator = if *directive == Directive::ColonOffset {
                            ":"
                        } else {
                            ""
                        };
                        text.push_str(&offset.written(separator));
                    }
                }
                Item::Directive(Directive::Percent) => text.push('%'),
            }
        }
        Ok(text)
    }

    /// Returns the datetime in the zone `tz`, its date and time of day as
    /// they are, as `replace(tzinfo=tz)` gives it with its `fold` left at
    /// 0: a time a change of the clock skips or repeats takes the offset in
    /// force before the change, and a time one change skips and the next
    /// repeats the offset `zoneinfo`'s table of the transitions gives it.
    #[must_use]
    pub fn replace_tzinfo(&self, tz: &TzInfo) -> Self {
        // NOTE: `zoneinfo` reads a local time to the second, its
        // microseconds left out.
        let local = self.naive_micros().div_euclid(MICROSECONDS);
        let seconds = tz.wall_offset(local).unwrap_or_else(|| {
            match tz.zone().to_ambiguous_timestamp(self.civil).offset() {
                AmbiguousOffset::Unambiguous { offset }
                | AmbiguousOffset::Gap { before: offset, .. }
                | AmbiguousOffset::Fold { before: offset, .. } => offset.seconds(),
            }
        });
        Self {
            civil: self.civil,
            offset: Some(UtcOffset(i64::from(seconds) * MICROSECONDS)),
        }
    }

    /// Returns the date and the time of day in microseconds since midnight
    /// of 1970-01-01 on the datetime's own clock, offset aside: what Python
    /// compares of two datetimes that share a `tzinfo`, or are both naive.
    pub fn naive_micros(&self) -> i64 {
        let epoch = civil::date(1970, 1, 1).at(0, 0, 0, 0);
        let micros = self.civil.duration_since(epoch).as_micros();
        i64::try_from(micros).expect("the years 1 to 9999 should hold in 64 bits of microseconds")
    }

    /// Returns the instant an aware datetime stands for, in microseconds
    /// since the epoch, or `None` for a naive one: what Python compares of
    /// two aware datetimes whose `tzinfo` differ.
    pub fn timestamp_micros(&self) -> Option<i64> {
        self.offset
            .map(|offset| self.naive_micros() - offset.microseconds())
    }

    /// Returns the year, from 1 to 9999.
    pub fn year(&self) -> i16 {
        self.civil.year()
    }

    /// Returns the month, from 1 to 12.
    pub fn month(&self) -> i8 {
        self.civil.month()
    }

    /// Returns the day of the month, from 1.
    pub fn day(&self) -> i8 {
        self.civil.day()
    }

    /// Returns the hour, from 0 to 23.
    pub fn hour(&self) -> i8 {
        self.civil.hour()
    }

    /// Returns the minute, from 0 to 59.
    pub fn minute(&self) -> i8 {
        self.civil.minute()
    }

    /// Returns the second, from 0 to 59.
    pub fn second(&self) -> i8 {
        self.civil.second()
    }

    /// Returns the offset from UTC, or `None` for a naive datetime.
    pub fn offset(&self) -> Option<UtcOffset> {
        self.offset
    }
}

/// The offset from UTC of an aware datetime, the `timedelta` its
/// `utcoffset()` returns, to the microsecond: less than a day either way for
/// a stamp `strptime` reads, and less than 26 hours for an offset a zone
/// gives, which `utcoffset()` rejects from a day on.
///
/// It is written as `%z` writes it: a sign, the hours and the minutes, then
/// the seconds where the offset holds seconds or microseconds, then a dot
/// and the microseconds where it holds them, as `+0530`, `-001730` or
/// `+053000.500000`; `%:z` puts a colon between the hours, the minutes and
/// the seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcOffset(i64);

impl UtcOffset {
    /// Returns the offset in microseconds, east of UTC.
    pub fn microseconds(self) -> i64 {
        self.0
    }

    /// Returns the offset as `%z` writes it, with `separator` between the
    /// hours, the minutes and the seconds: none for `%z`, a colon for `%:z`.
    fn written(self, separator: &str) -> String {
        let sign = if self.0 < 0 { '-' } else { '+' };
        let magnitude = self.0.unsigned_abs();
        let microseconds = magnitude % MICROSECONDS.unsigned_abs();
        let seconds = magnitude / MICROSECONDS.unsigned_abs();
        let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let mut text = format!("{sign}{hours:02}{separator}{minutes:02}");
        if (seconds != 0) || (microseconds != 0) {
            text.push_str(&format!("{separator}{seconds:02}"));
        }
        if microseconds != 0 {
            text.push_str(&format!(".{microseconds:06}"));
        }
        text
    }
}

impl fmt::Display for UtcOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.written(""))
    }
}

/// The reason a text does not read as a datetime in a format, wherever
/// `datetime.strptime` raises, or where the regex gateway does not compile
/// the pattern of the format.
#[derive(Debug, Clone, thiserror::Error)]
pub enum StrptimeError {
    /// The format names the directive twice, so its pattern names a group
    /// twice, which `re` rejects.
    #[error("the format names the directive {0:?} twice")]
    Repeated(Directive),
    /// The text does not match the format from its start.
    #[error("the text does not match the format")]
    Unmatched,
    /// Text remains after what the format reads.
    #[error("text remains after what the format reads")]
    Unconverted,
    /// The offset puts a colon between its hours and its minutes and none
    /// before its seconds, or the other way round.
    #[error("the offset puts a colon in one place and not the other")]
    Colons,
    /// The date or the time is one Python's `datetime` does not hold: the
    /// year 0, a day past the end of its month, or a second of 60 or 61.
    #[error("the date or the time is out of range")]
    OutOfRange,
    /// The offset is a day or more.
    #[error("the offset is a day or more")]
    OffsetOutOfRange,
    /// The regex gateway does not compile the pattern of the format, which
    /// Python compiles: the pattern is past the gateway's size limit, which
    /// Python's engine does not have.
    #[error("the pattern of the format does not compile")]
    Uncompiled(#[source] Arc<CompileError>),
}

/// The reason a datetime does not write in a format: the format names `%z`,
/// and the offset is a day or more, which Python's `utcoffset()` rejects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the offset is a day or more, which `%z` does not write")]
pub struct StrftimeError;

/// The reason an instant is no datetime: it falls outside the years Python's
/// `datetime` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the instant falls outside the years 1 to 9999")]
pub struct OutOfRangeError;

/// Returns the offset the text of `%z` states, as `_strptime` reads it: `Z`,
/// or a sign, the hours and the minutes, then the seconds and the
/// microseconds where it holds them.
///
/// `_strptime` drops a colon after the hours and then wants one after the
/// minutes where seconds follow; with no colon after the hours it reads the
/// two characters after the minutes as the seconds, and a colon there is no
/// number. So an offset with seconds reads only where its two colons agree.
fn offset(text: &str) -> Result<UtcOffset, StrptimeError> {
    if text == "Z" {
        return Ok(UtcOffset(0));
    }
    // NOTE: The pattern opens the offset with a sign, which is one byte.
    let (sign, rest) = text.split_at(1);
    let (hours, rest) = two(rest);
    let colon = rest.starts_with(':');
    let (minutes, rest) = two(rest.strip_prefix(':').unwrap_or(rest));
    let mut seconds = 0;
    let mut microseconds = 0;
    if !rest.is_empty() {
        if rest.starts_with(':') != colon {
            return Err(StrptimeError::Colons);
        }
        let after;
        (seconds, after) = two(rest.strip_prefix(':').unwrap_or(rest));
        if let Some(fraction) = after.strip_prefix('.') {
            microseconds = int(fraction);
            for _ in fraction.chars().count()..6 {
                microseconds *= 10;
            }
        }
    }
    let magnitude = ((hours * 60 + minutes) * 60 + seconds) * MICROSECONDS + microseconds;
    if magnitude >= DAY {
        return Err(StrptimeError::OffsetOutOfRange);
    }
    Ok(UtcOffset(if sign == "-" { -magnitude } else { magnitude }))
}

/// Returns the number the first two characters of `text` write, and the rest
/// of the text.
fn two(text: &str) -> (i64, &str) {
    let end = text.char_indices().nth(2).map_or(text.len(), |(at, _)| at);
    (int(&text[..end]), &text[end..])
}

/// Returns the number the decimal digits `digits` write, as `int` reads
/// them: a space before them is skipped, and a digit of any script counts.
fn int(digits: &str) -> i64 {
    let digits = digits.strip_prefix(' ').unwrap_or(digits);
    digits.chars().fold(0, |number, digit| {
        let value = DECIMAL_VALUE
            .get(digit)
            .expect("the pattern should read a decimal digit here");
        number * 10 + i64::from(value)
    })
}

/// Returns a number of at most two digits, the most the pattern reads for a
/// field other than the year.
fn small(number: i64) -> i8 {
    i8::try_from(number).expect("the pattern should read at most two digits here")
}
