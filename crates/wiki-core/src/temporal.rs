//! Temporal metadata parsing and filtering for chronological wikis.
//!
//! Dates and timestamps are normalized to signed UTC microseconds since the
//! Unix epoch (`1970-01-01T00:00:00Z`). Date-only values map to UTC midnight
//! (`00:00:00`), so `--after YYYY-MM-DD` includes everything from the start of
//! that day onward and `--before YYYY-MM-DD` excludes everything from the
//! start of that day onward.

use std::ops::Range;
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
            r"(?:[ \t]*(?P<offset>[Zz]\b|[+-][0-9]{2}:?[0-9]{2}))?)?"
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

/// Reads an ISO timestamp or a spelled-out date in a heading or title.
/// A malformed timestamp must not turn into a midnight event.
pub(crate) fn extract_inline_date(line: &str) -> Option<(String, i64)> {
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
    if !line.contains(|ch: char| ch.is_ascii_digit()) {
        return None;
    }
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
/// timestamp. Only complete phrases in the visible source ranges count.
/// An empty list of ranges keeps the whole body. A month or year stays
/// at that precision. Vague phrases such as "recently" stay unresolved.
pub(crate) fn resolve_relative_dates(
    body: &str,
    anchor_us: i64,
    windows: &[Range<usize>],
    resolved: &mut Vec<ResolvedDate>,
) {
    let Some(anchor) = utc_day(anchor_us) else {
        return;
    };
    let lower = body.to_ascii_lowercase();
    let words = tokenize_words(&lower);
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

/// "Last month" names the whole month for filtering and has no day to
/// display when resolving the same phrase in a passage.
#[derive(Debug, Clone, Copy)]
enum RelativeDate {
    Day(i64),
    Month(i16, u32),
    Year(i16),
}

impl RelativeDate {
    fn label(self) -> Option<String> {
        match self {
            Self::Day(start) => format_date(start),
            Self::Month(year, month) => Some(format!("{year:04}-{month:02}")),
            Self::Year(year) => Some(format!("{year:04}")),
        }
    }

    fn range(self) -> Option<DateRange> {
        match self {
            Self::Day(start) => utc_day(start).map(|_| DateRange::day(start)),
            Self::Month(year, month) => DateRange::month(year, month),
            Self::Year(year) => Some(DateRange {
                start: parse_bound(&format!("{year:04}-01-01")).ok()?,
                end: parse_as_of_bound(&format!("{year:04}-12-31")).ok()?,
            }),
        }
    }
}

/// Shifts a calendar month across year boundaries.
fn shift_month(anchor: DateTime, count: i64) -> Option<(i16, u32)> {
    let months = i64::from(anchor.year()) * 12 + i64::from(anchor.month()) - 1 + count;
    let year = i16::try_from(months.div_euclid(12)).ok()?;
    let month = u32::try_from(months.rem_euclid(12) + 1).ok()?;
    (1..=9999).contains(&year).then_some((year, month))
}

/// Reads one relative phrase and returns its word count and calendar value.
fn relative_date(
    words: &[&str],
    anchor: DateTime,
    anchor_us: i64,
) -> Option<(usize, RelativeDate)> {
    let days = anchor_us.div_euclid(DAY);
    let day = |delta| RelativeDate::Day((days + delta) * DAY);
    let year = i64::from(anchor.year());
    let shift = |count: i64, unit: &str| match unit {
        "day" | "days" => Some(day(count)),
        "week" | "weeks" => Some(day(count * 7)),
        "month" | "months" => {
            let (year, month) = shift_month(anchor, count)?;
            Some(RelativeDate::Month(year, month))
        }
        "year" | "years" => {
            let year = i16::try_from(year + count).ok()?;
            (1..=9999)
                .contains(&year)
                .then_some(RelativeDate::Year(year))
        }
        _ => None,
    };
    match words {
        ["day", "before", "yesterday", ..] => Some((3, day(-2))),
        ["day", "after", "tomorrow", ..] => Some((3, day(2))),
        ["today" | "tonight", ..] => Some((1, day(0))),
        ["yesterday", ..] => Some((1, day(-1))),
        ["tomorrow", ..] => Some((1, day(1))),
        ["this", "morning" | "afternoon" | "evening", ..] => Some((2, day(0))),
        [direction @ ("last" | "next"), unit, ..] => {
            let sign = if *direction == "last" { -1 } else { 1 };
            if let Some(weekday) = parse_weekday(unit) {
                // Sunday is zero. The epoch fell on Thursday. The previous or
                // next occurrence of this same weekday is a full week away.
                let today = (days + 4).rem_euclid(7);
                let distance = (sign * (weekday - today) - 1).rem_euclid(7) + 1;
                Some((2, day(sign * distance)))
            } else {
                Some((2, shift(sign, unit)?))
            }
        }
        ["a", "couple", "of", unit, "ago", ..] => Some((5, shift(-2, unit)?)),
        [number, unit, "ago", ..] => Some((3, shift(-parse_small_count(number)?, unit)?)),
        _ => None,
    }
}

/// Calendar preferences apply only to events eligible at the cutoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemporalIntent {
    /// An event on a specific calendar date.
    OnDate { day_start_us: i64, day_end_us: i64 },
    /// A period starting on a named date ("after" or "since").
    After { start_us: i64 },
    /// A closed calendar interval ("between" or "from ... to").
    Between { start_us: i64, end_us: i64 },
    /// A calendar lookback with a wider start for ranking subject matches.
    RelativeWindow {
        start_us: i64,
        end_us: i64,
        rank_start_us: i64,
    },
}

impl TemporalIntent {
    /// Intersects a calendar lookup's inclusive window with the explicit
    /// half-open event bounds, including when the two ranges do not overlap.
    pub(crate) fn restrict(self, mut time: TimeFilter) -> TimeFilter {
        let (start, end) = match self {
            Self::OnDate {
                day_start_us,
                day_end_us,
            } => (day_start_us, Some(day_end_us)),
            Self::After { start_us } => (start_us, None),
            Self::Between { start_us, end_us }
            | Self::RelativeWindow {
                start_us, end_us, ..
            } => (start_us, Some(end_us)),
        };
        time.after = time.after.max(Some(start));
        if let Some(end) = end {
            time.before = Some(time.before.map_or(end + 1, |before| before.min(end + 1)));
        }
        time
    }
}

/// A query can name both a historical cutoff and a preferred date range.
#[derive(Debug, Default)]
pub(crate) struct TemporalQuery {
    /// The earliest inclusive cutoff implied by the query.
    pub(crate) as_of: Option<i64>,
    /// The window used to rank eligible results.
    pub(crate) intent: Option<TemporalIntent>,
    /// The remaining search terms, if a date expression was removed and
    /// the query still has words to match.
    pub(crate) terms: Option<String>,
}

/// Which temporal expressions the caller asked to interpret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemporalMode {
    /// Only explicit "as of" and "up to" cutoffs.
    AutoAsOf,
    /// All cutoffs and ranking windows.
    Intent,
}

