//! Temporal metadata parsing and filtering for chronological wikis.
//!
//! Dates and timestamps are normalized to signed UTC microseconds since the
//! Unix epoch (`1970-01-01T00:00:00Z`). Date-only values map to UTC midnight
//! (`00:00:00`), so `--after YYYY-MM-DD` includes everything from the start of
//! that day onward and `--before YYYY-MM-DD` excludes everything from the
//! start of that day onward.

use std::fmt;

use wiki_format::Frontmatter;
use wiki_pytext::text;
use wiki_pytext::unicode;

/// Microseconds in one second.
const MICROS_PER_SECOND: i64 = 1_000_000;

/// Seconds in one calendar day.
const SECONDS_PER_DAY: i64 = 86_400;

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
    pub const fn matches(self, event_us: Option<i64>) -> bool {
        if self.is_empty() {
            return true;
        }
        let Some(timestamp) = event_us else {
            return false;
        };
        if let Some(after) = self.after
            && timestamp < after
        {
            return false;
        }
        if let Some(before) = self.before
            && timestamp >= before
        {
            return false;
        }
        true
    }
}

/// The parsed temporal fields of a page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageDates {
    /// Normalized display date (`YYYY-MM-DD`) for the page's primary event.
    pub event_date: Option<String>,
    /// Primary event timestamp in UTC microseconds.
    pub event_at: Option<i64>,
    /// Document `created` timestamp in UTC microseconds, when parseable.
    pub created_at: Option<i64>,
    /// Document `updated` timestamp in UTC microseconds, when parseable.
    pub updated_at: Option<i64>,
}

/// Why a date or timestamp argument could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseDateError {
    /// The input that failed to parse.
    pub input: String,
}

impl fmt::Display for ParseDateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Invalid date or timestamp {:?} (expected YYYY-MM-DD or YYYY-MM-DDTHH:MM:SS[Z|±HH:MM]).",
            self.input
        )
    }
}

impl std::error::Error for ParseDateError {}

/// Parses a CLI temporal bound (`YYYY-MM-DD` or ISO-8601 timestamp) into UTC
/// microseconds since the Unix epoch.
///
/// # Errors
///
/// Returns [`ParseDateError`] when `input` is not a valid calendar date or
/// ISO-8601 timestamp.
pub fn parse_bound(input: &str) -> Result<i64, ParseDateError> {
    parse_timestamp(input)
        .map(|(_, micros)| micros)
        .ok_or_else(|| ParseDateError {
            input: input.to_owned(),
        })
}

/// Parses an `--as-of` snapshot instant.
///
/// Date-only inputs (`YYYY-MM-DD`) include the entire calendar day
/// (`23:59:59.999999` UTC); explicit timestamps use their exact instant.
///
/// # Errors
///
/// Returns [`ParseDateError`] when `input` is not a valid calendar date or
/// ISO-8601 timestamp.
pub fn parse_as_of_bound(input: &str) -> Result<i64, ParseDateError> {
    let trimmed = text::strip(text::strip(input).trim_matches(|ch| matches!(ch, '\'' | '"')));
    let (_, micros) = parse_timestamp(trimmed).ok_or_else(|| ParseDateError {
        input: input.to_owned(),
    })?;
    if trimmed.len() == 10 {
        let day_micros = SECONDS_PER_DAY * MICROS_PER_SECOND;
        Ok(micros.saturating_add(day_micros - 1))
    } else {
        Ok(micros)
    }
}

