//! The POSIX footer supplies offsets beyond the transition table.

use jiff::SignedDuration;
use jiff::Timestamp;
use jiff::civil;
use jiff::civil::DateTime;
use jiff::civil::Time;
use jiff::civil::Weekday;

use crate::time::EPOCH;
use crate::time::SECONDS_PER_DAY;
use crate::time::tzif::LocalType;
use crate::time::tzif::UnusableError;

mod parser;

/// Jiff limits the distance between the footer's two newlines.
const FOOTER_MAX: usize = 1_024;

/// `zoneinfo` chooses the type using the UTC year and looks up the offset
/// using the local year. Keep changes clear of New Year and each other so
/// both lookups agree even when the years differ.
const RULE_MARGIN: i32 = 3 * SECONDS_PER_DAY;

/// A nearby fold can send the local-time lookup back into the table after
/// the UTC lookup has switched to the rule.
const TRANSITION_MARGIN: i32 = 4 * SECONDS_PER_DAY;

pub(super) fn parse(rest: &[u8]) -> Result<Option<Rule<'_>>, UnusableError> {
    let Some((&first, rest)) = rest.split_first() else {
        return Err(UnusableError::Short);
    };
    if first != b'\n' {
        return Err(UnusableError::Footer);
    }
    let length = rest
        .iter()
        .take(FOOTER_MAX)
        .position(|&byte| byte == b'\n')
        .ok_or(UnusableError::Footer)?;
    if length == 0 {
        return Ok(None);
    }
    parser::parse(&rest[..length]).map(Some)
}

#[derive(Debug)]
pub(super) struct Rule<'a> {
    standard: RuleType<'a>,
    daylight: Option<Daylight<'a>>,
}

impl Rule<'_> {
    /// The rule must agree with the final transition even if a later
    /// compatibility check would reject one of its dates.
    pub(super) fn check(&self, last: Option<(i64, LocalType<'_>)>) -> Result<(), UnusableError> {
        if self.standard.offset.abs() >= SECONDS_PER_DAY
            || self
                .daylight
                .as_ref()
                .is_some_and(|dst| dst.kind.offset.abs() >= SECONDS_PER_DAY)
        {
            return Err(UnusableError::RuleOffset);
        }
        if let Some((time, kind)) = last {
            let daylight = self
                .daylight
                .as_ref()
                .filter(|dst| dst.contains(utc(time), self.standard.offset));
            let expected = daylight.map_or(self.standard, |dst| dst.kind);
            if (kind.daylight == 1) != daylight.is_some()
                || kind.offset != expected.offset
                || kind.abbreviation != expected.abbreviation
            {
                return Err(UnusableError::Disagrees);
            }
        }
        let Some(dst) = &self.daylight else {
            return Ok(());
        };
        let start = dst.start.window()?;
        let end = dst.end.window()?;
        if (dst.kind.offset - self.standard.offset).abs() >= SECONDS_PER_DAY {
            return Err(UnusableError::RuleApart);
        }
        let apart =
            start.latest + RULE_MARGIN < end.earliest || end.latest + RULE_MARGIN < start.earliest;
        if !apart || start.is_near_year_boundary() || end.is_near_year_boundary() {
            return Err(UnusableError::RuleMargin);
        }
        Ok(())
    }

    /// Checks the first rule change strictly after the last transition.
    pub(super) fn check_first_change(&self, last: i64) -> Result<(), UnusableError> {
        let Some(dst) = &self.daylight else {
            return Ok(());
        };
        let instant = utc(last);
        let date = instant.date();
        let (start, end) = dst.span(date, self.standard.offset);
        let (earlier, later) = (start.min(end), start.max(end));
        let next = if instant < earlier {
            earlier
        } else if instant < later {
            later
        } else {
            // Transition validation reserves a full calendar cycle after the last entry.
            let Ok(next_year) = date.last_of_year().tomorrow() else {
                return Err(UnusableError::Late);
            };
            let (start, end) = dst.span(next_year, self.standard.offset);
            start.min(end)
        };
        // Apply the margin to the bounded rule instant. The original TZif
        // transition can be any i64, even when Jiff clamps it for lookup.
        let cutoff = next.duration_since(EPOCH).as_secs() - i64::from(TRANSITION_MARGIN);
        if last >= cutoff {
            return Err(UnusableError::RuleNear);
        }
        Ok(())
    }
}

/// Jiff clamps out-of-range transitions to the nearest supported second.
fn utc(time: i64) -> DateTime {
    let seconds = time.clamp(Timestamp::MIN.as_second(), Timestamp::MAX.as_second());
    EPOCH + SignedDuration::from_secs(seconds)
}

