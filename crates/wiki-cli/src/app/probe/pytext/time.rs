//! Date and time formatting, parsing and time zone lookup.
//!
//! An unparseable stamp or an instant outside Python's year range returns
//! null. A pattern the regex engine cannot compile is a refusal.

use std::any;
use std::path::PathBuf;

use serde_json::Value;
use serde_json::json;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;
use wiki_pytext::time::tzif;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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
    ProbeEntry {
        name: "refusal",
        home: || any::type_name_of_val(&tzif::refusal),
        answer: refusal,
    },
];

/// Formats a Unix timestamp in seconds, using UTC for a null zone.
fn strftime(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let format = format(arguments.text("format")?)?;
    let instant = arguments.wide_integer("instant")?;
    let key = arguments.optional_text("zone")?;
    let tz = match zone(key, &arguments.config.tzpath) {
        Ok(tz) => tz,
        Err(outcome) => return Ok(outcome),
    };
    let stamp = DateTime::fromtimestamp(instant, &tz)
        .ok()
        .map(|moment| moment.strftime(&format));
    Ok(ProbeOutcome::Returned(Value::from(stamp)))
}

/// Returns the date and time, offset in microseconds and reformatted stamp.
/// The offset is null for a naive datetime.
fn strptime(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("data_string")?;
    let format = format(arguments.text("format")?)?;
    let moment = match DateTime::strptime(text, &format) {
        Ok(moment) => moment,
        Err(error @ StrptimeError::Uncompiled(_)) => {
            return Ok(ProbeOutcome::Refused(probe::chain(&error)));
        }
        Err(_) => return Ok(ProbeOutcome::Returned(Value::Null)),
    };
    let offset = moment.offset().map(|offset| offset.microseconds());
    let stamp = moment.strftime(&format);
    Ok(ProbeOutcome::Returned(json!([
        fields(&moment),
        offset,
        stamp
    ])))
}

fn strptime_pattern(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let format = format(arguments.text("format")?)?;
    Ok(ProbeOutcome::Returned(Value::from(format.pattern())))
}

/// Returns the reason a TZif file cannot supply timestamps, or null.
fn refusal(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    let reason = tzif::refusal(&data).map(|reason| reason.to_string());
    Ok(ProbeOutcome::Returned(Value::from(reason)))
}

pub(in crate::app::probe) fn format(text: &str) -> Result<Format, InvalidRequestError> {
    let Ok(format) = Format::new(text) else {
        return Err(InvalidRequestError::WrongType {
            name: "format",
            expected: "a format of the directives v1 takes",
        });
    };
    Ok(format)
}

/// A missing zone file is a refusal because Python can fall back to `tzdata`.
/// An invalid key returns null. An unreadable or malformed file raises `ValueError`.
pub(in crate::app::probe) fn zone(
    key: Option<&str>,
    tzpath: &[PathBuf],
) -> Result<TzInfo, ProbeOutcome> {
    let Some(key) = key else {
        return Ok(TzInfo::UTC);
    };
    TzInfo::zoneinfo(key, tzpath).map_err(|error| match error {
        ZoneInfoError::NotFound { .. } => ProbeOutcome::Refused(probe::chain(&error)),
        error => match error.reason() {
            Some(text) => ProbeOutcome::Raised {
                exception: PythonException::ValueError,
                text,
            },
            None => ProbeOutcome::Returned(Value::Null),
        },
    })
}

pub(in crate::app::probe) fn fields(moment: &DateTime) -> [i64; 6] {
    [
        i64::from(moment.year()),
        i64::from(moment.month()),
        i64::from(moment.day()),
        i64::from(moment.hour()),
        i64::from(moment.minute()),
        i64::from(moment.second()),
    ]
}
