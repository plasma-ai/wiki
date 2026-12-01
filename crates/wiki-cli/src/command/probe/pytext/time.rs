//! Python's `datetime` and `zoneinfo`, as v1 writes a stamp and reads one
//! back: `strftime`, `strptime`, and the pattern `strptime` reads by.
//!
//! A failure is answered as `None`, as the reference side answers it, since
//! v1 reads these errors alike: a zone of no key or of a file that holds no
//! TZif data, an instant outside the years Python holds, a text that does
//! not read. A zone file that does not read is answered so too, though there
//! v1 prints Python's own error and not the line of a zone it does not know.
//! A zone whose file no folder of the search path holds is a refusal, and so
//! are a zone file `zoneinfo` reads otherwise than RFC 8536, one jiff
//! refuses, such as one shorter than its headers count, one the engine's own
//! second read of it does not take, and a format whose pattern the regex gateway does
//! not compile.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;

use crate::command::probe;
use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The entries, in the order of the reference side's names.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "strftime",
        home: || any::type_name_of_val(&DateTime::strftime),
        answer: strftime,
    },
    ProbeEntry {
        name: "strptime",
        home: || any::type_name_of_val(&DateTime::strptime),
        answer: strptime,
    },
    ProbeEntry {
        name: "strptime_pattern",
        home: || any::type_name_of_val(&Format::pattern),
        answer: strptime_pattern,
    },
];

/// Answers the instant `instant`, in seconds since the epoch, written in
/// `format` in `zone`, a key of `zoneinfo` or `None` for UTC.
fn strftime(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let format = format(arguments)?;
    let instant = arguments.wide_integer("instant")?;
    let zone = arguments.optional_text("zone")?;
    let tz = match zone.map(|key| TzInfo::zoneinfo(key, arguments.tzpath())) {
        None => TzInfo::UTC,
        Some(Ok(tz)) => tz,
        Some(Err(
            error @ (ZoneInfoError::NotFound { .. }
            | ZoneInfoError::Unsupported { .. }
            | ZoneInfoError::Unparsed { .. }
            | ZoneInfoError::Damaged { .. }),
        )) => {
            return Ok(ProbeOutcome::Refused(probe::chain(&error)));
        }
        Some(Err(_)) => return Ok(ProbeOutcome::Returned(Value::Null)),
    };
    let stamp = DateTime::fromtimestamp(instant, &tz)
        .ok()
        .and_then(|moment| moment.strftime(&format).ok());
    Ok(ProbeOutcome::Returned(Value::from(stamp)))
}

/// Answers what `data_string` reads as in `format`: the date and the time,
/// the offset in microseconds or `None` for a naive datetime, and the text
/// the datetime is written in `format` again.
fn strptime(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("data_string")?;
    let format = format(arguments)?;
    let moment = match DateTime::strptime(text, &format) {
        Ok(moment) => moment,
        Err(error @ StrptimeError::Uncompiled(_)) => {
            return Ok(ProbeOutcome::Refused(probe::chain(&error)));
        }
        Err(_) => return Ok(ProbeOutcome::Returned(Value::Null)),
    };
    let fields = [
        i64::from(moment.year()),
        i64::from(moment.month()),
        i64::from(moment.day()),
        i64::from(moment.hour()),
        i64::from(moment.minute()),
        i64::from(moment.second()),
    ];
    let offset = moment.offset().map(|offset| offset.microseconds());
    // NOTE: A stamp `strptime` reads holds an offset of less than a day,
    // which `strftime` writes.
    let stamp = moment.strftime(&format).ok();
    Ok(ProbeOutcome::Returned(json!([fields, offset, stamp])))
}

/// Answers the pattern a text in `format` is read by.
fn strptime_pattern(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let format = format(arguments)?;
    Ok(ProbeOutcome::Returned(Value::from(format.pattern())))
}

/// Reads the argument of the parameter `format`, a timestamp format of the
/// directives v1 takes.
fn format(arguments: &mut Arguments<'_>) -> Result<Format, InvalidRequestError> {
    let Ok(format) = Format::new(arguments.text("format")?) else {
        return Err(InvalidRequestError::WrongType {
            name: "format",
            expected: "a format of the directives v1 takes",
        });
    };
    Ok(format)
}