#[derive(Debug, Clone, Copy)]
struct RuleType<'a> {
    abbreviation: &'a [u8],
    /// Seconds east of UTC.
    offset: i32,
}

#[derive(Debug)]
struct Daylight<'a> {
    kind: RuleType<'a>,
    start: Change,
    end: Change,
}

impl Daylight<'_> {
    fn contains(&self, instant: DateTime, standard: i32) -> bool {
        let (start, end) = self.span(instant.date(), standard);
        if start <= end {
            (start..end).contains(&instant)
        } else {
            // The daylight season crosses New Year.
            instant >= start || instant < end
        }
    }

    /// Returns the UTC changes in the given date's year, using the offset
    /// in force before each change.
    fn span(&self, date: civil::Date, standard: i32) -> (DateTime, DateTime) {
        let first = date.first_of_year();
        let last = date.last_of_year().to_datetime(Time::MAX);
        let start = self.start.at(first, last, standard);
        let mut end = self.end.at(first, last, self.kind.offset);
        // A rule starting at New Year and ending outside the year on the
        // standard clock specifies daylight time for the entire year.
        let standard = SignedDuration::from_secs(i64::from(standard));
        if start == first.to_datetime(Time::MIN)
            && end.saturating_add(standard).year() != date.year()
        {
            end = last;
        }
        (start, end)
    }
}

#[derive(Debug, Clone, Copy)]
struct Change {
    date: ChangeDate,
    /// Local seconds from midnight. Extended rules can cross a day boundary.
    seconds: i32,
}

impl Change {
    /// Jiff confines a transition to its UTC year. Zero-based day 365 has
    /// no date in a common year, so it falls at the final nanosecond.
    fn at(self, first: civil::Date, last: DateTime, offset: i32) -> DateTime {
        let date = match self.date {
            ChangeDate::Julian(day) => first.with().day_of_year_no_leap(day).build(),
            ChangeDate::ZeroBased(day) => first.with().day_of_year(day + 1).build(),
            ChangeDate::Month {
                month,
                week,
                weekday,
            } => {
                let month = civil::date(first.year(), month, 1);
                let nth = if week == 5 { -1 } else { week };
                month.nth_weekday_of_month(nth, weekday)
            }
        };
        let Ok(date) = date else {
            return last;
        };
        date.to_datetime(Time::MIN)
            .saturating_add(SignedDuration::from_secs(i64::from(self.seconds - offset)))
            .clamp(first.to_datetime(Time::MIN), last)
    }

    /// Finds the first and last possible local second across all calendars.
    fn window(self) -> Result<Window, UnusableError> {
        let (earliest, latest) = match self.date {
            // zoneinfo counts zero-based dates one day early and interprets
            // J59 as February 29 in leap years.
            ChangeDate::ZeroBased(_) => return Err(UnusableError::RuleDay),
            ChangeDate::Julian(59) => return Err(UnusableError::RuleJ59),
            ChangeDate::Julian(day) => (day - 1, day - 1 + i16::from(day > 59)),
            ChangeDate::Month { month, week, .. } => {
                // The requested weekday can fall anywhere in a seven-day
                // window. Week five is the final seven days of the month.
                let last_day = |year| {
                    let first = civil::date(year, month, 1);
                    if week == 5 {
                        first.last_of_month().day_of_year()
                    } else {
                        first.day_of_year() - 1 + 7 * i16::from(week)
                    }
                };
                // The earliest day occurs in a common year, the latest in
                // a leap year. Use the first of each in the Gregorian calendar.
                (last_day(1) - 7, last_day(4) - 1)
            }
        };
        let second = |day| i32::from(day) * SECONDS_PER_DAY + self.seconds;
        Ok(Window {
            earliest: second(earliest),
            latest: second(latest),
        })
    }
}

#[derive(Debug, Clone, Copy)]
enum ChangeDate {
    /// `Jn` counts from one and skips February 29.
    Julian(i16),
    /// `n` counts from zero and includes February 29.
    ZeroBased(i16),
    /// `Mm.w.d` selects a weekday of a month.
    Month {
        month: i8,
        week: i8,
        weekday: Weekday,
    },
}

struct Window {
    earliest: i32,
    latest: i32,
}

impl Window {
    fn is_near_year_boundary(&self) -> bool {
        let common_year = 365 * SECONDS_PER_DAY;
        self.earliest <= RULE_MARGIN || self.latest >= common_year - RULE_MARGIN
    }
}