/// Reads each expression once so ranking and matching use the same dates.
/// Relative dates require an explicit reference instant.
pub(crate) fn extract_temporal_intent(
    query: &str,
    mode: TemporalMode,
    reference: Option<i64>,
) -> TemporalQuery {
    let lower = query.to_ascii_lowercase();
    let words: Vec<_> = text::split(&lower).map(date_word).collect();
    let original: Vec<_> = text::split(query).collect();
    let mut parsed = TemporalQuery::default();
    let mut terms = Vec::new();
    let mut start = 0;
    let mut index = 0;
    let deadline = is_deadline(&words);
    while index < words.len() {
        let rest = &words[index..];
        let length = if let Some((length, cutoff)) = cutoff(rest, mode, reference) {
            // Leave a deadline intact without reinterpreting its date on its own.
            if deadline && rest[0] == "by" {
                index += length;
                continue;
            }
            parsed.as_of = Some(parsed.as_of.map_or(cutoff, |old| old.min(cutoff)));
            length
        } else if mode == TemporalMode::Intent
            && let Some((length, intent)) = ranking_window(rest, reference)
        {
            // Neither end of a reversed range is a standalone date.
            if let TemporalIntent::Between { start_us, end_us } = intent
                && start_us > end_us
            {
                index += length;
                continue;
            }
            // "Before the move on ..." admits statements made on the event
            // day. An unrelated "on" in another sentence only affects rank.
            if let TemporalIntent::OnDate { day_end_us, .. } = intent
                && before_event(&original[start..index])
            {
                parsed.as_of = Some(parsed.as_of.map_or(day_end_us, |old| old.min(day_end_us)));
            } else if parsed.intent.is_none() || matches!(intent, TemporalIntent::Between { .. }) {
                parsed.intent = Some(intent);
            }
            length
        } else {
            index += 1;
            continue;
        };
        terms.extend_from_slice(&original[start..index]);
        index += length;
        start = index;
    }
    if start > 0 {
        terms.extend_from_slice(&original[start..]);
        parsed.terms = (!terms.is_empty()).then(|| terms.join(" "));
    }
    parsed
}

