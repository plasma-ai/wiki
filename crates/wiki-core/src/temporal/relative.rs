//! Relative dates in passage text and calendar lookbacks in queries.

use std::ops::Range;

use wiki_pytext::time::DateTime;
use wiki_pytext::unicode;

use crate::clock::MICROS_PER_DAY;
use crate::temporal;
use crate::temporal::DateRange;
use crate::temporal::ResolvedDate;
use crate::temporal::TemporalIntent;

const DAYS_PER_WEEK: i64 = 7;
const MONTHS_PER_YEAR: i64 = 12;
const MAX_DAYS_PER_MONTH: i64 = 31;
const MAX_DAYS_PER_YEAR: i64 = 366;

/// Only ranking extends beyond the longest possible calendar period.
/// The margin keeps the boost across changes in month length.
const RANK_MARGIN_DAYS: i64 = 3;

/// The largest count in a relative phrase, in any unit.
const MAX_COUNT: i64 = 365;

/// The limit applies to the accumulated list, including earlier turns.
const MAX_RESOLVED_DATES: usize = 12;

/// Resolves complete phrases in the visible parts of a passage.
///
/// An empty list of byte ranges keeps the whole body. A month or year
/// retains its precision. Vague phrases such as "recently" stay unresolved.
pub(crate) fn resolve_relative_dates(
    body: &str,
    anchor_us: i64,
    windows: &[Range<usize>],
    resolved: &mut Vec<ResolvedDate>,
) {
    let Some(anchor) = ReferenceDay::new(anchor_us) else {
        return;
    };
    let lower = body.to_ascii_lowercase();
    let words = tokenize_words(&lower);
    let mut index = 0;
    while index < words.len() && resolved.len() < MAX_RESOLVED_DATES {
        // "2-3 weeks ago" is ambiguous even though the latter half parses.
        if index >= 2
            && matches!(words[index - 1], "-" | "to" | "or")
            && parse_count(words[index - 2]).is_some()
        {
            index += 1;
            continue;
        }
        let Some((length, date)) = anchor.parse(&words[index..]) else {
            index += 1;
            continue;
        };
        // Only words can begin or end a phrase. ASCII case folding
        // preserves their byte offsets in the original text.
        let offset = |i: usize| {
            lower
                .substr_range(words[i])
                .expect("a word comes from the body")
        };
        let span = offset(index).start..offset(index + length - 1).end;
        let visible = windows.is_empty()
            || windows
                .iter()
                .any(|window| window.start <= span.start && span.end <= window.end);
        if visible && let Some(date) = date.label() {
            let phrase = words[index..index + length].join(" ");
            let item = ResolvedDate { phrase, date };
            if !resolved.contains(&item) {
                resolved.push(item);
            }
        }
        index += length;
    }
}

/// Reads one complete calendar period, such as "last month".
pub(super) fn leading_date(words: &[&str], reference: i64) -> Option<(usize, DateRange)> {
    let (length, date) = ReferenceDay::new(reference)?.parse(words)?;
    Some((length, date.range()?))
}

/// Reads a lookback ending on the reference day, such as "in the past month".
pub(super) fn window(words: &[&str], reference: i64) -> Option<(usize, TemporalIntent)> {
    let rest = match words {
        ["in" | "during" | "over" | "within" | "for", rest @ ..] => {
            rest.strip_prefix(&["the"]).unwrap_or(rest)
        }
        ["the", rest @ ..] => rest,
        _ => return None,
    };
    let ["last" | "past", rest @ ..] = rest else {
        return None;
    };
    let (count, unit_index) = match parse_count(rest.first()?) {
        Some(count) => (count, 1),
        None => (1, 0),
    };
    let interval = Interval::parse(count, rest.get(unit_index)?)?;
    let length = words.len() - rest.len() + unit_index + 1;
    Some((length, interval.lookback(reference)?))
}

/// "Last month" names the whole month for filtering and has no day to
/// display when resolving the same phrase in a passage.
enum RelativeDate {
    Day(i64),
    Month(i16, i8),
    Year(i16),
}

impl RelativeDate {
    fn label(self) -> Option<String> {
        match self {
            Self::Day(start) => temporal::format_date(start),
            Self::Month(year, month) => Some(format!("{year:04}-{month:02}")),
            Self::Year(year) => Some(format!("{year:04}")),
        }
    }

    fn range(self) -> Option<DateRange> {
        match self {
            Self::Day(start) => temporal::utc_day(start).map(|_| DateRange::day(start)),
            Self::Month(year, month) => DateRange::month(year, month),
            Self::Year(year) => DateRange::year(year),
        }
    }
}

/// The UTC calendar fields and day number for a single reference instant.
struct ReferenceDay {
    calendar: DateTime,
    days_since_epoch: i64,
}

impl ReferenceDay {
    fn new(micros: i64) -> Option<Self> {
        Some(Self {
            calendar: temporal::utc_day(micros)?,
            days_since_epoch: micros.div_euclid(MICROS_PER_DAY),
        })
    }

