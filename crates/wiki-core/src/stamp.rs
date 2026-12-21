//! The stamps of a block as v1 reads them back: the `updated` stamp of a
//! text, the moment a stamp names under the timestamp policy, the stamps a
//! merge settles, and whether a file's last write is the write that stamped
//! it.
//!
//! A stamp is read in the policy's format. One with no offset of its own is
//! a time on the clock of the policy's zone, as v1's `_stamp_instant` gives
//! it that zone; Python compares two datetimes that share a zone by their
//! dates and times of day, so two such stamps, or such a stamp and a file's
//! time in that zone, compare as the clock reads them. A stamp with an
//! offset names an instant, and compares as one.

use std::cmp::Ordering;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use wiki_format::Frontmatter;
use wiki_format::ReadFieldError;
use wiki_format::RepairError;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::OutOfRangeError;

use crate::settings::TimestampPolicy;

/// How long after its stamp a file's last write still counts as the write
/// that stamped it, in microseconds, v1's `_STAMP_GRACE`: a run takes one
/// stamp as it starts, and its writes land after it.
const STAMP_GRACE: i64 = 60 * MICROSECONDS;

/// Microseconds in a second.
const MICROSECONDS: i64 = 1_000_000;

/// The last microsecond Python's `datetime` holds, 9999-12-31 23:59:59.999999,
/// counted from midnight of 1970-01-01 on the same clock.
const LAST_MICROSECOND: i64 = 253_402_300_799_999_999;

/// The moment a stamp names under a timestamp policy, as v1's
/// `_stamp_instant` gives it.
#[derive(Debug, Clone, Copy)]
pub enum StampMoment {
    /// A stamp with no offset: a time on the clock of the policy's zone.
    Zoned(DateTime),
    /// A stamp with an offset of its own: the instant it names.
    Fixed(DateTime),
}

impl StampMoment {
    /// Returns what Python compares of the moment with another of the same
    /// policy, in microseconds: the time on the zone's clock, or the
    /// instant.
    fn key(&self) -> i64 {
        match self {
            Self::Zoned(moment) => moment.naive_micros(),
            Self::Fixed(moment) => moment
                .timestamp_micros()
                .expect("a stamp with an offset should be aware"),
        }
    }
}

/// Why a stamp's block, or the settling of two, gives no answer where v1
/// raises.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StampError {
    /// A reader or a writer of a block met a field whose first line holds
    /// no colon, where v1 raises `IndexError`, with Python's words.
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

/// Returns the `updated` stamp of the closed frontmatter block of `text`,
/// where it has one, as v1's `_updated_stamp` does. A text that is not
/// there has none.
///
/// # Errors
///
/// Returns [`StampError::NoKeyLine`] where the read of the field does.
pub fn updated_stamp(text: Option<&str>) -> Result<Option<String>, StampError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let (Some(block), _) = wiki_format::parse_page(text) else {
        return Ok(None);
    };
    Ok(block.read_field("updated")?.map(|stamp| stamp.into_owned()))
}

/// Returns the moment `stamp` names under `policy`, where it reads in the
/// policy's format, as v1's `_stamp_instant` does. A stamp with no offset
/// takes the policy's zone, at the offset in force before a change of the
/// clock that skips or repeats its time.
pub fn stamp_instant(stamp: &str, policy: &TimestampPolicy) -> Option<StampMoment> {
    let moment = DateTime::strptime(stamp, &policy.format).ok()?;
    Some(match moment.offset() {
        Some(_) => StampMoment::Fixed(moment),
        None => StampMoment::Zoned(moment.replace_tzinfo(&policy.zone)),
    })
}