/// "By" can describe a future deadline instead of a historical state.
fn is_deadline(words: &[&str]) -> bool {
    const CUES: &[&str] = &[
        "deadline",
        "finish",
        "finished",
        "complete",
        "completed",
        "submit",
        "submitted",
        "due",
    ];
    words.iter().any(|word| CUES.contains(word))
        || words
            .windows(2)
            .any(|pair| matches!(pair, ["aim", "for"] | ["meet", "my"]))
}

/// A date or ordinal may be followed by sentence punctuation.
fn date_word(word: &str) -> &str {
    word.trim_start_matches(['(', '[', '"'])
        .trim_end_matches(['.', ',', '?', '!', ':', ';', ')', ']', '"'])
}

/// A bare "before" excludes the entire named day or month. An inclusive
/// cutoff includes its last microsecond.
fn cutoff(words: &[&str], mode: TemporalMode, reference: Option<i64>) -> Option<(usize, i64)> {
    let rest = match words {
        ["as", "of", rest @ ..] | ["up", "to", rest @ ..] => rest,
        _ if mode == TemporalMode::AutoAsOf => return None,
        ["before", rest @ ..] | ["prior", "to", rest @ ..] => {
            let (count, date) = leading_date(rest, reference)?;
            return Some((words.len() - rest.len() + count, date.start - 1));
        }
        ["by", rest @ ..] => rest,
        _ => return None,
    };
    let (count, date) = leading_date(rest, reference)?;
    Some((words.len() - rest.len() + count, date.end))
}

/// A short event description can include a title such as "Dr. Lee".
fn before_event(prefix: &[&str]) -> bool {
    const ABBREVIATIONS: &[&str] = &[
        "dr", "mr", "mrs", "ms", "st", "mt", "jr", "sr", "vs", "etc", "u.s", "u.k",
    ];
    let mut length = 0;
    for &word in prefix.iter().rev() {
        if word.eq_ignore_ascii_case("before") {
            return length > 0;
        }
        length += word.len() + usize::from(length > 0);
        if length > 48 || word.ends_with(['?', '!', ';']) {
            return false;
        }
        if let Some(abbrev) = word.strip_suffix('.')
            && abbrev.len() > 1
        {
            let lower = abbrev.to_ascii_lowercase();
            if parse_month_name(&lower).is_none() && !ABBREVIATIONS.contains(&lower.as_str()) {
                return false;
            }
        }
    }
    false
}

/// Reads a calendar preference and the number of words it spans.
fn ranking_window(words: &[&str], reference: Option<i64>) -> Option<(usize, TemporalIntent)> {
    match words {
        ["between", rest @ ..] => between(rest, "and", reference),
        ["from", rest @ ..] => between(rest, "to", reference),
        ["after" | "since", rest @ ..] => {
            let (count, date) = leading_date(rest, reference)?;
            Some((
                1 + count,
                TemporalIntent::After {
                    start_us: date.start,
                },
            ))
        }
        _ => {
            if let Some(window) = reference.and_then(|date| extract_relative_window(words, date)) {
                return Some(window);
            }
            let rest = words.strip_prefix(&["on"]).unwrap_or(words);
            let (count, date) = leading_date(rest, reference)?;
            Some((
                words.len() - rest.len() + count,
                TemporalIntent::OnDate {
                    day_start_us: date.start,
                    day_end_us: date.end,
                },
            ))
        }
    }
}