/// Parses an ISO-8601 date (`YYYY-MM-DD`, `YYYY/MM/DD`) or datetime string
/// into `(normalized_date, utc_microseconds)`.
#[must_use]
pub fn parse_timestamp(raw: &str) -> Option<(String, i64)> {
    let trimmed = text::strip(text::strip(raw).trim_matches(|ch| matches!(ch, '\'' | '"')));
    if trimmed.len() < 10 {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let sep = bytes[4];
    if !matches!(sep, b'-' | b'/') || bytes[7] != sep {
        return None;
    }
    let year: i32 = trimmed.get(0..4)?.parse().ok()?;
    let month: u32 = trimmed.get(5..7)?.parse().ok()?;
    let day: u32 = trimmed.get(8..10)?.parse().ok()?;
    if !is_valid_date(year, month, day) {
        return None;
    }
    let date_str = format!("{year:04}-{month:02}-{day:02}");
    let rest = &trimmed[10..];
    if rest.is_empty() {
        let days = days_from_civil(year, month, day);
        let micros = days
            .checked_mul(SECONDS_PER_DAY)?
            .checked_mul(MICROS_PER_SECOND)?;
        return Some((date_str, micros));
    }

    let first = *rest.as_bytes().first()?;
    if !matches!(first, b'T' | b't' | b' ') {
        return None;
    }
    let time_part = &rest[1..];
    // Minimum time is HH:MM (5 bytes).
    if time_part.len() < 5 || time_part.as_bytes()[2] != b':' {
        return None;
    }
    let hour: u32 = time_part.get(0..2)?.parse().ok()?;
    let minute: u32 = time_part.get(3..5)?.parse().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    let mut cursor = 5_usize;
    let mut second = 0_u32;
    let mut sub_micros = 0_i64;
    if time_part.as_bytes().get(cursor) == Some(&b':') {
        cursor += 1;
        second = time_part.get(cursor..cursor + 2)?.parse().ok()?;
        if second > 59 {
            return None;
        }
        cursor += 2;
        if time_part.as_bytes().get(cursor) == Some(&b'.') {
            cursor += 1;
            let frac_start = cursor;
            while cursor < time_part.len() && time_part.as_bytes()[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor == frac_start {
                return None;
            }
            let frac = &time_part[frac_start..cursor];
            let mut scaled = 0_i64;
            let mut factor = 100_000_i64;
            for byte in frac.bytes().take(6) {
                scaled += i64::from(byte - b'0') * factor;
                factor /= 10;
            }
            sub_micros = scaled;
        }
    }

    let tz = &time_part[cursor..];
    let offset_seconds = parse_tz_offset(tz)?;

    let days = days_from_civil(year, month, day);
    let secs_of_day = i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second);
    let utc_secs = days
        .checked_mul(SECONDS_PER_DAY)?
        .checked_add(secs_of_day)?
        .checked_sub(offset_seconds)?;
    let micros = utc_secs
        .checked_mul(MICROS_PER_SECOND)?
        .checked_add(sub_micros)?;
    Some((date_str, micros))
}

/// Extracts the first `YYYY-MM-DD` or `YYYY/MM/DD` date token (optionally
/// followed by `THH:MM:SS` or ` HH:MM`) from a Markdown heading or title line.
#[must_use]
pub fn extract_inline_date(text_line: &str) -> Option<(String, i64)> {
    let bytes = text_line.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    for start in 0..=bytes.len() - 10 {
        if !bytes[start].is_ascii_digit() {
            continue;
        }
        if start > 0 && bytes[start - 1].is_ascii_digit() {
            continue;
        }
        let sep = bytes[start + 4];
        if !matches!(sep, b'-' | b'/') || bytes[start + 7] != sep {
            continue;
        }
        if !bytes[start..start + 4].iter().all(u8::is_ascii_digit)
            || !bytes[start + 5..start + 7].iter().all(u8::is_ascii_digit)
            || !bytes[start + 8..start + 10].iter().all(u8::is_ascii_digit)
        {
            continue;
        }
        if start + 10 < bytes.len() && bytes[start + 10].is_ascii_digit() {
            continue;
        }
        // Check if a timestamp immediately follows the date (e.g. `2023-03-17T14:30:00Z`
        // or `2023/03/17 (Fri) 14:30` -> fall back to date if non-ISO suffix).
        let candidate_end = find_timestamp_end(text_line, start);
        if let Some(parsed) = parse_timestamp(&text_line[start..candidate_end]) {
            return Some(parsed);
        }
        if let Some(parsed) = parse_timestamp(&text_line[start..start + 10]) {
            return Some(parsed);
        }
    }
    // Fallback for explicit English calendar dates in headings (e.g. "May 8, 2023"
    // or "8 May, 2023") only when a month name and 4-digit year both appear.
    let mut prev_alnum = false;
    for (idx, ch) in text_line.char_indices() {
        let is_alnum = ch.is_ascii_alphanumeric();
        if is_alnum && !prev_alnum {
            let tail = &text_line[idx..];
            let starts_month_or_day = ch.is_ascii_digit()
                || (tail.len() >= 3
                    && parse_month_name(
                        &tail
                            .split(|c: char| !c.is_ascii_alphabetic())
                            .next()
                            .unwrap_or("")
                            .to_ascii_lowercase(),
                    )
                    .is_some());
            if starts_month_or_day
                && let Some(date_str) = parse_leading_calendar_date(tail)
                && date_str.len() == 10
                && let Ok(ts) = parse_bound(&date_str)
            {
                return Some((date_str, ts));
            }
        }
        prev_alnum = is_alnum;
    }
    None
}

/// Extracts structured temporal metadata from optional frontmatter and a
/// fallback title string.
///
/// Event-time precedence: `event_at` → `event_date` → `session_date` → `date`
/// → inline date embedded in `title`. `created` and `updated` are parsed into
/// their dedicated fields and never overwrite an explicit event date.
#[must_use]
pub fn extract_page_dates(frontmatter: Option<&Frontmatter>, title: &str) -> PageDates {
    let mut dates = PageDates::default();
    if let Some(fm) = frontmatter {
        for key in ["event_at", "event_date", "session_date", "date"] {
            if let Ok(Some(value)) = fm.read_field(key)
                && let Some((date_str, micros)) =
                    parse_timestamp(&value).or_else(|| extract_inline_date(&value))
            {
                dates.event_date = Some(date_str);
                dates.event_at = Some(micros);
                break;
            }
        }
        if let Ok(Some(created)) = fm.read_field("created")
            && let Some((_, micros)) =
                parse_timestamp(&created).or_else(|| extract_inline_date(&created))
        {
            dates.created_at = Some(micros);
        }
        if let Ok(Some(updated)) = fm.read_field("updated")
            && let Some((_, micros)) =
                parse_timestamp(&updated).or_else(|| extract_inline_date(&updated))
        {
            dates.updated_at = Some(micros);
        }
    }
    if dates.event_at.is_none()
        && let Some((date_str, micros)) = extract_inline_date(title)
    {
        dates.event_date = Some(date_str);
        dates.event_at = Some(micros);
    }
    dates
}

/// Finds the end byte offset of a contiguous ISO-8601 timestamp starting at
/// `start` inside `source`.
fn find_timestamp_end(source: &str, start: usize) -> usize {
    let bytes = source.as_bytes();
    let mut end = start + 10;
    if end < bytes.len() && matches!(bytes[end], b'T' | b't' | b' ') {
        let mut cursor = end + 1;
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_digit()
                || matches!(bytes[cursor], b':' | b'.' | b'+' | b'-' | b'Z' | b'z'))
        {
            cursor += 1;
        }
        if cursor > end + 1 {
            end = cursor;
        }
    }
    end
}

