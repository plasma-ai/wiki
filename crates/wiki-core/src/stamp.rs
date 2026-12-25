//! Timestamp comparisons for merging pages and detecting edits.
//!
//! Python compares two datetimes in the same zone by local date and time,
//! even across a clock change. Stamps with explicit offsets instead compare
//! by instant.

use std::cmp::Ordering;
use std::iter;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use wiki_format::Frontmatter;
use wiki_format::ReadFieldError;
use wiki_format::RepairError;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::OutOfRangeError;

use crate::clock::MICROS_PER_SECOND;
use crate::settings::TimestampPolicy;

/// A run takes one timestamp before it writes. Allow up to a minute for
/// those writes before counting a later modification as an edit.
const STAMP_GRACE_MICROS: i64 = 60 * MICROS_PER_SECOND;

/// The last microsecond Python's `datetime` holds, 9999-12-31 23:59:59.999999,
/// counted from midnight of 1970-01-01 on the same clock.
const LAST_MICROSECOND: i64 = 253_402_300_799_999_999;

const NANOS_PER_SECOND: u32 = 1_000_000_000;

/// Frontmatter in `git merge-file` order (ours, base, theirs).
pub(crate) type MergeBlocks = [Option<Frontmatter>; 3];

/// A stamp interpreted under the wiki's timestamp policy.
#[derive(Debug, Clone, Copy)]
pub enum StampMoment {
    /// A local time in the policy's zone.
    Zoned(DateTime),
    /// An instant with an explicit offset.
    Fixed(DateTime),
}

impl StampMoment {
    /// Returns the local or UTC microseconds used to compare stamps.
    fn comparison_micros(self) -> i64 {
        match self {
            Self::Zoned(moment) => moment.naive_micros(),
            Self::Fixed(moment) => moment
                .timestamp_micros()
                .expect("a stamp with an offset should be aware"),
        }
    }
}

/// A failure to read or rewrite a timestamp field.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StampError {
    /// The first line of a field has no colon.
    #[error("list index out of range")]
    NoKeyLine {
        /// The key of the field.
        key: String,
    },
}

impl From<RepairError> for StampError {
    fn from(error: RepairError) -> Self {
        let RepairError::NoKeyLine(key) = error;
        Self::NoKeyLine { key }
    }
}

impl From<ReadFieldError> for StampError {
    fn from(error: ReadFieldError) -> Self {
        let ReadFieldError::NoKeyLine(key) = error;
        Self::NoKeyLine { key }
    }
}

/// Returns the `updated` stamp, if present in a closed frontmatter block.
///
/// # Errors
///
/// Returns [`StampError::NoKeyLine`] if the field's first line has no colon.
pub fn updated_stamp(text: Option<&str>) -> Result<Option<String>, StampError> {
    let Some(block) = text.and_then(|text| wiki_format::parse_page(text).0) else {
        return Ok(None);
    };
    Ok(block.read_field("updated")?.map(|stamp| stamp.into_owned()))
}

/// Parses a stamp in the policy's format.
///
/// A stamp without an explicit offset uses the policy's zone. If the clock
/// skips or repeats that time, the offset before the change applies.
pub fn stamp_instant(stamp: &str, policy: &TimestampPolicy) -> Option<StampMoment> {
    let moment = DateTime::strptime(stamp, &policy.format).ok()?;
    Some(match moment.offset() {
        Some(_) => StampMoment::Fixed(moment),
        None => StampMoment::Zoned(moment.replace_tzinfo(&policy.zone)),
    })
}

/// Returns the two sides of a merge with competing stamps settled.
///
/// Both sides take the later `updated` stamp. If the common ancestor has
/// no `created` stamp, both take the earlier creation date. Ties favor
/// our spelling. A missing or invalid stamp leaves that field alone on
/// both sides. Each rewrite must leave both blocks valid.
///
/// # Errors
///
/// Returns [`StampError::NoKeyLine`] if a field being read or rewritten
/// has no colon on its first line.
pub fn settle_stamps(
    base: &str,
    ours: &str,
    theirs: &str,
    policy: &TimestampPolicy,
) -> Result<(String, String), StampError> {
    let blocks = [ours, base, theirs].map(|text| wiki_format::parse_page(text).0);
    settle_parsed(&blocks, ours, theirs, policy)
}

/// Reuses the frontmatter the driver checked.
/// Each block must come from the corresponding text before any rewrites.
pub(crate) fn settle_parsed(
    blocks: &MergeBlocks,
    ours: &str,
    theirs: &str,
    policy: &TimestampPolicy,
) -> Result<(String, String), StampError> {
    let [Some(ours_block), base, Some(theirs_block)] = blocks else {
        return Ok((ours.to_owned(), theirs.to_owned()));
    };
    let updated = ("updated", Ordering::Greater);
    let created = needs_creation_stamp(base.as_ref())?.then_some(("created", Ordering::Less));
    let (mut ours_settled, mut theirs_settled) = (ours_block.clone(), theirs_block.clone());
    for (key, wins) in iter::once(updated).chain(created) {
        let (Some(ours_stamp), Some(theirs_stamp)) =
            (ours_block.read_field(key)?, theirs_block.read_field(key)?)
        else {
            continue;
        };
        if ours_stamp == theirs_stamp {
            // Rewriting a shared stamp can turn a one-sided comment edit
            // into a conflict. Leave it to Git unless both spellings changed.
            let ours = ours_block.field_text(key);
            let theirs = theirs_block.field_text(key);
            let base = base.as_ref().and_then(|block| block.field_text(key));
            if ours == theirs || ours == base || theirs == base {
                continue;
            }
        }
        let (Some(ours_moment), Some(theirs_moment)) = (
            stamp_instant(&ours_stamp, policy),
            stamp_instant(&theirs_stamp, policy),
        ) else {
            continue;
        };
        // Git compares lines, so even a quoted winner must be written the
        // same way on both sides. Each side keeps its comments and anchors.
        let order = theirs_moment
            .comparison_micros()
            .cmp(&ours_moment.comparison_micros());
        let stamp = if order == wins {
            theirs_stamp
        } else {
            ours_stamp
        };
        let ours = ours_settled.restamp(key, &stamp)?;
        let theirs = theirs_settled.restamp(key, &stamp)?;
        // Leave both sides to Git if rewriting either field would break
        // its block, for example by leaving an alias without its anchor.
        if ours.issues().is_empty() && theirs.issues().is_empty() {
            ours_settled = ours;
            theirs_settled = theirs;
        }
    }
    Ok((
        settled(ours, ours_block, &ours_settled),
        settled(theirs, theirs_block, &theirs_settled),
    ))
}

