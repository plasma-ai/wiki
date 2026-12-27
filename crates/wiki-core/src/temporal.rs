//! Calendar dates and UTC timestamps for pages, headings and queries.
//!
//! All instants count microseconds since the Unix epoch. For a date without
//! a time, `--after` and `--before` use UTC midnight and `--as-of` includes
//! the entire UTC day.

use std::sync::LazyLock;

use serde::Serialize;
use wiki_format::Frontmatter;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Match;
use wiki_pytext::re::Pattern;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::TimeZone;

use crate::clock::MICROS_PER_DAY;
use crate::clock::MICROS_PER_SECOND;
use crate::settings::TimestampPolicy;

mod query;
mod relative;

pub(crate) use crate::temporal::query::TemporalIntent;
pub(crate) use crate::temporal::query::TemporalMode;
pub(crate) use crate::temporal::query::TemporalQuery;
pub(crate) use crate::temporal::query::extract_temporal_intent;
pub(crate) use crate::temporal::relative::resolve_relative_dates;

const YEAR_WIDTH: usize = "YYYY".len();

/// Dates have a fixed width so a field, heading or query has the same grammar.
/// The calendar reader checks the actual day, time of day and offset.
static TIMESTAMP: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        concat!(
            r"(?P<date>[0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{4}/[0-9]{2}/[0-9]{2})",
            r"(?:[ Tt](?P<time>[0-9]{2}:[0-9]{2})",
            r"(?::(?P<seconds>[0-9]{2})(?:\.(?P<fraction>[0-9]+))?)?",
            r"(?:[ \t]*(?P<offset>[Zz]\b|[+-][0-9]{2}:?[0-9]{2}))?)?"
        ),
        Flags::default(),
    )
    .expect("the timestamp pattern should compile")
});

/// An explicit clock needs a complete time and offset. Both timestamp
/// grammars feed the same calendar and offset checks in `timestamp`.
static INSTANT: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        concat!(
            r"(?P<date>[0-9]{4}-[0-9]{2}-[0-9]{2})",
            r"T(?P<time>[0-9]{2}:[0-9]{2}):(?P<seconds>[0-9]{2})",
            r"(?:\.(?P<fraction>[0-9]{1,6}))?",
            r"(?P<offset>Z|[+-][0-9]{2}:[0-9]{2})",
        ),
        Flags::default(),
    )
    .expect("the instant pattern should compile")
});

/// Temporal boundaries applied to search or match candidates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimeFilter {
    /// Keep entries with an event timestamp greater than or equal to this
    /// UTC microsecond bound.
    pub after: Option<i64>,
    /// Keep entries with an event timestamp strictly less than this UTC
    /// microsecond bound.
    pub before: Option<i64>,
}

impl TimeFilter {
    /// Returns whether no temporal bound is active.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.after.is_none() && self.before.is_none()
    }

    /// Returns whether `event_us` satisfies the active bounds.
    ///
    /// Undated entries match only when both bounds are absent.
    #[must_use]
    pub fn matches(self, event_us: Option<i64>) -> bool {
        let Some(timestamp) = event_us else {
            return self.is_empty();
        };
        self.after.is_none_or(|after| timestamp >= after)
            && self.before.is_none_or(|before| timestamp < before)
    }
}

/// The parsed temporal fields of a page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PageDates {
    /// Normalized display date (`YYYY-MM-DD`) for the page's primary event.
    pub(crate) event_date: Option<String>,
    /// Primary event timestamp in UTC microseconds.
    pub(crate) event_at: Option<i64>,
    /// Document `created` timestamp in UTC microseconds, when parseable.
    pub(crate) created_at: Option<i64>,
    /// Document `updated` timestamp in UTC microseconds, when parseable.
    pub(crate) updated_at: Option<i64>,
}

/// A date or timestamp argument that could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Invalid date or timestamp {} (expected YYYY-MM-DD or YYYY-MM-DDTHH:MM:SS[Z|±HH:MM]).", repr::py_repr(.input))]
pub struct ParseDateError {
    /// The input that failed to parse.
    pub input: String,
}