    fn parse(&self, words: &[&str]) -> Option<(usize, RelativeDate)> {
        let day = |delta| RelativeDate::Day((self.days_since_epoch + delta) * MICROS_PER_DAY);
        let shift = |count, unit: &str| match Interval::parse(count, unit)? {
            Interval::Days(count) => Some(day(count)),
            Interval::Months(count) => {
                let (year, month) = shift_month(self.calendar, count)?;
                Some(RelativeDate::Month(year, month))
            }
            Interval::Years(count) => {
                let year = calendar_year(i64::from(self.calendar.year()) + count)?;
                Some(RelativeDate::Year(year))
            }
        };
        match words {
            ["day", "before", "yesterday", ..] => Some((3, day(-2))),
            ["day", "after", "tomorrow", ..] => Some((3, day(2))),
            ["today" | "tonight", ..] => Some((1, day(0))),
            ["yesterday", ..] => Some((1, day(-1))),
            ["tomorrow", ..] => Some((1, day(1))),
            ["this", "morning" | "afternoon" | "evening", ..] => Some((2, day(0))),
            ["this", "month", ..] => Some((2, shift(0, "month")?)),
            ["this", "year", ..] => Some((2, shift(0, "year")?)),
            [direction @ ("last" | "next"), unit, ..] => {
                let sign = if *direction == "last" { -1 } else { 1 };
                if let Some(weekday) = parse_weekday(unit) {
                    // Thursday is day four with Sunday as zero.
                    const EPOCH_WEEKDAY: i64 = 4;
                    let today = (self.days_since_epoch + EPOCH_WEEKDAY).rem_euclid(DAYS_PER_WEEK);
                    // The same weekday means a full week away.
                    let distance = (sign * (weekday - today) - 1).rem_euclid(DAYS_PER_WEEK) + 1;
                    Some((2, day(sign * distance)))
                } else {
                    Some((2, shift(sign, unit)?))
                }
            }
            ["a", "couple", "of", unit, "ago", ..] => Some((5, shift(-2, unit)?)),
            [number, unit, "ago", ..] => Some((3, shift(-parse_count(number)?, unit)?)),
            _ => None,
        }
    }
}

/// Weeks have a fixed length. Month and year offsets need a calendar.
enum Interval {
    Days(i64),
    Months(i64),
    Years(i64),
}

impl Interval {
    fn parse(count: i64, unit: &str) -> Option<Self> {
        match unit {
            "day" | "days" => Some(Self::Days(count)),
            "week" | "weeks" => Some(Self::Days(count * DAYS_PER_WEEK)),
            "month" | "months" => Some(Self::Months(count)),
            "year" | "years" => Some(Self::Years(count)),
            _ => None,
        }
    }

    fn lookback(self, reference: i64) -> Option<TemporalIntent> {
        let today = reference.div_euclid(MICROS_PER_DAY);
        let midnight = |days_ago: i64| (today - days_ago).checked_mul(MICROS_PER_DAY);
        let (start_us, max_days) = match self {
            Self::Days(days) => (midnight(days)?, days),
            Self::Months(months) => (months_ago(reference, months)?, months * MAX_DAYS_PER_MONTH),
            Self::Years(years) => (
                months_ago(reference, years * MONTHS_PER_YEAR)?,
                years * MAX_DAYS_PER_YEAR,
            ),
        };
        Some(TemporalIntent::RelativeWindow {
            start_us,
            end_us: (today + 1).checked_mul(MICROS_PER_DAY)?.checked_sub(1)?,
            rank_start_us: midnight(max_days + RANK_MARGIN_DAYS)?,
        })
    }
}

/// Returns midnight on the same day of the target month, clamped at its
/// last day. A month before March 31 is the last day of February.
fn months_ago(reference: i64, count: i64) -> Option<i64> {
    let anchor = temporal::utc_day(reference)?;
    let (year, month) = shift_month(anchor, -count)?;
    let range = DateRange::month(year, month)?;
    let same_day = range.start + (i64::from(anchor.day()) - 1) * MICROS_PER_DAY;
    let last_day = range.end + 1 - MICROS_PER_DAY;
    Some(same_day.min(last_day))
}

fn shift_month(anchor: DateTime, count: i64) -> Option<(i16, i8)> {
    // Use zero-based months for arithmetic and one-based calendar months.
    let months = i64::from(anchor.year()) * MONTHS_PER_YEAR + i64::from(anchor.month()) - 1 + count;
    let year = calendar_year(months.div_euclid(MONTHS_PER_YEAR))?;
    let month = i8::try_from(months.rem_euclid(MONTHS_PER_YEAR) + 1).ok()?;
    Some((year, month))
}

fn calendar_year(year: i64) -> Option<i16> {
    i16::try_from(year)
        .ok()
        .filter(|year| (1..=9999).contains(year))
}

/// Parses an English weekday into `0` (Sunday) .. `6` (Saturday).
fn parse_weekday(word: &str) -> Option<i64> {
    match word {
        "sunday" => Some(0),
        "monday" => Some(1),
        "tuesday" => Some(2),
        "wednesday" => Some(3),
        "thursday" => Some(4),
        "friday" => Some(5),
        "saturday" => Some(6),
        _ => None,
    }
}

/// Parses a positive integer or English number word.
fn parse_count(word: &str) -> Option<i64> {
    match word {
        "a" | "an" | "one" => Some(1),
        "two" | "couple" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        _ => word
            .parse()
            .ok()
            .filter(|count| (1..=MAX_COUNT).contains(count)),
    }
}

/// Keeps punctuation between words so "last. Week" and "2-3 days ago"
/// cannot become relative dates. The input is already ASCII-lowercased.
fn tokenize_words(lower: &str) -> Vec<&str> {
    let mut words = Vec::new();
    for part in lower.split_inclusive(|ch| !unicode::ALNUM.contains(ch)) {
        let word = part.trim_end_matches(|ch| !unicode::ALNUM.contains(ch));
        let sep = &part[word.len()..];
        if !word.is_empty() {
            words.push(word);
        }
        if matches!(sep, "-" | "–" | "—") {
            words.push("-");
        } else if !matches!(sep, "" | " " | "\t") && words.last() != Some(&"") {
            words.push("");
        }
    }
    words
}