/// Parses an optional ISO-8601 timezone suffix (`""`, `"Z"`, `"z"`, `±HH:MM`,
/// `±HHMM`) into signed offset seconds from UTC.
fn parse_tz_offset(tz: &str) -> Option<i64> {
    if tz.is_empty() || tz == "Z" || tz == "z" {
        return Some(0);
    }
    let bytes = tz.as_bytes();
    let sign = match *bytes.first()? {
        b'+' => 1_i64,
        b'-' => -1_i64,
        _ => return None,
    };
    let rest = &tz[1..];
    if !rest.is_ascii() {
        return None;
    }
    let (hours, minutes): (u32, u32) = if rest.len() == 5 && rest.as_bytes()[2] == b':' {
        (rest[0..2].parse().ok()?, rest[3..5].parse().ok()?)
    } else if rest.len() == 4 {
        (rest[0..2].parse().ok()?, rest[2..4].parse().ok()?)
    } else {
        return None;
    };
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(sign * (i64::from(hours) * 3_600 + i64::from(minutes) * 60))
}

/// Returns whether `(year, month, day)` is a valid proleptic Gregorian date
/// within `1..=9999`.
const fn is_valid_date(year: i32, month: u32, day: u32) -> bool {
    if year < 1 || year > 9999 || month < 1 || month > 12 || day < 1 {
        return false;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    };
    day <= max_day
}

/// Returns whether `year` is a Gregorian leap year.
const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Howard Hinnant's proleptic Gregorian days-since-Unix-epoch (`1970-01-01`).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's inverse conversion from days-since-Unix-epoch (`1970-01-01`)
/// to proleptic Gregorian `(year, month, day)`.
#[must_use]
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    (
        i32::try_from(year).unwrap_or(1970),
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// A deterministic relative temporal phrase resolved against its passage's own
/// anchor timestamp (never mutating the verbatim source text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDate {
    /// Matched relative phrase from the passage text (normalized spaces).
    pub phrase: String,
    /// Resolved ISO date (`YYYY-MM-DD`), month (`YYYY-MM`), or year (`YYYY`).
    pub date: String,
}

/// Resolves unambiguous relative temporal phrases inside `body` strictly
/// against `anchor_us` (UTC microseconds of the enclosing session/passage).
///
/// Preserves calendar granularity: day/week/weekday phrases resolve to
/// `YYYY-MM-DD`, month phrases resolve to `YYYY-MM`, and year phrases resolve
/// to `YYYY`. Vague phrases (`"recently"`, `"earlier"`) are intentionally left
/// unresolved.
#[must_use]
pub fn resolve_relative_dates(body: &str, anchor_us: i64) -> Vec<ResolvedDate> {
    let anchor_days = anchor_us.div_euclid(SECONDS_PER_DAY * MICROS_PER_SECOND);
    let (ay, am, _ad) = civil_from_days(anchor_days);
    // 1970-01-01 was Thursday (4); Sunday = 0 .. Saturday = 6.
    let anchor_wday = (anchor_days + 4).rem_euclid(7);

    // Tokenize into lowercase ASCII word tokens while preserving original slice bounds.
    let tokens = tokenize_ascii_words(body);
    let mut resolved: Vec<ResolvedDate> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    let mut push = |phrase: String, date: String| {
        if resolved.len() >= 12 {
            return;
        }
        let key = (phrase.to_ascii_lowercase(), date.clone());
        if seen.insert(key) {
            resolved.push(ResolvedDate { phrase, date });
        }
    };

    let format_day = |d: i64| -> String {
        let (y, m, day) = civil_from_days(d);
        format!("{y:04}-{m:02}-{day:02}")
    };

    let shift_months = |delta: i32| -> String {
        let total = ay * 12 + i32::try_from(am).unwrap_or(1) - 1 + delta;
        let y = total.div_euclid(12);
        let m = total.rem_euclid(12) + 1;
        format!("{y:04}-{m:02}")
    };

    let mut idx = 0_usize;
    while idx < tokens.len() {
        let w = tokens[idx].as_str();
        if w.is_empty() || w == "-" {
            idx += 1;
            continue;
        }
        // Check `day before yesterday` (-2d) and `day after tomorrow` (+2d) first.
        if w == "day" && idx + 2 < tokens.len() {
            if tokens[idx + 1] == "before" && tokens[idx + 2] == "yesterday" {
                push(
                    "day before yesterday".to_owned(),
                    format_day(anchor_days - 2),
                );
                idx += 3;
                continue;
            }
            if tokens[idx + 1] == "after" && tokens[idx + 2] == "tomorrow" {
                push("day after tomorrow".to_owned(), format_day(anchor_days + 2));
                idx += 3;
                continue;
            }
        }
        match w {
            "today" => {
                push("today".to_owned(), format_day(anchor_days));
                idx += 1;
                continue;
            }
            "tonight" => {
                push("tonight".to_owned(), format_day(anchor_days));
                idx += 1;
                continue;
            }
            "this"
                if idx + 1 < tokens.len()
                    && matches!(
                        tokens[idx + 1].as_str(),
                        "morning" | "afternoon" | "evening"
                    ) =>
            {
                let part = tokens[idx + 1].as_str();
                push(format!("this {part}"), format_day(anchor_days));
                idx += 2;
                continue;
            }
            "yesterday" => {
                push("yesterday".to_owned(), format_day(anchor_days - 1));
                idx += 1;
                continue;
            }
            "tomorrow" => {
                push("tomorrow".to_owned(), format_day(anchor_days + 1));
                idx += 1;
                continue;
            }
            "last" | "next"
                if idx + 1 < tokens.len()
                    && !tokens[idx + 1].is_empty()
                    && tokens[idx + 1] != "-" =>
            {
                let sign: i64 = if w == "last" { -1 } else { 1 };
                let unit = tokens[idx + 1].as_str();
                if unit == "week" {
                    push(format!("{w} week"), format_day(anchor_days + sign * 7));
                    idx += 2;
                    continue;
                }
                if unit == "month" {
                    push(
                        format!("{w} month"),
                        shift_months(if sign < 0 { -1 } else { 1 }),
                    );
                    idx += 2;
                    continue;
                }
                if unit == "year" {
                    let y = ay + if sign < 0 { -1 } else { 1 };
                    push(format!("{w} year"), format!("{y:04}"));
                    idx += 2;
                    continue;
                }
                if let Some(target_wday) = parse_weekday(unit) {
                    if w == "last" {
                        let mut diff = (anchor_wday - target_wday).rem_euclid(7);
                        if diff == 0 {
                            diff = 7;
                        }
                        push(format!("last {unit}"), format_day(anchor_days - diff));
                    } else {
                        let mut diff = (target_wday - anchor_wday).rem_euclid(7);
                        if diff == 0 {
                            diff = 7;
                        }
                        push(format!("next {unit}"), format_day(anchor_days + diff));
                    }
                    idx += 2;
                    continue;
                }
            }
            _ => {}
        }

        // Pattern: `<N> <unit> ago` or `a/an <unit> ago` or `a couple of <unit> ago`.
        if idx + 2 < tokens.len() {
            if w == "a"
                && idx + 4 < tokens.len()
                && tokens[idx + 1] == "couple"
                && tokens[idx + 2] == "of"
                && !tokens[idx + 3].is_empty()
                && tokens[idx + 4] == "ago"
                && let Some(date) =
                    apply_relative_ago(2, &tokens[idx + 3], anchor_days, ay, &shift_months)
            {
                push(format!("a couple of {} ago", tokens[idx + 3]), date);
                idx += 5;
                continue;
            }
            let preceded_by_range = idx >= 2
                && matches!(tokens[idx - 1].as_str(), "-" | "to" | "or")
                && parse_small_count(&tokens[idx - 2]).is_some();
            if !preceded_by_range
                && !tokens[idx + 1].is_empty()
                && tokens[idx + 1] != "-"
                && tokens[idx + 2] == "ago"
                && let Some(n) = parse_small_count(w)
                && let Some(date) =
                    apply_relative_ago(n, &tokens[idx + 1], anchor_days, ay, &shift_months)
            {
                push(format!("{w} {} ago", tokens[idx + 1]), date);
                idx += 3;
                continue;
            }
        }
        idx += 1;
    }

    resolved
}

