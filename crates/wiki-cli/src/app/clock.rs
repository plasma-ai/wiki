//! The fixed clock selected by `WIKI_FREEZE_TIME`.

use std::ffi::OsStr;
use std::ops::RangeInclusive;
use std::sync::LazyLock;

use wiki_core::clock::MICROS_PER_SECOND;
use wiki_core::temporal;
use wiki_pytext::codec;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::TzInfo;
use wiki_pytext::unicode;

use crate::config::Config;

/// A strict subset of RFC 3339 with uppercase `T` and `Z`, no leap seconds
/// and at most six fractional digits.
pub(crate) static PINNED_INSTANT: LazyLock<Pattern> = LazyLock::new(|| {
    let text = concat!(
        r"[0-9]{4}-[0-9]{2}-[0-9]{2}",
        r"T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]{1,6})?",
        r"(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])",
    );
    Pattern::new(text, Flags::default()).expect("the gateway should compile the pinned instant")
});

/// A zone shifts the date by at most one day. Leaving a year at each end
/// keeps every local year in the four-digit range 1000 to 9999.
const PINNED_YEARS: RangeInclusive<i16> = 1001..=9998;

/// Returns the fixed Unix second, or `None` for an unset or blank value.
///
/// # Errors
///
/// Returns [`PinnedClockError`] for invalid syntax, an impossible date or
/// an instant outside [`PINNED_YEARS`] in UTC.
pub(crate) fn pinned_now(config: &Config) -> Result<Option<i64>, PinnedClockError> {
    let Some(value) = &config.freeze_time else {
        return Ok(None);
    };
    let Some(value) = value.to_str() else {
        return Err(PinnedClockError {
            value: undecoded_repr(value),
        });
    };
    let value = text::strip(value);
    if value.is_empty() {
        return Ok(None);
    }
    let instant = utc_seconds(value).ok_or_else(|| PinnedClockError {
        value: repr::py_repr(value),
    })?;
    Ok(Some(instant))
}

/// An invalid `WIKI_FREEZE_TIME` value.
#[derive(Debug, thiserror::Error)]
#[error(
    "WIKI_FREEZE_TIME must be an RFC 3339 instant in the UTC years {} to {}, like 2026-01-02T03:04:05Z, got {value}.",
    PINNED_YEARS.start(),
    PINNED_YEARS.end()
)]
pub(crate) struct PinnedClockError {
    /// Python's `repr` of the stripped environment value.
    value: String,
}

fn utc_seconds(value: &str) -> Option<i64> {
    // Require the stricter clock syntax before sharing the filter parser's
    // calendar and offset checks.
    PINNED_INSTANT.fullmatch(value)?;
    let micros = temporal::parse_bound(value).ok()?;
    // Stamps use the containing second, even before the Unix epoch.
    let seconds = micros.div_euclid(MICROS_PER_SECOND);
    let utc = DateTime::fromtimestamp(seconds, &TzInfo::UTC).ok()?;
    PINNED_YEARS.contains(&utc.year()).then_some(seconds)
}

/// Decodes invalid bytes with Python's `surrogateescape` before stripping
/// whitespace and quoting the result.
fn undecoded_repr(value: &OsStr) -> String {
    let space =
        |point: &u32| char::from_u32(*point).is_some_and(|c| unicode::WHITESPACE.contains(c));
    let mut points: Vec<_> = codec::decode_surrogateescape(value.as_encoded_bytes())
        .skip_while(space)
        .collect();
    while points.last().is_some_and(space) {
        points.pop();
    }
    repr::py_repr_code_points(points.iter().copied())
}