/// Changes to an existing creation date are authored edits. Only a missing
/// or empty date in the common ancestor allows either merge to generate it.
pub(crate) fn needs_creation_stamp(base: Option<&Frontmatter>) -> Result<bool, ReadFieldError> {
    let Some(base) = base else {
        return Ok(true);
    };
    Ok(base
        .read_field("created")?
        .is_none_or(|stamp| stamp.is_empty()))
}

/// Preserves everything after the original closing fence, including its line ending.
fn settled(text: &str, block: &Frontmatter, settled: &Frontmatter) -> String {
    let rest = &text[block.as_str().len()..];
    format!("{}{rest}", settled.as_str())
}

/// Returns whether the file's last write matches its `updated` stamp.
///
/// A write matches if it formats to the same stamp (a whole day for a
/// date-only format), or falls in the first minute starting at the stamp.
/// File times round to microseconds as in Python's `datetime.fromtimestamp`.
///
/// # Errors
///
/// Returns [`OutOfRangeError`] if the file time or the end of the grace
/// period falls outside the years Python's `datetime` holds.
pub fn last_write_stamped(
    stamp: &str,
    modified: SystemTime,
    policy: &TimestampPolicy,
) -> Result<bool, OutOfRangeError> {
    let (seconds, micros) = fromtimestamp_parts(modified_seconds(modified))?;
    let moment = DateTime::fromtimestamp(seconds, &policy.zone)?;
    if moment.strftime(&policy.format) == stamp {
        return Ok(true);
    }
    let Some(start) = stamp_instant(stamp, policy) else {
        return Ok(false);
    };
    let modified = match start {
        StampMoment::Zoned(_) => moment.naive_micros() + micros,
        StampMoment::Fixed(_) => seconds * MICROS_PER_SECOND + micros,
    };
    let start_micros = start.comparison_micros();
    if modified < start_micros {
        return Ok(false);
    }
    // Python adds the grace on the stamp's own clock, even for a fixed
    // offset. Only a write at or after the stamp reaches this range check.
    let (StampMoment::Zoned(local) | StampMoment::Fixed(local)) = start;
    if local.naive_micros() + STAMP_GRACE_MICROS > LAST_MICROSECOND {
        return Err(OutOfRangeError);
    }
    Ok(modified < start_micros + STAMP_GRACE_MICROS)
}

/// Returns Python's floating-point `st_mtime` in seconds since the epoch.
fn modified_seconds(modified: SystemTime) -> f64 {
    // Even before the epoch, stat reports a nonnegative fraction of a second.
    let (seconds, nanos) = match modified.duration_since(UNIX_EPOCH) {
        Ok(since) => (since.as_secs() as f64, since.subsec_nanos()),
        Err(before) => {
            let before = before.duration();
            match before.subsec_nanos() {
                0 => (-(before.as_secs() as f64), 0),
                nanos => (-(before.as_secs() as f64) - 1.0, NANOS_PER_SECOND - nanos),
            }
        }
    };

    // CPython's aarch64 build fuses the multiply and add, rounding once.
    // Rounding twice can change the nearest microsecond close to the epoch.
    let nanos = f64::from(nanos);
    let seconds_per_nano = 1.0 / f64::from(NANOS_PER_SECOND);
    if cfg!(target_arch = "aarch64") {
        nanos.mul_add(seconds_per_nano, seconds)
    } else {
        seconds + nanos * seconds_per_nano
    }
}

/// Splits a timestamp into seconds and microseconds as `datetime.fromtimestamp`
/// does, rounding ties to even and carrying whole seconds out of the fraction.
#[expect(
    clippy::cast_possible_truncation,
    reason = "each value cast is a whole number that 64 bits hold"
)]
fn fromtimestamp_parts(timestamp: f64) -> Result<(i64, i64), OutOfRangeError> {
    let scale = MICROS_PER_SECOND as f64;
    let mut seconds = timestamp.trunc();
    let mut micros = ((timestamp - seconds) * scale).round_ties_even();
    if micros >= scale {
        micros -= scale;
        seconds += 1.0;
    } else if micros < 0.0 {
        micros += scale;
        seconds -= 1.0;
    }
    if !(i64::MIN as f64..i64::MAX as f64).contains(&seconds) {
        return Err(OutOfRangeError);
    }
    Ok((seconds as i64, micros as i64))
}