/// Extracts an unambiguous explicit historical point-in-time cutoff date from
/// natural-language queries such as `"What was my job as of September 15, 2035?"`
/// or `"status up to 2024-03-10"`.
///
/// Only triggers on explicit point-in-time snapshot cues (`"as of "`, `"up to "`)
/// so deadline, interval, and retrospective questions (`"finished by April 15"`,
/// `"lived in Boston until May 2023"`) are never falsely over-filtered.
#[must_use]
pub fn extract_explicit_as_of(query: &str) -> Option<(String, i64)> {
    let lower = query.to_ascii_lowercase();
    for cue in ["as of ", "up to "] {
        let mut search_from = 0_usize;
        while let Some(pos) = lower[search_from..].find(cue) {
            let abs = search_from + pos;
            let boundary_ok = abs == 0 || !lower.as_bytes()[abs - 1].is_ascii_alphanumeric();
            let after_cue = abs + cue.len();
            if boundary_ok
                && let Some(date_str) = parse_leading_calendar_date(&query[after_cue..])
                && let Ok(micros) = parse_as_of_bound(&date_str)
            {
                return Some((date_str, micros));
            }
            search_from = after_cue;
        }
    }
    None
}

/// Structured temporal query intent parsed by `--temporal-intent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemporalIntent {
    /// Point-in-time historical state (`as of <date>`, `up to <date>`, or
    /// non-deadline state `by <date>`): hard inclusive cutoff (`<= cutoff_us`)
    /// with recency preference among eligible chunks.
    StateAsOf {
        /// Normalized ISO date (`YYYY-MM-DD`).
        date: String,
        /// Inclusive end-of-day UTC microsecond bound.
        cutoff_us: i64,
    },
    /// Historical state prior to an explicit date (`before <date>`,
    /// `prior to <date>`, or `before <event> on <date>`).
    Before {
        /// Normalized ISO date (`YYYY-MM-DD`).
        date: String,
        /// Start-of-day UTC microsecond bound (`00:00:00`).
        day_start_us: i64,
        /// End-of-day UTC microsecond bound (`23:59:59.999999`).
        day_end_us: i64,
        /// When `true` (e.g., `"before the layoff on 2031-02-01"`), allow the
        /// anchor day itself so statements uttered during the transition
        /// session are preserved while blocking later sessions.
        allow_anchor_day: bool,
    },
    /// Event or dialogue occurring on a specific calendar date (`on <date>`).
    OnDate {
        /// Normalized ISO date (`YYYY-MM-DD`).
        date: String,
        /// Start-of-day UTC microsecond bound (`00:00:00`).
        day_start_us: i64,
        /// End-of-day UTC microsecond bound (`23:59:59.999999`).
        day_end_us: i64,
    },
    /// State transition or period following an explicit date (`after <date>`,
    /// `since <date>`).
    After {
        /// Normalized ISO date (`YYYY-MM-DD`).
        date: String,
        /// Start-of-day UTC microsecond bound (`00:00:00`).
        start_us: i64,
    },
    /// Dual-endpoint calendar interval (`between <date1> and <date2>`,
    /// `from <date1> to <date2>`).
    Between {
        /// Normalized start ISO date (`YYYY-MM-DD`).
        start_date: String,
        /// Normalized end ISO date (`YYYY-MM-DD`).
        end_date: String,
        /// Inclusive start-of-day UTC microsecond bound.
        start_us: i64,
        /// Inclusive end-of-day UTC microsecond bound.
        end_us: i64,
    },
    /// Relative lookback window resolved against `--reference-date`
    /// (`in the last/past <N> days/weeks/months/year`).
    RelativeWindow {
        /// Padded start ISO date (`YYYY-MM-DD`).
        start_date: String,
        /// Inclusive padded start UTC microsecond bound.
        start_us: i64,
        /// Inclusive end UTC microsecond bound (end of reference day).
        end_us: i64,
    },
}

