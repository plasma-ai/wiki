//! Timestamp comparisons for merging pages and detecting edits.
//!
//! Compare local stamps on the wiki's clock, even across a clock change.
//! An explicit offset identifies an instant, so compare those stamps in UTC.

use std::cmp::Ordering;
use std::iter;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use wiki_format::FieldError;
use wiki_format::Frontmatter;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::OutOfRangeError;

use crate::clock::MICROS_PER_SECOND;
use crate::settings::TimestampPolicy;

/// A run takes one timestamp before it writes. Allow up to a minute for
/// those writes before counting a later modification as an edit.
const STAMP_GRACE_MICROS: i64 = 60 * MICROS_PER_SECOND;

/// Frontmatter in `git merge-file` order (ours, base, theirs).
pub(crate) type MergeBlocks = [Option<Frontmatter>; 3];

/// Both sides use the same format. An explicit offset puts the stamps on
/// the UTC timeline. Otherwise preserve the ordering on the local clock.
fn comparison_micros(moment: DateTime) -> i64 {
    moment
        .timestamp_micros()
        .unwrap_or_else(|| moment.naive_micros())
}

/// Returns the `updated` stamp, if present in a closed frontmatter block.
///
/// # Errors
///
/// Returns [`FieldError`] if the field's first line has no colon.
pub fn updated_stamp(text: &str) -> Result<Option<String>, FieldError> {
    let Some(block) = wiki_format::parse_page(text).0 else {
        return Ok(None);
    };
    Ok(block.read_field("updated")?.map(|stamp| stamp.into_owned()))
}

/// Returns the two sides of a merge with competing stamps settled.
///
/// Both sides take the later `updated` stamp. If the common ancestor has
/// no `created` stamp, both take the earlier creation date. Ties favor
/// our spelling. A missing or invalid stamp leaves that field alone on
/// both sides. Each rewrite must leave both blocks valid.
pub(crate) fn settle(
    blocks: &MergeBlocks,
    ours: &str,
    theirs: &str,
    policy: &TimestampPolicy,
) -> Result<(String, String), FieldError> {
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
            policy.parse_stamp(&ours_stamp),
            policy.parse_stamp(&theirs_stamp),
        ) else {
            continue;
        };
        // Git compares lines, so even a quoted winner must be written the
        // same way on both sides. Each side keeps its comments and anchors.
        let order = comparison_micros(theirs_moment).cmp(&comparison_micros(ours_moment));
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
pub(crate) fn needs_creation_stamp(base: Option<&Frontmatter>) -> Result<bool, FieldError> {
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
/// File times round to the nearest microsecond, with ties going to even.
///
/// # Errors
///
/// Returns [`OutOfRangeError`] if the file time falls outside years 1–9999.
pub fn last_write_stamped(
    stamp: &str,
    modified: SystemTime,
    policy: &TimestampPolicy,
) -> Result<bool, OutOfRangeError> {
    let micros = modified_micros(modified)?;
    let moment = DateTime::from_unix_seconds(micros.div_euclid(MICROS_PER_SECOND), &policy.zone)?;
    if moment.strftime(&policy.format) == stamp {
        return Ok(true);
    }
    let Some(start) = policy.parse_stamp(stamp) else {
        return Ok(false);
    };
    let elapsed = match start.timestamp_micros() {
        Some(instant) => micros - instant,
        None => moment.naive_micros() + micros.rem_euclid(MICROS_PER_SECOND) - start.naive_micros(),
    };
    Ok((0..STAMP_GRACE_MICROS).contains(&elapsed))
}

/// Keep the nanosecond remainder until rounding, even for dates far from the epoch.
fn modified_micros(modified: SystemTime) -> Result<i64, OutOfRangeError> {
    const NANOS_PER_MICRO: u32 = 1_000;
    let (sign, elapsed) = match modified.duration_since(UNIX_EPOCH) {
        Ok(since) => (1, since),
        Err(before) => (-1, before.duration()),
    };
    let micros = elapsed.as_micros();
    let nanos = elapsed.subsec_nanos() % NANOS_PER_MICRO;
    let round_up =
        nanos > NANOS_PER_MICRO / 2 || (nanos == NANOS_PER_MICRO / 2 && !micros.is_multiple_of(2));
    let rounded = i64::try_from(micros + u128::from(round_up))
        .ok()
        .ok_or(OutOfRangeError)?;
    Ok(sign * rounded)
}
