//! Temporal metadata parsing and filtering for chronological wikis.
//!
//! Dates and timestamps are normalized to signed UTC microseconds since the
//! Unix epoch (`1970-01-01T00:00:00Z`). Date-only values map to UTC midnight
//! (`00:00:00`), so `--after YYYY-MM-DD` includes everything from the start of
//! that day onward and `--before YYYY-MM-DD` excludes everything from the
//! start of that day onward.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use wiki_format::Frontmatter;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Match;
use wiki_pytext::re::Pattern;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;
use wiki_pytext::unicode;

use crate::settings::TimestampPolicy;
use crate::stamp::StampMoment;
use crate::stamp::stamp_instant;

/// Microseconds in one second.
const MICROS_PER_SECOND: i64 = 1_000_000;

/// Microseconds in a UTC day.
const DAY: i64 = 86_400 * MICROS_PER_SECOND;

/// Dates have a fixed width so a field, heading or query has the same grammar.
/// The calendar reader checks the actual day, time of day and offset.
static TIMESTAMP: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        concat!(
            r"(?P<date>[0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{4}/[0-9]{2}/[0-9]{2})",
            r"(?:[ Tt](?P<time>[0-9]{2}:[0-9]{2})",
            r"(?::(?P<seconds>[0-9]{2})(?:\.(?P<fraction>[0-9]+))?)?",
            r"(?P<offset>[Zz]|[+-][0-9]{2}:?[0-9]{2})?)?"
        ),
        Flags::default(),
    )
    .expect("the timestamp pattern should compile")
});