/// Parses an opt-in multi-mode temporal query plan (`--temporal-intent`) from
/// `query` and optional `reference_date_us` (`--reference-date`).
#[must_use]
pub fn extract_temporal_intent(
    query: &str,
    reference_date_us: Option<i64>,
) -> Option<TemporalIntent> {
    let lower = query.to_ascii_lowercase();

    // 1. Dual-endpoint intervals (`between <d1> and <d2>`, `from <d1> to <d2>`).
    if let Some(intent) = extract_between_intent(query, &lower) {
        return Some(intent);
    }

    // 2. Explicit snapshot cutoffs (`as of <date>`, `up to <date>`).
    if let Some((date, cutoff_us)) = extract_explicit_as_of(query) {
        return Some(TemporalIntent::StateAsOf { date, cutoff_us });
    }

    // 3. Prior-state cutoffs (`before <date>`, `prior to <date>`, or
    //    `before <short event phrase> on <date>`).
    if let Some(intent) = extract_before_intent(query, &lower) {
        return Some(intent);
    }

    // 4. Historical state `by <date>`, explicitly guarding deadline questions
    //    (`deadline`, `finish by`, `complete by`, `submit by`, `due by`, `aim for ... by`).
    //    Checked before `on <date>` so `"promotion on Apr 25 ... by Jun 15"` enforces the cutoff.
    if !is_deadline_query(&lower)
        && let Some((date, _, day_end_us)) = find_cue_date(query, &lower, &["by "])
    {
        return Some(TemporalIntent::StateAsOf {
            date,
            cutoff_us: day_end_us,
        });
    }

    // 5. Specific calendar day (`on <date>`).
    if let Some((date, day_start_us, day_end_us)) = find_cue_date(query, &lower, &["on "]) {
        return Some(TemporalIntent::OnDate {
            date,
            day_start_us,
            day_end_us,
        });
    }

    // 6. Post-date transitions (`after <date>`, `since <date>`).
    if let Some((date, start_us, _)) = find_cue_date(query, &lower, &["after ", "since "]) {
        return Some(TemporalIntent::After { date, start_us });
    }

    // 7. Relative lookback window anchored at `--reference-date`.
    if let Some(ref_us) = reference_date_us
        && let Some(intent) = extract_relative_window(&lower, ref_us)
    {
        return Some(intent);
    }

    None
}

/// Returns whether `lower` asks about a future/planned deadline rather than a
/// historical state cutoff.
fn is_deadline_query(lower: &str) -> bool {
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
    DEADLINE_CUES.iter().any(|cue| lower.contains(cue))
}

/// Finds the first calendar date immediately following one of `cues` at a word
/// boundary, returning `(YYYY-MM-DD, day_start_us, day_end_us)`.
fn find_cue_date(query: &str, lower: &str, cues: &[&str]) -> Option<(String, i64, i64)> {
    for cue in cues {
        let mut search_from = 0_usize;
        while let Some(pos) = lower[search_from..].find(cue) {
            let abs = search_from + pos;
            let boundary_ok = abs == 0 || !lower.as_bytes()[abs - 1].is_ascii_alphanumeric();
            let after_cue = abs + cue.len();
            if boundary_ok
                && let Some(date_str) = parse_leading_calendar_date(&query[after_cue..])
                && let Ok(day_start) = parse_bound(&date_str)
                && let Ok(day_end) = parse_as_of_bound(&date_str)
            {
                return Some((date_str, day_start, day_end));
            }
            search_from = after_cue;
        }
    }
    None
}

/// Extracts `before <date>`, `prior to <date>`, or `before <short phrase> on <date>`.
fn extract_before_intent(query: &str, lower: &str) -> Option<TemporalIntent> {
    if let Some((date, day_start_us, day_end_us)) =
        find_cue_date(query, lower, &["before ", "prior to "])
    {
        return Some(TemporalIntent::Before {
            date,
            day_start_us,
            day_end_us,
            allow_anchor_day: false,
        });
    }
    // Check `before <short event phrase> on <date>` (e.g., "before the layoff on 2031-02-01").
    let mut search_from = 0_usize;
    while let Some(pos) = lower[search_from..].find("before ") {
        let abs = search_from + pos;
        let boundary_ok = abs == 0 || !lower.as_bytes()[abs - 1].is_ascii_alphanumeric();
        let after_before = abs + "before ".len();
        if boundary_ok {
            let window_end = lower.floor_char_boundary((after_before + 48).min(lower.len()));
            let raw_window = &lower[after_before..window_end];
            let sent_end = first_sentence_boundary(raw_window);
            let window = &raw_window[..sent_end];
            let mut on_from = 0_usize;
            while let Some(on_rel) = window[on_from..].find(" on ") {
                let abs_on = on_from + on_rel;
                let date_start = after_before + abs_on + " on ".len();
                if let Some(date_str) = parse_leading_calendar_date(&query[date_start..])
                    && let Ok(day_start_us) = parse_bound(&date_str)
                    && let Ok(day_end_us) = parse_as_of_bound(&date_str)
                {
                    return Some(TemporalIntent::Before {
                        date: date_str,
                        day_start_us,
                        day_end_us,
                        allow_anchor_day: true,
                    });
                }
                on_from = abs_on + " on ".len();
            }
        }
        search_from = after_before;
    }
    None
}