/// Parses a complete RFC 3339 instant as UTC microseconds.
///
/// Requires uppercase `T` and `Z`, at most six fractional digits and no
/// leap seconds. Returns `None` for invalid input or an unsupported year.
pub fn parse_instant(input: &str) -> Option<i64> {
    timestamp(&INSTANT.fullmatch(input)?).map(|range| range.start)
}

/// Parses a date or timestamp as UTC microseconds since the Unix epoch.
///
/// A date starts at midnight. An omitted time zone means UTC.
///
/// # Errors
///
/// Returns [`ParseDateError`] for an invalid calendar date, time or offset.
pub fn parse_bound(input: &str) -> Result<i64, ParseDateError> {
    Ok(parse_range(input)?.start)
}

/// Parses an inclusive `--as-of` instant.
///
/// A date includes the whole UTC day. An explicit time, even midnight,
/// remains an exact cutoff.
///
/// # Errors
///
/// Returns [`ParseDateError`] where [`parse_bound`] does.
pub fn parse_as_of_bound(input: &str) -> Result<i64, ParseDateError> {
    Ok(parse_range(input)?.end)
}

fn parse_range(input: &str) -> Result<DateRange, ParseDateError> {
    TIMESTAMP
        .fullmatch(text::strip(input))
        .and_then(|matched| timestamp(&matched))
        .ok_or_else(|| ParseDateError {
            input: input.to_owned(),
        })
}

/// Reads the matched fields once. A date covers its entire UTC day.
fn timestamp(matched: &Match<'_, '_>) -> Option<DateRange> {
    let mut date = matched.name("date")?.split(['-', '/']);
    let time = matched.name("time");
    let (hour, minute) = time.unwrap_or("00:00").split_once(':')?;
    let stamp = DateTime::new(
        date.next()?.parse().ok()?,
        date.next()?.parse().ok()?,
        date.next()?.parse().ok()?,
        hour.parse().ok()?,
        minute.parse().ok()?,
        matched.name("seconds").unwrap_or("00").parse().ok()?,
    )?;
    let mut instant = stamp.naive_micros();
    if time.is_none() {
        return Some(DateRange::day(instant));
    }
    if let Some(offset) = matched.name("offset")
        && !offset.eq_ignore_ascii_case("Z")
    {
        instant -= offset_minutes(offset)? * 60 * MICROS_PER_SECOND;
        // Applying the offset can move the UTC date outside years 1 to 9999.
        utc_day(instant)?;
    }
    // Truncate digits finer than a microsecond, including before the epoch.
    let mut scale = MICROS_PER_SECOND;
    for byte in matched.name("fraction").unwrap_or_default().bytes() {
        scale /= 10;
        if scale == 0 {
            break;
        }
        instant += i64::from(byte - b'0') * scale;
    }
    Some(DateRange {
        start: instant,
        end: instant,
    })
}

/// Both patterns match a sign and two pairs of ASCII digits, with or
/// without a colon between the hours and minutes.
fn offset_minutes(offset: &str) -> Option<i64> {
    let (sign, digits) = offset.split_at(1);
    let (hours, minutes) = digits.split_at(2);
    let hours = hours.parse::<i64>().ok()?;
    let minutes = minutes.trim_start_matches(':').parse::<i64>().ok()?;
    if hours >= 24 || minutes >= 60 {
        return None;
    }
    let total = hours * 60 + minutes;
    Some(if sign == "-" { -total } else { total })
}

/// Returns the UTC calendar day containing the instant, including before 1970.
fn utc_day(micros: i64) -> Option<DateTime> {
    DateTime::from_unix_seconds(micros.div_euclid(MICROS_PER_SECOND), &TimeZone::UTC).ok()
}

/// Formats the same UTC date used by the search filters.
pub(crate) fn format_date(micros: i64) -> Option<String> {
    let date = utc_day(micros)?;
    Some(format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        date.month(),
        date.day()
    ))
}

