//! Timestamp policies, stamp comparisons and file modification times.
//!
//! A null zone selects UTC. Stamps and `strftime` use the same lookup rules.

use std::any;
use std::fs;
use std::fs::File;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use serde_json::json;
use wiki_core::settings::TimestampPolicy;
use wiki_core::stamp;
use wiki_core::stamp::StampError;
use wiki_core::stamp::StampMoment;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::pytext::time;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::tree;

pub(super) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "updated_stamp",
        home: || any::type_name_of_val(&stamp::updated_stamp),
        answer: updated_stamp,
    },
    ProbeEntry {
        name: "stamp_instant",
        home: || any::type_name_of_val(&stamp::stamp_instant),
        answer: stamp_instant,
    },
    ProbeEntry {
        name: "settle_stamps",
        home: || any::type_name_of_val(&stamp::settle_stamps),
        answer: settle_stamps,
    },
    ProbeEntry {
        name: "last_write_stamped",
        home: || any::type_name_of_val(&stamp::last_write_stamped),
        answer: last_write_stamped,
    },
];

/// A malformed argument invalidates the request. A zone lookup failure
/// supplies the reply in place of the stamp operation.
pub(super) fn policy(
    arguments: &mut Arguments<'_>,
) -> Result<Result<TimestampPolicy, ProbeOutcome>, InvalidRequestError> {
    let format_text = arguments.text("format")?;
    let zone_key = arguments.optional_text("zone")?;
    let format = time::format(format_text)?;
    Ok(
        time::zone(zone_key, &arguments.config.tzpath).map(|zone| TimestampPolicy {
            format,
            format_text: format_text.to_owned(),
            zone,
            zone_key: zone_key.map(str::to_owned),
        }),
    )
}

fn updated_stamp(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.optional_text("text")?;
    Ok(match stamp::updated_stamp(text) {
        Ok(stamp) => ProbeOutcome::Returned(json!(stamp)),
        Err(StampError::NoKeyLine { .. }) => probe::past_list(),
    })
}

/// Returns the date and time, UTC offset and instant in microseconds,
/// and whether the stamp uses the policy's zone. An unreadable stamp returns null.
fn stamp_instant(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let stamp = arguments.text("stamp")?;
    let policy = match policy(arguments)? {
        Ok(policy) => policy,
        Err(outcome) => return Ok(outcome),
    };
    let Some(moment) = stamp::stamp_instant(stamp, &policy) else {
        return Ok(ProbeOutcome::Returned(Value::Null));
    };
    let (StampMoment::Zoned(datetime) | StampMoment::Fixed(datetime)) = moment;
    let offset = datetime
        .offset()
        .expect("a stamp's moment should be aware")
        .microseconds();
    // Python's `strptime` maps a zero offset to the UTC singleton.
    let zoned = match moment {
        StampMoment::Zoned(_) => true,
        StampMoment::Fixed(_) => policy.zone_key.is_none() && (offset == 0),
    };
    Ok(ProbeOutcome::Returned(json!([
        time::fields(&datetime),
        offset,
        datetime.timestamp_micros(),
        zoned
    ])))
}

fn settle_stamps(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let base = arguments.text("base")?;
    let ours = arguments.text("ours")?;
    let theirs = arguments.text("theirs")?;
    let policy = match policy(arguments)? {
        Ok(policy) => policy,
        Err(outcome) => return Ok(outcome),
    };
    Ok(match stamp::settle_stamps(base, ours, theirs, &policy) {
        Ok((ours, theirs)) => ProbeOutcome::Returned(json!([ours, theirs])),
        Err(StampError::NoKeyLine { .. }) => probe::past_list(),
    })
}

/// Compares the stamp with the modification time the filesystem stored.
///
/// An out-of-range time or grace period returns null. The filesystem can
/// truncate a timestamp, so both implementations read it back from a file.
fn last_write_stamped(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let stamp = arguments.text("stamp")?;
    let seconds = arguments.wide_integer("seconds")?;
    let nanoseconds = arguments.wide_integer("nanoseconds")?;
    let fraction = u64::try_from(nanoseconds)
        .ok()
        .map(Duration::from_nanos)
        .filter(|&fraction| fraction < Duration::from_secs(1))
        .ok_or(InvalidRequestError::WrongType {
            name: "nanoseconds",
            expected: "a count of nanoseconds below a second",
        })?;
    // The fraction is positive even for times before the epoch.
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let second = if seconds < 0 {
        UNIX_EPOCH - whole
    } else {
        UNIX_EPOCH + whole
    };
    let modified = second + fraction;
    let policy = match policy(arguments)? {
        Ok(policy) => policy,
        Err(outcome) => return Ok(outcome),
    };
    let modified = tree::in_temp(arguments, |folder| {
        let page = folder.join(tree::PAGE);
        File::create(&page)
            .and_then(|file| file.set_modified(modified))
            .and_then(|()| fs::metadata(&page)?.modified())
            .map_err(InvalidRequestError::Unbuilt)
    })?;
    Ok(match stamp::last_write_stamped(stamp, modified, &policy) {
        Ok(stamped) => ProbeOutcome::Returned(json!(stamped)),
        Err(_) => ProbeOutcome::Returned(Value::Null),
    })
}