/// Returns the byte index of the first sentence boundary in `window`, ignoring
/// periods after common English title/month/initial abbreviations (`dr.`,
/// `st.`, `jan.`, `u.s.`).
fn first_sentence_boundary(window: &str) -> usize {
    const ABBREVS: &[&str] = &[
        "dr", "mr", "mrs", "ms", "st", "mt", "jr", "sr", "vs", "etc", "jan", "feb", "mar", "apr",
        "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "u.s", "u.k",
    ];
    for (idx, ch) in window.char_indices() {
        if matches!(ch, '?' | '!' | ';' | '\n') {
            return idx;
        }
        if ch == '.' {
            let next_ok = window[idx + 1..]
                .chars()
                .next()
                .is_none_or(|n| unicode::WHITESPACE.contains(n));
            if !next_ok {
                continue;
            }
            let before = text::rstrip(&window[..idx]);
            let word = before
                .rsplit(|c: char| !unicode::ALNUM.contains(c) && c != '.')
                .next()
                .unwrap_or("");
            if word.len() == 1 || ABBREVS.contains(&word) {
                continue;
            }
            return idx;
        }
    }
    window.len()
}

/// Extracts `between <date1> and <date2>`, `between <month1> and <month2> <year>`,
/// or `from <date1> to <date2>`.
fn extract_between_intent(query: &str, lower: &str) -> Option<TemporalIntent> {
    for (lead, sep) in [("between ", " and "), ("from ", " to ")] {
        let mut search_from = 0_usize;
        while let Some(pos) = lower[search_from..].find(lead) {
            let abs = search_from + pos;
            let boundary_ok = abs == 0 || !lower.as_bytes()[abs - 1].is_ascii_alphanumeric();
            let after_lead = abs + lead.len();
            if boundary_ok {
                let tail_lower = &lower[after_lead..];
                let tail_orig = &query[after_lead..];
                if let Some(sep_pos) = tail_lower.find(sep) {
                    let left_str = text::strip(&tail_orig[..sep_pos]);
                    let right_str = &tail_orig[sep_pos + sep.len()..];
                    // Case A: Both sides are full calendar dates.
                    if let Some(d1) = parse_leading_calendar_date_start(left_str)
                        && let Some(d2) = parse_leading_calendar_date(right_str)
                        && let Ok(s_us) = parse_bound(&d1)
                        && let Ok(e_us) = parse_as_of_bound(&d2)
                        && s_us <= e_us
                    {
                        return Some(TemporalIntent::Between {
                            start_date: d1,
                            end_date: d2,
                            start_us: s_us,
                            end_us: e_us,
                        });
                    }
                    // Case B: `between February and November 2031` (shared year on right).
                    let left_clean = left_str.trim_matches('.').to_ascii_lowercase();
                    if let Some(m1) = parse_month_name(&left_clean)
                        && let Some(d2) = parse_leading_calendar_date(right_str)
                        && let Some(year_str) = d2.get(..4)
                        && let Ok(year) = year_str.parse::<i32>()
                        && is_valid_date(year, m1, 1)
                    {
                        let d1 = format!("{year:04}-{m1:02}-01");
                        if let Ok(s_us) = parse_bound(&d1)
                            && let Ok(e_us) = parse_as_of_bound(&d2)
                            && s_us <= e_us
                        {
                            return Some(TemporalIntent::Between {
                                start_date: d1,
                                end_date: d2,
                                start_us: s_us,
                                end_us: e_us,
                            });
                        }
                    }
                }
            }
            search_from = after_lead;
        }
    }
    None
}

/// Like [`parse_leading_calendar_date`], except `Month YYYY` maps to the
/// **first** day of the month (`YYYY-MM-01`) for range start bounds.
fn parse_leading_calendar_date_start(input: &str) -> Option<String> {
    let trimmed =
        input.trim_start_matches(|ch: char| unicode::WHITESPACE.contains(ch) || ch == ',');
    let words: Vec<String> = trimmed
        .split(|ch: char| {
            unicode::WHITESPACE.contains(ch) || matches!(ch, ',' | '?' | '!' | ';' | '(' | ')')
        })
        .map(|w| w.trim_matches('.').to_ascii_lowercase())
        .filter(|w| !w.is_empty() && w != "the" && w != "of")
        .take(5)
        .collect();
    if words.len() >= 2
        && let Some(month) = parse_month_name(&words[0])
        && let Some(year) = parse_year_number(&words[1])
        && is_valid_date(year, month, 1)
    {
        return Some(format!("{year:04}-{month:02}-01"));
    }
    parse_leading_calendar_date(input)
}

/// Extracts relative lookback windows (`in the last two months`, `during the past month`,
/// `over the past 14 days`) anchored at `reference_date_us`, padded by 3 days to
/// avoid boundary truncation across month lengths and time zones.
fn extract_relative_window(lower: &str, reference_date_us: i64) -> Option<TemporalIntent> {
    let tokens = tokenize_ascii_words(lower);
    let ref_days = reference_date_us.div_euclid(SECONDS_PER_DAY * MICROS_PER_SECOND);
    let end_us = (ref_days + 1)
        .checked_mul(SECONDS_PER_DAY)?
        .checked_mul(MICROS_PER_SECOND)?
        .saturating_sub(1);

    for idx in 0..tokens.len() {
        let w = tokens[idx].as_str();
        if !matches!(w, "last" | "past") {
            continue;
        }
        // Require a preposition/determiner right before `last`/`past` (`the last`, `past`, `in last`).
        let has_lead = idx >= 1
            && matches!(
                tokens[idx - 1].as_str(),
                "the" | "in" | "during" | "over" | "within" | "for"
            );
        if !has_lead || idx + 1 >= tokens.len() {
            continue;
        }
        let (count, unit_idx) = if let Some(n) = parse_small_count(&tokens[idx + 1]) {
            (n, idx + 2)
        } else {
            (1_i64, idx + 1)
        };
        if unit_idx >= tokens.len() {
            continue;
        }
        let days_back = match tokens[unit_idx].as_str() {
            "day" | "days" => count,
            "week" | "weeks" => count.saturating_mul(7),
            "month" | "months" => count.saturating_mul(31),
            "year" | "years" => count.saturating_mul(366),
            _ => continue,
        };
        // Pad 3 days earlier so month-length / UTC-offset edge sessions stay included.
        let start_days = ref_days - days_back - 3;
        let (sy, sm, sd) = civil_from_days(start_days);
        let start_date = format!("{sy:04}-{sm:02}-{sd:02}");
        let start_us = start_days
            .checked_mul(SECONDS_PER_DAY)?
            .checked_mul(MICROS_PER_SECOND)?;
        return Some(TemporalIntent::RelativeWindow {
            start_date,
            start_us,
            end_us,
        });
    }
    None
}

