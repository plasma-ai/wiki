//! The fixed clock selected by `WIKI_FREEZE_TIME`.

use wiki_core::clock::MICROS_PER_SECOND;
use wiki_core::temporal;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::config::Config;

/// Returns the fixed Unix second, or `None` for an unset or blank value.
///
/// # Errors
///
/// Returns [`PinnedClockError`] for invalid syntax, an impossible date or
/// a UTC year outside the range 1 to 9999.
pub(crate) fn pinned_now(config: &Config) -> Result<Option<i64>, PinnedClockError> {
    let Some(value) = &config.freeze_time else {
        return Ok(None);
    };
    let trimmed = value.to_str().map(text::strip);
    if trimmed == Some("") {
        return Ok(None);
    }
    let micros = trimmed
        .and_then(temporal::parse_instant)
        .ok_or_else(|| PinnedClockError {
            value: repr::py_repr_bytes(value.as_encoded_bytes()),
        })?;
    // Stamps use the containing second, even before the Unix epoch.
    Ok(Some(micros.div_euclid(MICROS_PER_SECOND)))
}

/// An invalid `WIKI_FREEZE_TIME` value.
#[derive(Debug, thiserror::Error)]
#[error(
    "WIKI_FREEZE_TIME must be an RFC 3339 instant in UTC years 0001 to 9999, \
     like 2026-01-02T03:04:05Z, got {value}."
)]
pub(crate) struct PinnedClockError {
    /// The original value, quoted for display.
    value: String,
}
