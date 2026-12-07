//! The stamps of a block as v1 reads them back, each function under the
//! name the reference side's names state, and the timestamp policy a
//! request gives.
//!
//! A policy is a format and the key of a zone, `None` for UTC. A key
//! `zoneinfo` takes for no zone is answered as `None`, and a zone file that
//! cannot be used as v1's `ValueError` with its reason, as `strftime`
//! answers them; a zone whose file no folder of the search path holds is a
//! refusal (D3). A field whose first line holds no colon raises v1's
//! `IndexError`.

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
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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

/// Reads the timestamp policy of the request: its `format` in its `zone`.
///
/// Returns the answer the request takes in place of the function's where
/// v1 has no zone of the key: `None`, v1's `ValueError`, or a refusal.
pub(in crate::app::probe) fn policy(
    arguments: &mut Arguments<'_>,
) -> Result<Result<TimestampPolicy, ProbeOutcome>, InvalidRequestError> {
    let format_text = arguments.text("format")?;
    let zone_key = arguments.optional_text("zone")?;
    let Ok(format) = Format::new(format_text) else {
        return Err(InvalidRequestError::WrongType {
            name: "format",
            expected: "a format of the directives v1 takes",
        });
    };
    let zone = match zone_key.map(|key| TzInfo::zoneinfo(key, arguments.tzpath())) {
        None => TzInfo::UTC,
        Some(Ok(zone)) => zone,
        Some(Err(error @ ZoneInfoError::NotFound { .. })) => {
            return Ok(Err(ProbeOutcome::Refused(probe::chain(&error))));
        }
        Some(Err(error)) => {
            return Ok(Err(match error.reason() {
                Some(text) => ProbeOutcome::Raised {
                    exception: PythonException::ValueError,
                    text,
                },
                None => ProbeOutcome::Returned(Value::Null),
            }));
        }
    };
    Ok(Ok(TimestampPolicy {
        format,
        format_text: format_text.to_owned(),
        zone,
        zone_key: zone_key.map(str::to_owned),
    }))
}

/// Answers the `updated` stamp of the block of `text`.
fn updated_stamp(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.optional_text("text")?;
    Ok(match stamp::updated_stamp(text) {
        Ok(stamp) => ProbeOutcome::Returned(json!(stamp)),
        Err(StampError::NoKeyLine { .. }) => probe::past_list(),
    })
}

/// Answers the moment `stamp` names under the request's policy: its date
/// and time of day, its offset and its instant, the two in microseconds,
/// and whether its zone is the policy's, as Python holds it; `None` where
/// the stamp does not read.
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
    // NOTE: `strptime` gives an offset of zero the one UTC of Python's, which
    // is the policy's own zone where that is UTC.
    let zoned = match moment {
        StampMoment::Zoned(_) => true,
        StampMoment::Fixed(_) => policy.zone_key.is_none() && (offset == 0),
    };
    let fields = [
        i64::from(datetime.year()),
        i64::from(datetime.month()),
        i64::from(datetime.day()),
        i64::from(datetime.hour()),
        i64::from(datetime.minute()),
        i64::from(datetime.second()),
    ];
    Ok(ProbeOutcome::Returned(json!([
        fields,
        offset,
        datetime.timestamp_micros(),
        zoned
    ])))
}

/// Answers the texts of the two sides of a merge, each with the stamps it
/// keeps under the request's policy.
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

/// Answers whether a file whose `updated` stamp is `stamp`, last written
/// `seconds` and `nanoseconds` after the epoch, was last written by the
/// write that stamped it, under the request's policy; `None` where the
/// time, or the stamp's moment with the grace after it, falls outside the
/// years Python's `datetime` holds, where v1 raises.
///
/// The time is set on a scratch file and read back, as the reference side
/// reads it: a file system holds some times otherwise than they are set,
/// such as Linux's, which drops the fraction of a second at the first
/// second it holds.
fn last_write_stamped(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let stamp = arguments.text("stamp")?;
    let seconds = arguments.wide_integer("seconds")?;
    let nanoseconds = arguments.wide_integer("nanoseconds")?;
    let fraction = u32::try_from(nanoseconds)
        .ok()
        .filter(|&fraction| fraction < 1_000_000_000)
        .ok_or(InvalidRequestError::WrongType {
            name: "nanoseconds",
            expected: "a count of nanoseconds below a second",
        })?;
    // NOTE: A time of the system's clock holds 64 bits of seconds either
    // side of the epoch, and a fraction of a second.
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let second = if seconds < 0 {
        UNIX_EPOCH - whole
    } else {
        UNIX_EPOCH + whole
    };
    let modified = second + Duration::from_nanos(u64::from(fraction));
    let policy = match policy(arguments)? {
        Ok(policy) => policy,
        Err(outcome) => return Ok(outcome),
    };
    let folder = tree::fresh(arguments.temp()).map_err(InvalidRequestError::Unbuilt)?;
    let held = (|| {
        let page = folder.join("page.md");
        File::create(&page)?.set_modified(modified)?;
        fs::metadata(&page)?.modified()
    })();
    let removed = fs::remove_dir_all(&folder);
    let modified = held.map_err(InvalidRequestError::Unbuilt)?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(match stamp::last_write_stamped(stamp, modified, &policy) {
        Ok(stamped) => ProbeOutcome::Returned(json!(stamped)),
        Err(_) => ProbeOutcome::Returned(Value::Null),
    })
}