/// Applies `<count> <unit> ago` relative to `anchor_days` / `anchor_year`.
fn apply_relative_ago<F>(
    count: i64,
    unit: &str,
    anchor_days: i64,
    anchor_year: i32,
    shift_months: &F,
) -> Option<String>
where
    F: Fn(i32) -> String,
{
    let format_day = |d: i64| -> String {
        let (y, m, day) = civil_from_days(d);
        format!("{y:04}-{m:02}-{day:02}")
    };
    match unit {
        "day" | "days" => Some(format_day(anchor_days - count)),
        "week" | "weeks" => Some(format_day(anchor_days - count * 7)),
        "month" | "months" => {
            let delta = i32::try_from(count).ok()?;
            Some(shift_months(-delta))
        }
        "year" | "years" => {
            let delta = i32::try_from(count).ok()?;
            Some(format!("{:04}", anchor_year - delta))
        }
        _ => None,
    }
}

/// Parses an ISO or English calendar date starting at the beginning of `input`:
/// - `YYYY-MM-DD` / `YYYY/MM/DD`
/// - `Month DD, YYYY` / `Month DD YYYY`
/// - `DD Month YYYY`
/// - `Month YYYY` (mapped to the last calendar day of that month)
fn parse_leading_calendar_date(input: &str) -> Option<String> {
    let trimmed =
        input.trim_start_matches(|ch: char| unicode::WHITESPACE.contains(ch) || ch == ',');
    // 1. Leading ISO date (`YYYY-MM-DD` or `YYYY/MM/DD`), UTF-8 char-boundary safe
    //    and verifying byte 10 is not another digit (rejects `2024-03-105`).
    if let Some(prefix) = trimmed.get(..10)
        && trimmed
            .as_bytes()
            .get(10)
            .is_none_or(|b| !b.is_ascii_digit())
        && let Some((date_str, _)) = parse_timestamp(prefix)
    {
        return Some(date_str);
    }

    // Strip optional filler words `"the"` / `"of"` (e.g. `"as of the 15th of March 2024"`).
    let words: Vec<String> = trimmed
        .split(|ch: char| {
            unicode::WHITESPACE.contains(ch) || matches!(ch, ',' | '?' | '!' | ';' | '(' | ')')
        })
        .map(|w| w.trim_matches('.').to_ascii_lowercase())
        .filter(|w| !w.is_empty() && w != "the" && w != "of")
        .take(5)
        .collect();
    if words.len() < 2 {
        return None;
    }

    // 2. `Month DD[,] YYYY`
    if let Some(month) = parse_month_name(&words[0]) {
        if words.len() >= 3
            && let Some(day) = parse_day_number(&words[1])
            && let Some(year) = parse_year_number(&words[2])
            && is_valid_date(year, month, day)
        {
            return Some(format!("{year:04}-{month:02}-{day:02}"));
        }
        // 3. `Month YYYY` -> end of month.
        if let Some(year) = parse_year_number(&words[1]) {
            let last_day = days_in_month(year, month);
            if is_valid_date(year, month, last_day) {
                return Some(format!("{year:04}-{month:02}-{last_day:02}"));
            }
        }
    }

    // 4. `DD Month YYYY`
    if words.len() >= 3
        && let Some(day) = parse_day_number(&words[0])
        && let Some(month) = parse_month_name(&words[1])
        && let Some(year) = parse_year_number(&words[2])
        && is_valid_date(year, month, day)
    {
        return Some(format!("{year:04}-{month:02}-{day:02}"));
    }

    None
}

/// Returns the number of calendar days in `(year, month)`.
const fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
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
    let val: u32 = digits.parse().ok()?;
    (1..=31).contains(&val).then_some(val)
}

