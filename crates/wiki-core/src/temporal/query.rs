//! Cutoffs, calendar windows and remaining search terms in a query.

use wiki_pytext::text;

use crate::temporal;
use crate::temporal::DateRange;
use crate::temporal::TimeFilter;
use crate::temporal::YEAR_WIDTH;
use crate::temporal::relative;

/// A calendar window filters a date-only query and ranks subject matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TemporalIntent {
    /// One named calendar period or exact instant.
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
            let before = end + 1;
            time.before = Some(time.before.map_or(before, |old| old.min(before)));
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

impl TemporalQuery {
    fn apply_cutoff(&mut self, cutoff: i64) {
        self.as_of = Some(self.as_of.map_or(cutoff, |old| old.min(cutoff)));
    }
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
    let words: Vec<_> = text::split(&lower).map(temporal::date_word).collect();
    let original: Vec<_> = text::split(query).collect();
    let mut parsed = TemporalQuery::default();
    let mut terms = Vec::new();
    let mut terms_start = 0;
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
            parsed.apply_cutoff(cutoff);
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
                && before_event(&original[terms_start..index])
            {
                parsed.apply_cutoff(day_end_us);
            } else if parsed.intent.is_none() || matches!(intent, TemporalIntent::Between { .. }) {
                parsed.intent = Some(intent);
            }
            length
        } else {
            index += 1;
            continue;
        };
        terms.extend_from_slice(&original[terms_start..index]);
        index += length;
        terms_start = index;
    }
    if terms_start > 0 {
        terms.extend_from_slice(&original[terms_start..]);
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

/// A bare "before" excludes the entire named day or month. An inclusive
/// cutoff includes its last microsecond.
fn cutoff(words: &[&str], mode: TemporalMode, reference: Option<i64>) -> Option<(usize, i64)> {
    let (rest, inclusive) = match words {
        ["as", "of", rest @ ..] | ["up", "to", rest @ ..] => (rest, true),
        _ if mode == TemporalMode::AutoAsOf => return None,
        ["before", rest @ ..] | ["prior", "to", rest @ ..] => (rest, false),
        ["by", rest @ ..] => (rest, true),
        _ => return None,
    };
    let (count, date) = leading_date(rest, reference)?;
    let cutoff = if inclusive { date.end } else { date.start - 1 };
    Some((words.len() - rest.len() + count, cutoff))
}

/// A short event description can include a title such as "Dr. Lee".
fn before_event(prefix: &[&str]) -> bool {
    // Count the text between "before" and the date with one space between words.
    const MAX_EVENT_BYTES: usize = 48;
    const ABBREVIATIONS: &[&str] = &[
        "dr", "mr", "mrs", "ms", "st", "mt", "jr", "sr", "vs", "etc", "u.s", "u.k",
    ];
    let mut length = 0;
    for &word in prefix.iter().rev() {
        if word.eq_ignore_ascii_case("before") {
            return length > 0;
        }
        length += word.len() + usize::from(length > 0);
        if length > MAX_EVENT_BYTES || word.ends_with(['?', '!', ';']) {
            return false;
        }
        if let Some(abbrev) = word.strip_suffix('.')
            && abbrev.len() > 1
        {
            let lower = abbrev.to_ascii_lowercase();
            if temporal::parse_month_name(&lower).is_none()
                && !ABBREVIATIONS.contains(&lower.as_str())
            {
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
            if let Some(window) = reference.and_then(|date| relative::window(words, date)) {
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
    let (first_count, start) = if let Some((count, date)) = leading_date(words, reference) {
        (count, Some(date.start))
    } else {
        (1, None)
    };
    if words.get(first_count) != Some(&separator) {
        return None;
    }
    let (last_count, end) = leading_date(&words[first_count + 1..], reference)?;
    let start_us = match start {
        Some(start) => start,
        None => {
            let year = temporal::utc_day(end.start)?.year();
            let month = temporal::parse_month_name(words[0])?;
            DateRange::month(year, month)?.start
        }
    };
    Some((
        2 + first_count + last_count,
        TemporalIntent::Between {
            start_us,
            end_us: end.end,
        },
    ))
}

/// Counts the optional article as part of a complete date phrase.
fn leading_date(words: &[&str], reference: Option<i64>) -> Option<(usize, DateRange)> {
    let rest = words.strip_prefix(&["the"]).unwrap_or(words);
    let (count, date) = date_range(rest, reference)?;
    Some((words.len() - rest.len() + count, date))
}

/// Reads an ISO, English or relative date at the start of the phrase.
fn date_range(words: &[&str], reference: Option<i64>) -> Option<(usize, DateRange)> {
    const DATE_WIDTH: usize = "YYYY-MM-DD".len();
    let first = *words.first()?;
    if first.len() >= DATE_WIDTH
        && first.as_bytes()[..YEAR_WIDTH]
            .iter()
            .all(u8::is_ascii_digit)
    {
        let separate_time = first.len() == DATE_WIDTH
            && words.get(1).is_some_and(|time| {
                matches!(time.as_bytes(), [b'0'..=b'9', b'0'..=b'9', b':', ..])
            });
        if first.len() == DATE_WIDTH && !separate_time {
            return Some((1, temporal::parse_range(first).ok()?));
        }
        let mut count = 1 + usize::from(separate_time);
        if let Some(&zone) = words.get(count)
            && (zone == "z" || temporal::starts_offset(zone))
        {
            count += 1;
        }
        return Some((
            count,
            temporal::parse_range(&words[..count].join(" ")).ok()?,
        ));
    }
    if let [first, second, ..] = words
        && let Some(month) = temporal::parse_month_name(first)
        && let Some(year) = temporal::parse_year_number(second)
    {
        return Some((2, DateRange::month(year, month)?));
    }
    temporal::english_day(words).or_else(|| relative::leading_date(words, reference?))
}