/// Reads an ISO timestamp or a spelled-out date in a heading or title.
/// A malformed timestamp must not turn into a midnight event.
pub(crate) fn extract_inline_date(line: &str) -> Option<(String, i64)> {
    // ISO and English dates both require a four-digit year.
    if !line
        .as_bytes()
        .windows(YEAR_WIDTH)
        .any(|year| year.iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    if let Some(date) = TIMESTAMP.finditer(line).find_map(|matched| {
        if line[..matched.start()].ends_with(|ch: char| ch.is_ascii_digit()) {
            return None;
        }
        let micros = timestamp_prefix(&matched, &line[matched.end()..])?.start;
        Some((format_date(micros)?, micros))
    }) {
        return Some(date);
    }
    // A session heading can also spell out a calendar day. A month and
    // year alone have no unambiguous day to use as the event timestamp.
    let lower = line.to_ascii_lowercase();
    let words: Vec<_> = text::split(&lower).map(date_word).collect();
    for index in 0..words.len() {
        if let Some((_, day)) = english_day(&words[index..]) {
            return Some((format_date(day.start)?, day.start));
        }
    }
    None
}

/// Excludes partial matches in malformed timestamps embedded in prose.
fn timestamp_prefix(matched: &Match<'_, '_>, rest: &str) -> Option<DateRange> {
    if rest.starts_with(|ch: char| ch.is_ascii_alphanumeric()) {
        return None;
    }
    if matched.name("time").is_some() {
        let extra_digits = rest
            .strip_prefix(['.', ':'])
            .is_some_and(|s| s.starts_with(|ch: char| ch.is_ascii_digit()));
        if rest.starts_with(['+', '-']) || starts_offset(text::lstrip(rest)) || extra_digits {
            return None;
        }
    }
    timestamp(matched)
}

/// A sign before digits starts an offset, even when the offset is malformed.
fn starts_offset(word: &str) -> bool {
    matches!(word.as_bytes(), [b'+' | b'-', b'0'..=b'9', ..])
}

/// Extracts the event date from the first recognized field or the page title.
/// Document creation and update timestamps have their own filters.
pub(crate) fn extract_page_dates(
    frontmatter: Option<&Frontmatter>,
    title: &str,
    policy: &TimestampPolicy,
) -> PageDates {
    let field = |key| frontmatter?.read_field(key).ok().flatten();
    // Read managed stamps on the wiki's clock first. A page may also
    // supply a plain ISO date or timestamp outside that format.
    let stamp = |key| {
        let value = field(key)?;
        let Some(moment) = policy.parse_stamp(&value) else {
            return parse_bound(&value).ok();
        };
        moment
            .timestamp_micros()
            .or_else(|| moment.assume_zone(&policy.zone).timestamp_micros())
    };
    let event = ["event_at", "event_date", "session_date", "date"]
        .into_iter()
        .find_map(|key| extract_inline_date(&field(key)?))
        .or_else(|| extract_inline_date(title));
    let (event_date, event_at) = event.unzip();
    PageDates {
        event_date,
        event_at,
        created_at: stamp("created"),
        updated_at: stamp("updated"),
    }
}

/// A phrase resolved against its passage's timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedDate {
    /// The phrase in lowercase with normalized spaces.
    pub phrase: String,
    /// The date, month or year the phrase identified.
    pub date: String,
}

/// The inclusive UTC bounds of a calendar period or an exact instant.
struct DateRange {
    start: i64,
    end: i64,
}

impl DateRange {
    fn day(start: i64) -> Self {
        Self {
            start,
            end: start + MICROS_PER_DAY - 1,
        }
    }

    fn month(year: i16, month: i8) -> Option<Self> {
        let first = DateTime::new(year, month, 1, 0, 0, 0)?;
        let start = first.naive_micros();
        Some(Self {
            start,
            end: start + i64::from(first.days_in_month()) * MICROS_PER_DAY - 1,
        })
    }

    fn year(year: i16) -> Option<Self> {
        Some(Self {
            start: Self::month(year, 1)?.start,
            end: Self::month(year, 12)?.end,
        })
    }
}

/// A date or ordinal may be followed by sentence punctuation.
fn date_word(word: &str) -> &str {
    word.trim_start_matches(['(', '[', '"'])
        .trim_end_matches(['.', ',', '?', '!', ':', ';', ')', ']', '"'])
}