/// Parses a 4-digit calendar year (`1900..=2200`).
fn parse_year_number(word: &str) -> Option<i32> {
    if word.len() != 4 {
        return None;
    }
    let val: i32 = word.parse().ok()?;
    (1900..=2200).contains(&val).then_some(val)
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

/// Splits `body` into lowercase ASCII alphanumeric word tokens, inserting empty
/// sentinel break tokens at sentence, line, punctuation, and range-hyphen
/// boundaries so multi-word relative-date patterns never glue across clauses.
fn tokenize_ascii_words(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in body.chars() {
        if ch.is_ascii_alphanumeric() {
            current.push(ch.to_ascii_lowercase());
        } else {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            if ch == '-' {
                out.push("-".to_owned());
            } else if matches!(
                ch,
                '.' | '!' | '?' | '\n' | '\r' | ':' | ';' | '(' | ')' | '"'
            ) && !out.last().is_some_and(String::is_empty)
            {
                out.push(String::new());
            }
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_and_timestamps_with_offsets() {
        assert_eq!(parse_bound("1970-01-01"), Ok(0));
        assert_eq!(
            parse_bound("1970-01-02"),
            Ok(SECONDS_PER_DAY * MICROS_PER_SECOND)
        );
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
        assert_eq!(eod, SECONDS_PER_DAY * MICROS_PER_SECOND - 1);
        assert_eq!(parse_as_of_bound("2024-03-17T14:30:00Z"), Ok(utc));
        assert!(parse_as_of_bound("not-a-date").is_err());
    }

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
        let dates = extract_page_dates(fm.as_ref(), "Session (2023/05/12)");
        assert_eq!(dates.event_date.as_deref(), Some("2023-05-12"));
        assert!(dates.created_at.is_some());
        assert!(dates.updated_at.is_some());
    }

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

    #[test]
    fn resolves_relative_dates_and_explicit_cutoffs_deterministically() {
        // 2023-05-25 was a Thursday.
        let anchor = parse_bound("2023-05-25").expect("valid anchor");
        assert_eq!(civil_from_days(days_from_civil(2023, 5, 25)), (2023, 5, 25));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));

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

        // Explicit cutoffs trigger only on unambiguous point-in-time snapshot cues;
        // UTF-8 multi-byte chars near byte 10 never panic, and "by"/"until" do not over-filter.
        assert_eq!(
            extract_explicit_as_of("What was my job as of September 15, 2035?").map(|(d, _)| d),
            Some("2035-09-15".to_owned())
        );
        assert_eq!(
            extract_explicit_as_of("Status as of 2024-03-10 please").map(|(d, _)| d),
            Some("2024-03-10".to_owned())
        );
        assert_eq!(
            extract_explicit_as_of("Where did I live up to Feb 2024?").map(|(d, _)| d),
            Some("2024-02-29".to_owned())
        );
        assert_eq!(
            extract_explicit_as_of("Status as of the 5th of Nov 2026").map(|(d, _)| d),
            Some("2026-11-05".to_owned())
        );
        assert_eq!(extract_explicit_as_of("as of the café—wait"), None);
        assert_eq!(extract_explicit_as_of("as of 2024-03-105"), None);
        assert_eq!(
            extract_explicit_as_of("Did I finish training by April 15, 2024?"),
            None
        );
        assert_eq!(
            extract_explicit_as_of("I lived in Boston until 5 Nov 2026"),
            None
        );
        assert_eq!(
            extract_explicit_as_of(
                "Which happened first, the concert on May 10, 2023 or the trip?"
            ),
            None
        );
    }

    #[test]
    fn resolves_same_day_phrases_and_extracts_all_temporal_intents() {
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

        // 1. StateAsOf (`as of` and non-deadline `by`)
        assert!(matches!(
            extract_temporal_intent("What is Victor's team status as of Dec 05, 2029?", None),
            Some(TemporalIntent::StateAsOf { ref date, .. }) if date == "2029-12-05"
        ));
        assert!(matches!(
            extract_temporal_intent("What change in team status occurred by March 15, 2034?", None),
            Some(TemporalIntent::StateAsOf { ref date, .. }) if date == "2034-03-15"
        ));
        // Deadline guard: `finish by` / `deadline ... by` must NOT trigger hard StateAsOf cutoff.
        assert_eq!(
            extract_temporal_intent("Did I finish training by April 15, 2024?", None),
            None
        );

        // 2. Before (bare + `before <event> on <date>`)
        assert!(matches!(
            extract_temporal_intent("What was Claire's job title before September 21, 2029?", None),
            Some(TemporalIntent::Before { ref date, allow_anchor_day: false, .. }) if date == "2029-09-21"
        ));
        assert!(matches!(
            extract_temporal_intent("What was Marcus's salary before the move on 2031-02-01?", None),
            Some(TemporalIntent::Before { ref date, allow_anchor_day: true, .. }) if date == "2031-02-01"
        ));

        // 3. OnDate
        assert!(matches!(
            extract_temporal_intent("Did Elena discuss documentary films on Nov 18, 2029?", None),
            Some(TemporalIntent::OnDate { ref date, .. }) if date == "2029-11-18"
        ));

        // 4. After
        assert!(matches!(
            extract_temporal_intent("What genre might Owen explore after August 29, 2033?", None),
            Some(TemporalIntent::After { ref date, .. }) if date == "2033-08-29"
        ));

        // 5. Between (both full dates and shared-year `Month and Month YYYY`)
        assert!(matches!(
            extract_temporal_intent(
                "What milestones did Nora complete between February and November 2031?",
                None
            ),
            Some(TemporalIntent::Between { ref start_date, ref end_date, .. })
                if start_date == "2031-02-01" && end_date == "2031-11-30"
        ));

        // 6. RelativeWindow anchored at `--reference-date`
        let ref_us = parse_bound("2023-05-30").expect("valid ref");
        assert!(matches!(
            extract_temporal_intent(
                "How many books did I purchase in the last two months?",
                Some(ref_us)
            ),
            Some(TemporalIntent::RelativeWindow { ref start_date, .. }) if start_date == "2023-03-26"
        ));

        // 7. Inline English calendar dates in headings (e.g. `8 May, 2023` / `May 8, 2023`)
        assert_eq!(
            extract_inline_date("Session 1 (May 8, 2023)").map(|(d, _)| d),
            Some("2023-05-08".to_owned())
        );
        assert_eq!(
            extract_inline_date("1:56 pm on 8 May, 2023").map(|(d, _)| d),
            Some("2023-05-08".to_owned())
        );
        assert_eq!(extract_inline_date("May we proceed with the review?"), None);

        // 8. Sentence-bounded `before` guards abbreviations (`Dr.`, `Jan.`) without
        //    leaking across true sentence boundaries.
        assert!(matches!(
            extract_temporal_intent(
                "What title did Lena hold before Dr. Vance retired on Jan. 15, 2024?",
                None
            ),
            Some(TemporalIntent::Before { ref date, allow_anchor_day: true, .. }) if date == "2024-01-15"
        ));
        assert!(matches!(
            extract_temporal_intent(
                "Had she visited before the move? The conference began on March 3, 2024.",
                None
            ),
            Some(TemporalIntent::OnDate { ref date, .. }) if date == "2024-03-03"
        ));
        assert!(matches!(
            extract_temporal_intent(
                "She left before noon (really). The trip started on March 3, 2024.",
                None
            ),
            Some(TemporalIntent::OnDate { ref date, .. }) if date == "2024-03-03"
        ));
    }
}