/// In "February and November 2031" the first month takes its year from
/// the second. Both endpoints have to be adjacent to the separator.
fn between(
    words: &[&str],
    separator: &str,
    reference: Option<i64>,
) -> Option<(usize, TemporalIntent)> {
    let (count, start) = if let Some((count, date)) = leading_date(words, reference) {
        (count, Some(date.start))
    } else {
        (1, None)
    };
    if words.get(count) != Some(&separator) {
        return None;
    }
    let (last, end) = leading_date(&words[count + 1..], reference)?;
    let start = match start {
        Some(start) => start,
        None => DateRange::month(utc_day(end.start)?.year(), parse_month_name(words[0])?)?.start,
    };
    Some((
        2 + count + last,
        TemporalIntent::Between {
            start_us: start,
            end_us: end.end,
        },
    ))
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

/// Reads a date at the start of the phrase and counts the words it used.
fn leading_date(words: &[&str], reference: Option<i64>) -> Option<(usize, DateRange)> {
    let first = *words.first()?;
    if first.len() >= 10 && first.as_bytes()[..4].iter().all(u8::is_ascii_digit) {
        let separate_time = first.len() == 10
            && words.get(1).is_some_and(|time| {
                matches!(time.as_bytes(), [b'0'..=b'9', b'0'..=b'9', b':', ..])
            });
        if first.len() == 10 && !separate_time {
            return Some((1, parse_range(first).ok()?));
        }
        let mut count = 1 + usize::from(separate_time);
        if let Some(&zone) = words.get(count)
            && (zone == "z" || starts_offset(zone))
        {
            count += 1;
        }
        return Some((count, parse_range(&words[..count].join(" ")).ok()?));
    }
    let skip = usize::from(first == "the");
    let rest = &words[skip..];
    if let [first, second, ..] = rest
        && let Some(month) = parse_month_name(first)
        && let Some(year) = parse_year_number(second)
    {
        return Some((2 + skip, DateRange::month(year, month)?));
    }
    if let Some((count, date)) = english_day(rest) {
        return Some((count + skip, date));
    }
    let reference = reference?;
    let (count, date) = relative_date(rest, utc_day(reference)?, reference)?;
    Some((count + skip, date.range()?))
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
    let start = parse_bound(&format!("{year:04}-{month:02}-{day:02}")).ok()?;
    Some((count, DateRange::day(start)))
}

/// Resolves relative lookback windows against `--reference-date`. The
/// three-day margin keeps the ranking boost across changes in month length.
fn extract_relative_window(words: &[&str], reference: i64) -> Option<(usize, TemporalIntent)> {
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
    let (count, unit) = match parse_small_count(rest.first()?) {
        Some(n) => (n, 1),
        None => (1, 0),
    };
    let (days, months) = match *rest.get(unit)? {
        "day" | "days" => (count, 0),
        "week" | "weeks" => (count * 7, 0),
        "month" | "months" => (count * 31, count),
        "year" | "years" => (count * 366, count * 12),
        _ => return None,
    };
    let ref_days = reference.div_euclid(DAY);
    let rank_start_us = (ref_days - days - 3).checked_mul(DAY)?;
    let start_us = if months == 0 {
        (ref_days - days).checked_mul(DAY)?
    } else {
        // March 31 looks back to the last day of February.
        let anchor = utc_day(reference)?;
        let (year, month) = shift_month(anchor, -months)?;
        let range = DateRange::month(year, month)?;
        let same_day = range.start + (i64::from(anchor.day()) - 1) * DAY;
        same_day.min(range.end + 1 - DAY)
    };
    let end_us = (ref_days + 1).checked_mul(DAY)?.checked_sub(1)?;
    Some((
        words.len() - rest.len() + unit + 1,
        TemporalIntent::RelativeWindow {
            start_us,
            end_us,
            rank_start_us,
        },
    ))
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
