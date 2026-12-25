//! POSIX `TZ` grammar with IANA's extended range for transition times.

use std::ops::RangeInclusive;

use jiff::civil::Weekday;

use crate::time::SECONDS_PER_HOUR;
use crate::time::tzif::UnusableError;
use crate::time::tzif::rule::Change;
use crate::time::tzif::rule::ChangeDate;
use crate::time::tzif::rule::Daylight;
use crate::time::tzif::rule::Rule;
use crate::time::tzif::rule::RuleType;

/// POSIX defaults to one hour ahead of standard time and changes at 02:00.
const DEFAULT_SHIFT: i32 = SECONDS_PER_HOUR;
const DEFAULT_CHANGE: i32 = 2 * SECONDS_PER_HOUR;

/// IANA allows a change up to a second short of a week from midnight.
const MAX_CHANGE_HOUR: u16 = 7 * 24 - 1;

/// Jiff's byte limit for a POSIX time zone abbreviation.
const ABBREVIATION_MAX: usize = 255;

pub(super) fn parse(text: &[u8]) -> Result<Rule<'_>, UnusableError> {
    let mut parser = Parser { rest: text };
    let standard = RuleType {
        abbreviation: parser.abbreviation()?,
        offset: parser.offset()?,
    };
    let daylight = if parser.rest.is_empty() {
        None
    } else {
        let abbreviation = parser.abbreviation()?;
        let offset = if parser.rest.starts_with(b",") {
            standard.offset + DEFAULT_SHIFT
        } else {
            parser.offset()?
        };
        parser.expect(b',')?;
        let start = parser.change()?;
        parser.expect(b',')?;
        let end = parser.change()?;
        Some(Daylight {
            kind: RuleType {
                abbreviation,
                offset,
            },
            start,
            end,
        })
    };
    if !parser.rest.is_empty() {
        return Err(UnusableError::Footer);
    }
    Ok(Rule { standard, daylight })
}

struct Parser<'a> {
    rest: &'a [u8],
}

impl<'a> Parser<'a> {
    /// Unquoted names contain only ASCII letters. Angle brackets allow
    /// digits and signs as well.
    fn abbreviation(&mut self) -> Result<&'a [u8], UnusableError> {
        let quoted = self.consume(b'<');
        let length = self
            .rest
            .iter()
            .take_while(|byte| {
                byte.is_ascii_alphabetic()
                    || (quoted && (byte.is_ascii_digit() || b"+-".contains(byte)))
            })
            .count();
        if !(3..=ABBREVIATION_MAX).contains(&length) {
            return Err(UnusableError::Footer);
        }
        let (name, rest) = self.rest.split_at(length);
        self.rest = rest;
        if quoted {
            self.expect(b'>')?;
        }
        Ok(name)
    }

    /// POSIX writes offsets west of UTC. Keep seconds east of UTC throughout
    /// the rest of the reader.
    fn offset(&mut self) -> Result<i32, UnusableError> {
        let sign = self.sign();
        let hours = self.number(2, 0..=24)?;
        Ok(-sign * self.clock(hours)?)
    }

    fn change(&mut self) -> Result<Change, UnusableError> {
        let date = if self.consume(b'J') {
            ChangeDate::Julian(self.number(3, 1..=365)?)
        } else if self.consume(b'M') {
            let month = self.number(2, 1..=12)?;
            self.expect(b'.')?;
            let week = self.number(1, 1..=5)?;
            self.expect(b'.')?;
            let weekday = Weekday::from_sunday_zero_offset(self.number(1, 0..=6)?)
                .expect("a weekday from zero to six is valid");
            ChangeDate::Month {
                month,
                week,
                weekday,
            }
        } else {
            ChangeDate::ZeroBased(self.number(3, 0..=365)?)
        };
        let seconds = if self.consume(b'/') {
            let sign = self.sign();
            let hours = self.number(3, 0..=MAX_CHANGE_HOUR)?;
            sign * self.clock(hours)?
        } else {
            DEFAULT_CHANGE
        };
        Ok(Change { date, seconds })
    }

    fn sign(&mut self) -> i32 {
        if self.consume(b'-') {
            return -1;
        }
        self.consume(b'+');
        1
    }

    /// Only hours have variable width. Each optional component is exactly
    /// two digits from 00 through 59.
    fn clock(&mut self, hours: i32) -> Result<i32, UnusableError> {
        let mut seconds = hours * SECONDS_PER_HOUR;
        for unit in [60, 1] {
            if !self.consume(b':') {
                break;
            }
            let [tens @ b'0'..=b'5', ones @ b'0'..=b'9', rest @ ..] = self.rest else {
                return Err(UnusableError::Footer);
            };
            self.rest = rest;
            seconds += unit * i32::from((tens - b'0') * 10 + (ones - b'0'));
        }
        Ok(seconds)
    }

    fn number<T: TryFrom<u16>>(
        &mut self,
        digits: usize,
        range: RangeInclusive<u16>,
    ) -> Result<T, UnusableError> {
        let mut value = None;
        for _ in 0..digits {
            let [digit @ b'0'..=b'9', rest @ ..] = self.rest else {
                break;
            };
            value = Some(10 * value.unwrap_or(0) + u16::from(digit - b'0'));
            self.rest = rest;
        }
        value
            .filter(|value| range.contains(value))
            .and_then(|value| T::try_from(value).ok())
            .ok_or(UnusableError::Footer)
    }

    fn consume(&mut self, byte: u8) -> bool {
        let Some(rest) = self.rest.strip_prefix(&[byte]) else {
            return false;
        };
        self.rest = rest;
        true
    }

    fn expect(&mut self, byte: u8) -> Result<(), UnusableError> {
        self.consume(byte)
            .then_some(())
            .ok_or(UnusableError::Footer)
    }
}
