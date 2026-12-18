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
}