/// Returns the texts of the two sides of a merge of a wiki's file, `ours`
/// and `theirs`, each with the stamps it keeps, as v1's `_settle_stamps`
/// does.
///
/// Each side takes the later of the two `updated` stamps, and, where the
/// common ancestor `base` holds no `created` stamp, the earlier of the two
/// `created` stamps. A tie keeps ours. A key either side lacks, or whose
/// stamp either side writes in a form the policy does not read, leaves
/// both sides as they are.
///
/// # Errors
///
/// Returns [`StampError::NoKeyLine`] where a read or a restamp of a field
/// meets a key line with no colon.
pub fn settle_stamps(
    base: &str,
    ours: &str,
    theirs: &str,
    policy: &TimestampPolicy,
) -> Result<(String, String), StampError> {
    let block = |text: &str| wiki_format::parse_page(text).0;
    let read = |block: Option<&Frontmatter>, key: &str| -> Result<Option<String>, StampError> {
        let Some(block) = block else {
            return Ok(None);
        };
        Ok(block.read_field(key)?.map(|value| value.into_owned()))
    };
    let (base_block, ours_block, theirs_block) = (block(base), block(ours), block(theirs));
    // `updated` takes the later stamp; `created`, churn over a base without
    // one, the earlier.
    let mut keys = vec![("updated", Ordering::Greater)];
    if read(base_block.as_ref(), "created")?.is_none_or(|stamp| stamp.is_empty()) {
        keys.push(("created", Ordering::Less));
    }
    let (mut ours_settled, mut theirs_settled) = (ours_block.clone(), theirs_block.clone());
    for (key, wins) in keys {
        let ours_stamp = read(ours_block.as_ref(), key)?;
        let theirs_stamp = read(theirs_block.as_ref(), key)?;
        let (Some(ours_stamp), Some(theirs_stamp)) = (ours_stamp, theirs_stamp) else {
            continue;
        };
        let ours_moment = stamp_instant(&ours_stamp, policy);
        let theirs_moment = stamp_instant(&theirs_stamp, policy);
        let (Some(ours_moment), Some(theirs_moment)) = (ours_moment, theirs_moment) else {
            continue;
        };
        // The winning stamp lands on the other side; a tie keeps ours.
        if theirs_moment.key().cmp(&ours_moment.key()) == wins {
            ours_settled = restamped(ours_settled, key, &theirs_stamp)?;
        } else if theirs_stamp != ours_stamp {
            theirs_settled = restamped(theirs_settled, key, &ours_stamp)?;
        }
    }
    Ok((
        settled(ours, ours_block.as_ref(), ours_settled.as_ref()),
        settled(theirs, theirs_block.as_ref(), theirs_settled.as_ref()),
    ))
}

/// Returns whether a file whose block's `updated` stamp is `stamp`, last
/// written at `modified`, was last written by the write that stamped it, as
/// v1's check of a file edited since its stamp judges it: its time in the
/// policy's zone writes the stamp, as a write within the stamp's period
/// does (a second for the default format, a day for a format of the date
/// alone), or it falls within `STAMP_GRACE` after the moment the stamp
/// names.
///
/// `modified` is read as Python's `st_mtime`, a double, and its time as
/// `datetime.fromtimestamp` reads one, to the microsecond.
///
/// # Errors
///
/// Returns [`OutOfRangeError`] where the time, or the stamp's moment with
/// the grace after it, falls outside the years Python's `datetime` holds,
/// where v1 raises.
pub fn last_write_stamped(
    stamp: &str,
    modified: SystemTime,
    policy: &TimestampPolicy,
) -> Result<bool, OutOfRangeError> {
    let (seconds, micros) =
        fromtimestamp_parts(modified_seconds(modified)).ok_or(OutOfRangeError)?;
    let moment = DateTime::fromtimestamp(seconds, &policy.zone)?;
    if moment.strftime(&policy.format) == stamp {
        return Ok(true);
    }
    let Some(start) = stamp_instant(stamp, policy) else {
        return Ok(false);
    };
    let modified = match start {
        StampMoment::Zoned(_) => moment.naive_micros() + micros,
        StampMoment::Fixed(_) => seconds * MICROSECONDS + micros,
    };
    if start.key() > modified {
        return Ok(false);
    }
    // Python adds the grace to the stamp's date and time of day, and raises
    // past the last one it holds.
    let (StampMoment::Zoned(naive) | StampMoment::Fixed(naive)) = start;
    if naive.naive_micros() + STAMP_GRACE > LAST_MICROSECOND {
        return Err(OutOfRangeError);
    }
    Ok(modified < start.key() + STAMP_GRACE)
}