/// Reads English calendar days with the month or the day first.
fn english_day(words: &[&str]) -> Option<(usize, DateRange)> {
    let first = *words.first()?;
    let (first, next, year, count) = if let Some((first, rest)) = first.split_once('-') {
        // A named month makes either order unambiguous in a single word.
        let (next, year) = rest.split_once('-')?;
        (first, next, year, 1)
    } else {
        let index = if words.get(1) == Some(&"of") { 2 } else { 1 };
        let next = *words.get(index)?;
        match next.split_once(',') {
            Some((next, year)) => (first, next, year, index + 1),
            None => (first, next, *words.get(index + 1)?, index + 2),
        }
    };
    let (month, day) = if let Some(month) = parse_month_name(first) {
        (month, parse_day_number(next)?)
    } else {
        (parse_month_name(next)?, parse_day_number(first)?)
    };
    let year = parse_year_number(year)?;
    let date = DateTime::new(year, month, day, 0, 0, 0)?;
    Some((count, DateRange::day(date.naive_micros())))
}

/// Parses a full or abbreviated English month name into `1..=12`.
fn parse_month_name(word: &str) -> Option<i8> {
    match word {
        "january" | "jan" => Some(1),
        "february" | "feb" => Some(2),
        "march" | "mar" => Some(3),
        "april" | "apr" => Some(4),
        "may" => Some(5),
        "june" | "jun" => Some(6),
        "july" | "jul" => Some(7),
        "august" | "aug" => Some(8),
        "september" | "sep" | "sept" => Some(9),
        "october" | "oct" => Some(10),
        "november" | "nov" => Some(11),
        "december" | "dec" => Some(12),
        _ => None,
    }
}

/// Reads one or two digits and an optional ordinal suffix. The calendar
/// checks the day against the month and year.
fn parse_day_number(word: &str) -> Option<i8> {
    let digits = word
        .strip_suffix("st")
        .or_else(|| word.strip_suffix("nd"))
        .or_else(|| word.strip_suffix("rd"))
        .or_else(|| word.strip_suffix("th"))
        .unwrap_or(word);
    if digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Parses a four-digit calendar year.
fn parse_year_number(word: &str) -> Option<i16> {
    if word.len() != YEAR_WIDTH || !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.parse().ok().filter(|&year| year > 0)
}

#[cfg(test)]
mod tests {
    use super::parse_as_of_bound;
    use super::parse_bound;

    /// Checks that only a date without a time expands to the end of the UTC day.
    #[test]
    fn a_timestamp_is_an_exact_cutoff_even_at_midnight() {
        assert_eq!(parse_bound("1970-01-01"), Ok(0));
        assert_eq!(parse_as_of_bound("1969-12-31"), Ok(-1));
        for (stamp, micros) in [
            ("1970-01-01T00:00Z", 0),
            ("1970-01-01T00:00", 0),
            ("1969-12-31 20:00:00-0400", 0),
            ("1970-01-01T02:00:00.25+02:00", 250_000),
            ("1970-01-01T00:59:59.9999999+01:00", -1),
        ] {
            assert_eq!(parse_bound(stamp), Ok(micros), "{stamp}");
            assert_eq!(parse_as_of_bound(stamp), Ok(micros), "{stamp}");
        }
    }

    /// Checks that malformed bounds and offsets outside the UTC calendar are rejected.
    #[test]
    fn invalid_bounds_are_never_rounded_to_a_valid_date() {
        for input in [
            "0000-01-01",
            "0001-01-01T00:00:00+01:00",
            "9999-12-31T23:59:59-01:00",
            "2023-02-29",
            "2023-04-31",
            "2023-13-01",
            "2024-+1-01",
            "2024.03.17",
            "2024-03-17X14:30",
            "2024-03-17T14",
            "2024-03-17T25:00:00Z",
            "2024-03-17T14:30:61Z",
            "2024-03-17T14:30:00.Z",
            "2024-03-17T14:30:00+1中",
            "2024-03-17T14:30:00+01:60",
            "2024-03-17T14:30:00+25:00",
            "2024-03-17T14:30:00+05",
            "2024-03-17T14:30:00UTC",
        ] {
            assert!(parse_bound(input).is_err(), "{input}");
            assert!(parse_as_of_bound(input).is_err(), "{input}");
        }
    }
}