/// The parser reads a complete timestamp at second precision. Fractional
/// seconds are carried separately because stamps in the wiki have none.
static ISO_FORMAT: LazyLock<Format> = LazyLock::new(|| {
    Format::new("%Y-%m-%dT%H:%M:%S%z").expect("the timestamp format should compile")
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
    /// When no bound is set, undated entries match; when either bound is set,
    /// an undated entry does not match.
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

/// Parses a date or timestamp as UTC microseconds since the Unix epoch.
/// A date starts at midnight. An omitted time zone means UTC.
///
/// # Errors
///
/// Returns [`ParseDateError`] for an invalid calendar date, time or offset.
pub fn parse_bound(input: &str) -> Result<i64, ParseDateError> {
    Ok(parse_range(input)?.start)
}

/// Uses the same timestamp grammar for both ends of a filter.
fn parse_range(input: &str) -> Result<DateRange, ParseDateError> {
    TIMESTAMP
        .fullmatch(text::strip(input))
        .and_then(|matched| timestamp(&matched))
        .ok_or_else(|| ParseDateError {
            input: input.to_owned(),
        })
}

/// Parses an inclusive `--as-of` instant. A date includes the whole UTC
/// day. An explicit time, even midnight, remains an exact cutoff.
///
/// # Errors
///
/// Returns [`ParseDateError`] where [`parse_bound`] does.
pub fn parse_as_of_bound(input: &str) -> Result<i64, ParseDateError> {
    Ok(parse_range(input)?.end)
}

/// Returns the UTC range of a date or timestamp matched by [`TIMESTAMP`].
fn timestamp(matched: &Match<'_, '_>) -> Option<DateRange> {
    let date = matched.name("date")?.replace('/', "-");
    let time = matched.name("time").unwrap_or("00:00");
    let seconds = matched.name("seconds").unwrap_or("00");
    let offset = match matched.name("offset") {
        None | Some("z") => "Z",
        Some(offset) => offset,
    };
    let stamp = format!("{date}T{time}:{seconds}{offset}");
    let instant = DateTime::strptime(&stamp, &ISO_FORMAT)
        .ok()?
        .timestamp_micros()?;
    if matched.name("time").is_none() {
        return Some(DateRange::day(instant));
    }
    // An offset can move the UTC date out of the supported years 1 to 9999.
    if offset != "Z" {
        utc_day(instant)?;
    }
    let mut fraction = 0;
    let mut scale = MICROS_PER_SECOND;
    for byte in matched.name("fraction").unwrap_or_default().bytes().take(6) {
        scale /= 10;
        fraction += i64::from(byte - b'0') * scale;
    }
    let start = instant + fraction;
    Some(DateRange { start, end: start })
}

/// Returns the UTC calendar day containing the instant, including before 1970.
fn utc_day(micros: i64) -> Option<DateTime> {
    DateTime::fromtimestamp(micros.div_euclid(MICROS_PER_SECOND), &TzInfo::UTC).ok()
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

/// Extracts the first date or timestamp in a Markdown heading or title.
/// A malformed timestamp must not turn into a midnight event.
pub(crate) fn extract_inline_date(line: &str) -> Option<(String, i64)> {
    TIMESTAMP.finditer(line).find_map(|matched| {
        if line[..matched.start()].ends_with(|ch: char| ch.is_ascii_digit()) {
            return None;
        }
        let micros = timestamp_prefix(&matched, &line[matched.end()..])?.start;
        Some((format_date(micros)?, micros))
    })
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
        if rest.starts_with(['+', '-']) || extra_digits {
            return None;
        }
    }
    timestamp(matched)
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
        match stamp_instant(&value, policy) {
            Some(StampMoment::Zoned(moment) | StampMoment::Fixed(moment)) => {
                moment.timestamp_micros()
            }
            None => parse_bound(&value).ok(),
        }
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDate {
    /// The phrase in lowercase with normalized spaces.
    pub phrase: String,
    /// The date, month or year the phrase identified.
    pub date: String,
}

/// Resolves relative temporal phrases against the enclosing passage's UTC
/// timestamp. A month or year stays at that precision. Vague phrases
/// such as "recently" stay unresolved.
pub(crate) fn resolve_relative_dates(body: &str, anchor_us: i64) -> Vec<ResolvedDate> {
    let Some(anchor) = utc_day(anchor_us) else {
        return Vec::new();
    };
    let lower = body.to_ascii_lowercase();
    let words = tokenize_words(&lower);
    let mut resolved = Vec::new();
    let mut seen = BTreeSet::new();
    let mut index = 0;
    while index < words.len() && resolved.len() < 12 {
        // "2–3 weeks ago" is ambiguous even though the latter half parses.
        if index >= 2
            && matches!(words[index - 1], "-" | "to" | "or")
            && parse_small_count(words[index - 2]).is_some()
        {
            index += 1;
            continue;
        }
        let Some((length, date)) = relative_date(&words[index..], anchor, anchor_us) else {
            index += 1;
            continue;
        };
        let phrase = words[index..index + length].join(" ");
        if seen.insert(phrase.clone()) {
            resolved.push(ResolvedDate { phrase, date });
        }
        index += length;
    }
    resolved
}

/// Reads one relative phrase and returns its word count and calendar value.
fn relative_date(words: &[&str], anchor: DateTime, anchor_us: i64) -> Option<(usize, String)> {
    let days = anchor_us.div_euclid(DAY);
    let day = |delta| format_date((days + delta) * DAY);
    let year = i64::from(anchor.year());
    let shift = |count: i64, unit: &str| match unit {
        "day" | "days" => day(count),
        "week" | "weeks" => day(count * 7),
        "month" | "months" => {
            let months = year * 12 + i64::from(anchor.month()) - 1 + count;
            let year = months.div_euclid(12);
            let month = months.rem_euclid(12) + 1;
            (1..=9999)
                .contains(&year)
                .then(|| format!("{year:04}-{month:02}"))
        }
        "year" | "years" => {
            let year = year + count;
            (1..=9999).contains(&year).then(|| format!("{year:04}"))
        }
        _ => None,
    };
    match words {
        ["day", "before", "yesterday", ..] => Some((3, day(-2)?)),
        ["day", "after", "tomorrow", ..] => Some((3, day(2)?)),
        ["today" | "tonight", ..] => Some((1, day(0)?)),
        ["yesterday", ..] => Some((1, day(-1)?)),
        ["tomorrow", ..] => Some((1, day(1)?)),
        ["this", "morning" | "afternoon" | "evening", ..] => Some((2, day(0)?)),
        [direction @ ("last" | "next"), unit, ..] => {
            let sign = if *direction == "last" { -1 } else { 1 };
            if let Some(weekday) = parse_weekday(unit) {
                // Sunday is zero. The epoch fell on Thursday. The previous or
                // next occurrence of this same weekday is a full week away.
                let today = (days + 4).rem_euclid(7);
                let distance = (sign * (weekday - today) - 1).rem_euclid(7) + 1;
                Some((2, day(sign * distance)?))
            } else {
                Some((2, shift(sign, unit)?))
            }
        }
        ["a", "couple", "of", unit, "ago", ..] => Some((5, shift(-2, unit)?)),
        [number, unit, "ago", ..] => Some((3, shift(-parse_small_count(number)?, unit)?)),
        _ => None,
    }
}

/// Extracts an explicit historical cutoff from "as of" or "up to". A
/// deadline such as "submit by Friday" supplies no such cutoff.
pub(crate) fn extract_explicit_as_of(query: &str) -> Option<i64> {
    let date = find_cue_date(&query.to_ascii_lowercase(), &["as of ", "up to "])?;
    Some(date.end)
}

/// The UTC microsecond bounds identified by a temporal query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemporalIntent {
    /// An inclusive historical cutoff ("as of", "up to", or a historical "by").
    StateAsOf { cutoff_us: i64 },
    /// "Before" excludes the named day. "Before the move on" also admits
    /// statements made during the day of the move itself.
    Before {
        day_start_us: i64,
        day_end_us: i64,
        allow_anchor_day: bool,
    },
    /// An event on a specific calendar date.
    OnDate { day_start_us: i64, day_end_us: i64 },
    /// A period starting on a named date ("after" or "since").
    After { start_us: i64 },
    /// A closed calendar interval ("between" or "from ... to").
    Between { start_us: i64, end_us: i64 },
    /// A padded lookback window ending on the reference date.
    RelativeWindow { start_us: i64, end_us: i64 },
}

/// Identifies temporal cues in a query. Only relative intervals use
/// `reference_date_us`. Absolute calendar days always use UTC.
#[must_use]
pub(crate) fn extract_temporal_intent(
    query: &str,
    reference_date_us: Option<i64>,
) -> Option<TemporalIntent> {
    let lower = query.to_ascii_lowercase();
    if let Some(intent) = extract_between_intent(&lower) {
        return Some(intent);
    }
    if let Some(date) = find_cue_date(&lower, &["as of ", "up to "]) {
        return Some(TemporalIntent::StateAsOf {
            cutoff_us: date.end,
        });
    }
    if let Some(date) = find_cue_date(&lower, &["before ", "prior to "]) {
        return Some(TemporalIntent::Before {
            day_start_us: date.start,
            day_end_us: date.end,
            allow_anchor_day: false,
        });
    }
    // "Before the move on ..." permits statements made during the move.
    for after in after_cue(&lower, "before ") {
        if let Some((event, when)) = after.split_once(" on ")
            && event.len() <= 48
            && let Some(date) = leading_date(when)
        {
            return Some(TemporalIntent::Before {
                day_start_us: date.start,
                day_end_us: date.end,
                allow_anchor_day: true,
            });
        }
    }
    // "By" can describe a future deadline rather than a historical state.
    const DEADLINE_CUES: &[&str] = &[
        "deadline",
        "finish ",
        "finished ",
        "complete ",
        "completed ",
        "submit ",
        "submitted ",
        "due ",
        "aim for",
        "meet my",
    ];
    if !DEADLINE_CUES.iter().any(|cue| lower.contains(cue))
        && let Some(date) = find_cue_date(&lower, &["by "])
    {
        return Some(TemporalIntent::StateAsOf {
            cutoff_us: date.end,
        });
    }
    if let Some(date) = find_cue_date(&lower, &["on "]) {
        return Some(TemporalIntent::OnDate {
            day_start_us: date.start,
            day_end_us: date.end,
        });
    }
    if let Some(date) = find_cue_date(&lower, &["after ", "since "]) {
        return Some(TemporalIntent::After {
            start_us: date.start,
        });
    }
    extract_relative_window(&lower, reference_date_us?)
}

/// Returns the text following each occurrence of a cue at a word boundary.
fn after_cue<'a>(query: &'a str, cue: &'a str) -> impl Iterator<Item = &'a str> {
    query.match_indices(cue).filter_map(move |(index, _)| {
        let inside_word = query[..index].ends_with(|ch| unicode::ALNUM.contains(ch) || ch == '_');
        (!inside_word).then(|| &query[index + cue.len()..])
    })
}

fn find_cue_date(query: &str, cues: &[&str]) -> Option<DateRange> {
    cues.iter()
        .find_map(|cue| after_cue(query, cue).find_map(leading_date))
}

/// Extracts the endpoints of a calendar interval. In "February and
/// November 2031" the first month takes its year from the second.
fn extract_between_intent(query: &str) -> Option<TemporalIntent> {
    for (lead, sep) in [("between ", " and "), ("from ", " to ")] {
        for tail in after_cue(query, lead) {
            let Some((left, right)) = tail.split_once(sep) else {
                continue;
            };
            let Some(end) = leading_date(right) else {
                continue;
            };
            let start = leading_date(left).or_else(|| {
                let month = parse_month_name(text::strip(left).trim_end_matches('.'))?;
                DateRange::month(utc_day(end.start)?.year(), month)
            });
            if let Some(start) = start
                && start.start <= end.end
            {
                return Some(TemporalIntent::Between {
                    start_us: start.start,
                    end_us: end.end,
                });
            }
        }
    }
    None
}

/// The inclusive range described by a date, month or exact timestamp.
/// "Before March 2024" excludes March, "as of March 2024" includes it.
struct DateRange {
    start: i64,
    end: i64,
}

impl DateRange {
    fn day(start: i64) -> Self {
        Self {
            start,
            end: start + DAY - 1,
        }
    }

    fn month(year: i16, month: u32) -> Option<Self> {
        let start = parse_bound(&format!("{year:04}-{month:02}-01")).ok()?;
        // The next month always starts within 28 to 31 days of this one.
        let end = (28..=31)
            .map(|days| start + days * DAY - 1)
            .find(|&last| utc_day(last + 1).is_none_or(|day| day.day() == 1))?;
        Some(Self { start, end })
    }
}

/// Reads ISO dates, English dates in either order and month-year pairs.
fn leading_date(input: &str) -> Option<DateRange> {
    let trimmed = input.trim_start_matches(|ch| unicode::WHITESPACE.contains(ch) || ch == ',');
    if let Some(matched) = TIMESTAMP.match_start(trimmed) {
        return timestamp_prefix(&matched, &trimmed[matched.end()..]);
    }

    // Skip filler words such as "the 15th of March".
    let mut words = trimmed
        .split(|ch| {
            unicode::WHITESPACE.contains(ch) || matches!(ch, ',' | '?' | '!' | ';' | '(' | ')')
        })
        .map(|w| w.trim_matches('.'))
        .filter(|w| !matches!(*w, "" | "the" | "of"));
    let first = words.next()?;
    let second = words.next()?;
    let (month, day) = if let Some(month) = parse_month_name(first) {
        if let Some(year) = parse_year_number(second) {
            return DateRange::month(year, month);
        }
        (month, parse_day_number(second)?)
    } else {
        (parse_month_name(second)?, parse_day_number(first)?)
    };
    let year = parse_year_number(words.next()?)?;
    let start = parse_bound(&format!("{year:04}-{month:02}-{day:02}")).ok()?;
    Some(DateRange::day(start))
}

/// Resolves relative lookback windows against `--reference-date`. The
/// three-day margin keeps the ranking boost across changes in month length.
fn extract_relative_window(lower: &str, reference_date_us: i64) -> Option<TemporalIntent> {
    let tokens = tokenize_words(lower);
    let ref_days = reference_date_us.div_euclid(DAY);
    let end_us = (ref_days + 1).checked_mul(DAY)?.checked_sub(1)?;
    for (index, pair) in tokens.windows(2).enumerate() {
        if !matches!(pair[0], "the" | "in" | "during" | "over" | "within" | "for")
            || !matches!(pair[1], "last" | "past")
        {
            continue;
        }
        let rest = &tokens[index + 2..];
        let Some(&first) = rest.first() else {
            continue;
        };
        let (count, unit) = match parse_small_count(first) {
            Some(n) => (n, *rest.get(1)?),
            None => (1, first),
        };
        let days = match unit {
            "day" | "days" => count,
            "week" | "weeks" => count * 7,
            "month" | "months" => count * 31,
            "year" | "years" => count * 366,
            _ => continue,
        };
        let start_us = (ref_days - days - 3).checked_mul(DAY)?;
        return Some(TemporalIntent::RelativeWindow { start_us, end_us });
    }
    None
}

/// Parses a full or abbreviated English month name into `1..=12`.
fn parse_month_name(word: &str) -> Option<u32> {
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

/// Parses a day of month (`"1"`..`"31"`, optionally with `"st"`/`"nd"`/`"rd"`/`"th"`).
fn parse_day_number(word: &str) -> Option<u32> {
    let digits = word
        .strip_suffix("st")
        .or_else(|| word.strip_suffix("nd"))
        .or_else(|| word.strip_suffix("rd"))
        .or_else(|| word.strip_suffix("th"))
        .unwrap_or(word);
    if digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let val: u32 = digits.parse().ok()?;
    (1..=31).contains(&val).then_some(val)
}

/// Parses a four-digit calendar year.
fn parse_year_number(word: &str) -> Option<i16> {
    if word.len() != 4 || !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.parse().ok().filter(|&year| year > 0)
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

/// Parses a small positive integer or English number word (`1..=365`).
fn parse_small_count(word: &str) -> Option<i64> {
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
        _ => {
            let val: i64 = word.parse().ok()?;
            (1..=365).contains(&val).then_some(val)
        }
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

#[cfg(test)]
mod tests {
    use super::DAY;
    use super::TemporalIntent;
    use super::TimeFilter;
    use super::extract_explicit_as_of;
    use super::extract_inline_date;
    use super::extract_page_dates;
    use super::extract_temporal_intent;
    use super::parse_as_of_bound;
    use super::parse_bound;
    use super::resolve_relative_dates;
    use crate::settings::Settings;

    /// Checks that dates and equivalent times use one UTC timeline.
    #[test]
    fn parses_dates_and_timestamps_with_offsets() {
        assert_eq!(parse_bound("1970-01-01"), Ok(0));
        assert_eq!(parse_bound("1970-01-02"), Ok(DAY));
        // 2024 is a leap year; 2023 is not.
        assert!(parse_bound("2024-02-29").is_ok());
        assert!(parse_bound("2023-02-29").is_err());
        assert!(parse_bound("2023-04-31").is_err());
        assert!(parse_bound("2023-13-01").is_err());
        assert!(parse_bound("0000-01-01").is_err());

        let utc = parse_bound("2024-03-17T14:30:00Z").expect("valid UTC timestamp");
        let offset = parse_bound("2024-03-17T10:30:00-04:00").expect("valid offset timestamp");
        let compact = parse_bound("2024-03-17 10:30:00-0400").expect("compact offset");
        let plus = parse_bound("2024-03-17T16:30:00+02:00").expect("plus offset");
        let naive = parse_bound("2024-03-17T14:30").expect("naive HH:MM");
        let frac = parse_bound("2024-03-17T14:30:00.250000Z").expect("fractional seconds");
        assert_eq!(utc, offset);
        assert_eq!(utc, compact);
        assert_eq!(utc, plus);
        assert_eq!(utc, naive);
        assert_eq!(frac, utc + 250_000);

        // Reject malformed timestamps and display ParseDateError cleanly.
        for bad in [
            "short",
            "0001-01-01T00:00:00+01:00",
            "9999-12-31T23:59:59-01:00",
            "2024-+1-01",
            "2024-03-17T14:30:00+1中",
            "2024-03-17T14:30:00+01:60",
            "2024.03.17",
            "2024-03-17X14:30",
            "2024-03-17T14",
            "2024-03-17T25:00:00Z",
            "2024-03-17T14:30:61Z",
            "2024-03-17T14:30:00.Z",
            "2024-03-17T14:30:00+25:00",
            "2024-03-17T14:30:00+05",
            "2024-03-17T14:30:00UTC",
        ] {
            let err = parse_bound(bad).expect_err(bad);
            assert!(err.to_string().contains("Invalid date"));
        }

        // parse_as_of_bound expands date-only to end of day, keeps exact timestamp.
        let eod = parse_as_of_bound("1970-01-01").expect("valid as-of date");
        assert_eq!(eod, DAY - 1);
        assert_eq!(parse_as_of_bound("2024-03-17T14:30:00Z"), Ok(utc));
        assert!(parse_as_of_bound("not-a-date").is_err());
    }

    /// Checks that an explicit time stays exact across midnight and the epoch.
    #[test]
    fn respects_offsets_when_an_instant_changes_calendar_days() {
        let stamp = "1970-01-01T00:59:59.9999999+01:00";
        assert_eq!(parse_as_of_bound(stamp), Ok(-1));
        assert_eq!(parse_as_of_bound("1970-01-01T00:00Z"), Ok(0));
        assert_eq!(
            extract_inline_date(&format!("## 🎤 {stamp}.")),
            Some(("1969-12-31".to_owned(), -1))
        );
        assert_eq!(extract_explicit_as_of(&format!("as of {stamp}?")), Some(-1));
        for malformed in ["1970-01-01T00:00+1中", "1970-01-01T00:60", "1970-01-01T00"] {
            assert_eq!(extract_inline_date(malformed), None);
            assert_eq!(extract_explicit_as_of(&format!("as of {malformed}")), None);
        }
    }

    /// Checks that headings, titles and frontmatter preserve UTC dates.
    #[test]
    fn extracts_inline_dates_from_headings_and_titles() {
        let (date, _) =
            extract_inline_date("## [2023-03-17] (msg 184)").expect("should find bracketed date");
        assert_eq!(date, "2023-03-17");

        let (ts_date, ts_us) =
            extract_inline_date("Log 2024-03-17T14:30:00Z entry").expect("embedded ISO timestamp");
        assert_eq!(ts_date, "2024-03-17");
        assert_eq!(ts_us, parse_bound("2024-03-17T14:30:00Z").expect("valid"));

        let (slash_date, _) =
            extract_inline_date("Session 276 (2023/03/17 (Fri) 14:30)").expect("slash date");
        assert_eq!(slash_date, "2023-03-17");

        assert_eq!(extract_inline_date("tiny"), None);
        assert_eq!(extract_inline_date("No date here 20230317"), None);
        assert_eq!(extract_inline_date("Invalid 2023-02-31 date"), None);
        assert_eq!(extract_inline_date("Digits 92023-03-171"), None);
        assert_eq!(
            extract_inline_date("Bad 2023-02-31 then [2024-02-29] valid").map(|(d, _)| d),
            Some("2024-02-29".to_owned())
        );
        assert_eq!(
            extract_inline_date("Slash 2023/13/99 then 2023/06/15 ok").map(|(d, _)| d),
            Some("2023-06-15".to_owned())
        );

        // extract_page_dates parses created/updated and falls back to title date.
        let (fm, _) = wiki_format::parse_page(
            "---\ntitle: Session (2023/05/12)\ncreated: '2024-01-01'\nupdated: '2024-01-02'\n---\nbody\n",
        );
        let settings = Settings::seeded(Default::default(), Vec::new(), Vec::new());
        let dates = extract_page_dates(
            fm.as_ref(),
            "Session (2023/05/12)",
            settings.timestamp().expect("default timestamp policy"),
        );
        assert_eq!(dates.event_date.as_deref(), Some("2023-05-12"));
        assert!(dates.created_at.is_some());
        assert!(dates.updated_at.is_some());
    }

    /// Checks that filtered pages must be dated and only the lower bound is inclusive.
    #[test]
    fn time_filter_bounds_are_half_open() {
        let day_17 = parse_bound("2024-03-17").expect("valid");
        let day_18 = parse_bound("2024-03-18").expect("valid");
        let filter = TimeFilter {
            after: Some(day_17),
            before: Some(day_18),
        };
        assert!(!filter.matches(Some(day_17 - 1)));
        assert!(filter.matches(Some(day_17)));
        assert!(filter.matches(Some(day_17 + 1)));
        assert!(!filter.matches(Some(day_18)));
        assert!(!filter.matches(None));
        assert!(TimeFilter::default().matches(None));
    }

    /// Checks that relative phrases respect punctuation and word boundaries.
    #[test]
    fn resolves_relative_dates() {
        // 2023-05-25 was a Thursday.
        let anchor = parse_bound("2023-05-25").expect("valid anchor");

        let text = "Yesterday I ran, bought a coffee maker three weeks ago, \
                    met Sam last Tuesday, moved last month, graduated last year, \
                    started a couple of days ago, and recently felt great.";
        let resolved = resolve_relative_dates(text, anchor);
        let pairs: Vec<(&str, &str)> = resolved
            .iter()
            .map(|r| (r.phrase.as_str(), r.date.as_str()))
            .collect();
        assert!(pairs.contains(&("yesterday", "2023-05-24")));
        assert!(pairs.contains(&("three weeks ago", "2023-05-04")));
        assert!(pairs.contains(&("last tuesday", "2023-05-23")));
        assert!(pairs.contains(&("last month", "2023-04")));
        assert!(pairs.contains(&("last year", "2022")));
        assert!(pairs.contains(&("a couple of days ago", "2023-05-23")));
        // Vague phrases must never be guessed.
        assert!(!pairs.iter().any(|(p, _)| p.contains("recently")));

        // Boundary breaks & compound relative phrases.
        let edge_text = "I was last.\nWeek 1 had 2-3 weeks ago. The day before yesterday and day after tomorrow, plus next Monday.";
        let edge_res = resolve_relative_dates(edge_text, anchor);
        let edge_pairs: Vec<(&str, &str)> = edge_res
            .iter()
            .map(|r| (r.phrase.as_str(), r.date.as_str()))
            .collect();
        assert!(!edge_pairs.iter().any(|(p, _)| *p == "last week"));
        assert!(!edge_pairs.iter().any(|(p, _)| *p == "3 weeks ago"));
        assert!(edge_pairs.contains(&("day before yesterday", "2023-05-23")));
        assert!(edge_pairs.contains(&("day after tomorrow", "2023-05-27")));
        assert!(edge_pairs.contains(&("next monday", "2023-05-29")));

        assert!(resolve_relative_dates("yesterdayé and 2–3 weeks ago", anchor).is_empty());
        assert!(resolve_relative_dates("today", i64::MAX).is_empty());

        // A weekday matching the anchor means a full week earlier or later.
        for (phrase, date) in [
            ("last Thursday", "2023-05-18"),
            ("last Wednesday", "2023-05-24"),
            ("tomorrow", "2023-05-26"),
            ("next Friday", "2023-05-26"),
            ("next Saturday", "2023-05-27"),
            ("next Sunday", "2023-05-28"),
            ("next Thursday", "2023-06-01"),
        ] {
            let dates = resolve_relative_dates(phrase, anchor);
            assert_eq!(
                dates.first().map(|d| d.date.as_str()),
                Some(date),
                "{phrase}"
            );
        }
    }

    /// Checks that spelled-out month counts cross the year without inventing a day.
    #[test]
    fn resolves_months_across_new_year() {
        let anchor = parse_bound("2024-01-31").expect("end of January");
        let counts = [
            "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
            "eleven", "twelve",
        ];
        for (index, count) in counts.iter().enumerate() {
            let unit = if index == 0 { "month" } else { "months" };
            let phrase = format!("{count} {unit} ago");
            let dates = resolve_relative_dates(&phrase, anchor);
            assert_eq!(dates[0].date, format!("2023-{:02}", 12 - index), "{phrase}");
        }
    }

    /// Checks that deadlines and ordinary mentions do not force a historical cutoff.
    #[test]
    fn recognizes_only_explicit_cutoffs() {
        for (query, date) in [
            ("What was my job as of September 15, 2035?", "2035-09-15"),
            ("Status as of 2024-03-10 please", "2024-03-10"),
            ("Where did I live up to Feb 2024?", "2024-02-29"),
            ("Status as of the 5th of Nov 2026", "2026-11-05"),
            ("as of Jan 2024", "2024-01-31"),
            ("as of April 2024", "2024-04-30"),
            ("as of May 2024", "2024-05-31"),
            ("as of Jun. 2024", "2024-06-30"),
            ("as of July 2024", "2024-07-31"),
            ("as of August 2024", "2024-08-31"),
            ("as of Oct 2024", "2024-10-31"),
            ("as of December 2024", "2024-12-31"),
        ] {
            assert_eq!(
                extract_explicit_as_of(query),
                parse_as_of_bound(date).ok(),
                "{query}"
            );
        }
        for query in [
            "as of the café—wait",
            "as of 2024-03-105",
            "as of May +1, 2024",
            "Did I finish training by April 15, 2024?",
            "I lived in Boston until 5 Nov 2026",
            "Which happened first, the concert on May 10, 2023 or the trip?",
        ] {
            assert_eq!(extract_explicit_as_of(query), None, "{query}");
        }
    }

    /// Checks that the two ends of a calendar month differ in a leap year.
    #[test]
    fn before_excludes_the_month_and_as_of_includes_it() {
        let first = parse_bound("2024-02-01").expect("first day");
        let last = parse_bound("2024-03-01").expect("next month") - 1;
        assert!(matches!(
            extract_temporal_intent("status before February 2024", None),
            Some(TemporalIntent::Before { day_start_us, allow_anchor_day: false, .. }) if day_start_us == first
        ));
        assert!(matches!(
            extract_temporal_intent("status as of February 2024", None),
            Some(TemporalIntent::StateAsOf { cutoff_us, .. }) if cutoff_us == last
        ));
    }

    /// Checks that each same-day phrase resolves to the anchor day.
    #[test]
    fn resolves_same_day_phrases() {
        let anchor = parse_bound("2022-01-15").expect("valid anchor");
        let same_day = resolve_relative_dates(
            "I finished reading today, ran this morning, cooked this afternoon, and went out tonight.",
            anchor,
        );
        let pairs: Vec<(&str, &str)> = same_day
            .iter()
            .map(|r| (r.phrase.as_str(), r.date.as_str()))
            .collect();
        assert!(pairs.contains(&("today", "2022-01-15")));
        assert!(pairs.contains(&("tonight", "2022-01-15")));
        assert!(pairs.contains(&("this morning", "2022-01-15")));
        assert!(pairs.contains(&("this afternoon", "2022-01-15")));
    }

    /// Checks that query cues identify distinct calendar intervals.
    #[test]
    fn recognizes_temporal_intents() {
        let start = parse_bound("2024-03-15").expect("first instant of the day");
        let end = start + DAY - 1;
        for (query, expected) in [
            (
                "Status as of March 15, 2024?",
                TemporalIntent::StateAsOf { cutoff_us: end },
            ),
            (
                "What changed by March 15, 2024?",
                TemporalIntent::StateAsOf { cutoff_us: end },
            ),
            (
                "Status before March 15, 2024?",
                TemporalIntent::Before {
                    day_start_us: start,
                    day_end_us: end,
                    allow_anchor_day: false,
                },
            ),
            (
                "Status before the move on 2024-03-15?",
                TemporalIntent::Before {
                    day_start_us: start,
                    day_end_us: end,
                    allow_anchor_day: true,
                },
            ),
            (
                "What changed on Mar 15, 2024?",
                TemporalIntent::OnDate {
                    day_start_us: start,
                    day_end_us: end,
                },
            ),
            (
                "What changed after March 15, 2024?",
                TemporalIntent::After { start_us: start },
            ),
            (
                "Changes from 2024-03-15 to 2024-03-16?",
                TemporalIntent::Between {
                    start_us: start,
                    end_us: end + DAY,
                },
            ),
            (
                "Changes between February and November 2024?",
                TemporalIntent::Between {
                    start_us: parse_bound("2024-02-01").expect("first day"),
                    end_us: parse_as_of_bound("2024-11-30").expect("last day"),
                },
            ),
        ] {
            assert_eq!(
                extract_temporal_intent(query, Some(start)),
                Some(expected),
                "{query}"
            );
        }
        for query in [
            "Did I finish training by April 15, 2024?",
            "Status before launch",
            "Notes from last summer",
            "Differences between blue and green",
            "Changes between December and January 2024",
            "Changes in the last",
            "Changes in the past few days",
        ] {
            assert_eq!(extract_temporal_intent(query, Some(start)), None, "{query}");
        }

        // A partial reference day still names the entire day.
        for (query, first) in [
            ("in the past day", "2024-03-11"),
            ("over the last two weeks", "2024-02-27"),
            ("in the last two months", "2024-01-10"),
            ("during the past year", "2023-03-12"),
        ] {
            assert_eq!(
                extract_temporal_intent(query, Some(start + DAY / 2)),
                Some(TemporalIntent::RelativeWindow {
                    start_us: parse_bound(first).expect("first day of window"),
                    end_us: end,
                }),
                "{query}"
            );
            assert_eq!(extract_temporal_intent(query, None), None, "{query}");
        }
    }
}