/// Returns `block` with the stamp of `key` written as `stamp`, or no block
/// where it has none.
fn restamped(
    block: Option<Frontmatter>,
    key: &str,
    stamp: &str,
) -> Result<Option<Frontmatter>, StampError> {
    block
        .map(|block| block.restamp(key, stamp))
        .transpose()
        .map_err(StampError::from)
}

/// Returns `text` with its block `block` written as `settled`.
fn settled(text: &str, block: Option<&Frontmatter>, settled: Option<&Frontmatter>) -> String {
    let rest = &text[block.map_or(0, |block| block.as_str().len())..];
    format!("{}{rest}", settled.map_or("", Frontmatter::as_str))
}

/// Returns the time of `modified` in seconds since the epoch, as Python's
/// `os.stat` gives it as `st_mtime` ([`st_mtime`]).
fn modified_seconds(modified: SystemTime) -> f64 {
    let (seconds, nanos) = match modified.duration_since(UNIX_EPOCH) {
        Ok(since) => (since.as_secs() as f64, since.subsec_nanos()),
        Err(before) => {
            let before = before.duration();
            match before.subsec_nanos() {
                0 => (-(before.as_secs() as f64), 0),
                nanos => (-(before.as_secs() as f64) - 1.0, 1_000_000_000 - nanos),
            }
        }
    };
    st_mtime(seconds, f64::from(nanos))
}

/// Returns a time of `seconds` and `nanoseconds` since the epoch as Python's
/// `os.stat` gives it as `st_mtime`, a double.
///
/// CPython computes `sec + nsec * 1e-9` in one statement. The oracle's
/// build for aarch64 fuses it into one multiply-add, rounded once, and a
/// build for a target with no such instruction rounds twice; the two differ
/// for some times with a fraction within about 100 seconds of the epoch.
pub(crate) fn st_mtime(seconds: f64, nanoseconds: f64) -> f64 {
    if cfg!(target_arch = "aarch64") {
        nanoseconds.mul_add(1e-9, seconds)
    } else {
        seconds + nanoseconds * 1e-9
    }
}

/// Returns the whole seconds and the microseconds of `timestamp`, as
/// `datetime.fromtimestamp` splits it: the fraction rounded to the nearest
/// microsecond, half to even, carried into the seconds where it rounds to a
/// whole one. `None` past what 64 bits of seconds hold.
#[expect(
    clippy::cast_possible_truncation,
    reason = "each value cast is a whole number that 64 bits hold"
)]
fn fromtimestamp_parts(timestamp: f64) -> Option<(i64, i64)> {
    let whole = timestamp.trunc();
    let mut fraction = ((timestamp - whole) * 1e6).round_ties_even();
    let mut seconds = whole;
    if fraction >= 1e6 {
        fraction -= 1e6;
        seconds += 1.0;
    } else if fraction < 0.0 {
        fraction += 1e6;
        seconds -= 1.0;
    }
    if !(i64::MIN as f64..i64::MAX as f64).contains(&seconds) {
        return None;
    }
    Some((seconds as i64, fraction as i64))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Checks that the file time retains Python's target-specific rounding near the epoch.
    #[test]
    fn modification_times_match_the_platforms_st_mtime() {
        let after = UNIX_EPOCH + Duration::new(5, 3_945_007);
        let before = UNIX_EPOCH - Duration::from_nanos(1);
        // CPython on aarch64 fuses the multiply and add into a single rounding.
        let expected: [f64; 2] = if cfg!(target_arch = "aarch64") {
            [5.003_945_007, -9.999_999_377_184_086e-10]
        } else {
            [5.003_945_007_000_000_4, -9.999_999_717_180_685e-10]
        };
        assert_eq!(
            [after, before].map(modified_seconds).map(f64::to_bits),
            expected.map(f64::to_bits)
        );
    }

    /// Checks that half microseconds round to even and a negative fraction borrows a second.
    #[test]
    fn fractions_round_to_the_nearest_even_microsecond() {
        for (seconds, expected) in [
            (0.000_000_5, (0, 0)),
            (0.000_001_5, (0, 2)),
            (-0.000_001_5, (-1, 999_998)),
            (-1.5, (-2, 500_000)),
            (-2.0, (-2, 0)),
        ] {
            assert_eq!(fromtimestamp_parts(seconds), Some(expected), "{seconds}");
        }
    }
}
