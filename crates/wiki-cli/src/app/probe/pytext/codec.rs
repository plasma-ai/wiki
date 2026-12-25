//! Python text decoding and operating system error messages.

use std::any;

use serde_json::Value;
use wiki_pytext::codec;
use wiki_pytext::codec::OSError;

use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "read_text",
        home: || any::type_name_of_val(&codec::read_text),
        answer: read_text,
    },
    ProbeEntry {
        name: "decode_replace",
        home: || any::type_name_of_val(&String::from_utf8_lossy),
        answer: decode_replace,
    },
    ProbeEntry {
        name: "os_strerror",
        home: || any::type_name_of_val(&codec::strerror),
        answer: os_strerror,
    },
    ProbeEntry {
        name: "os_error",
        home: any::type_name::<OSError>,
        answer: os_error,
    },
];

/// Reads strict UTF-8 and normalizes line endings to `\n`.
fn read_text(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    Ok(match codec::read_text(&data) {
        Ok(read) => ProbeOutcome::Returned(Value::String(read.into_owned())),
        Err(error) => ProbeOutcome::Raised {
            exception: PythonException::UnicodeDecodeError,
            text: error.to_string(),
        },
    })
}

/// Git output uses U+FFFD for invalid UTF-8 sequences.
fn decode_replace(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    Ok(ProbeOutcome::Returned(Value::String(
        String::from_utf8_lossy(&data).into_owned(),
    )))
}

fn os_strerror(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let errno = arguments.integer("errno")?;
    Ok(ProbeOutcome::Returned(Value::String(codec::strerror(
        errno,
    ))))
}

fn os_error(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let errno = arguments.integer("errno")?;
    let filename = arguments.text("filename")?.to_owned();
    Ok(ProbeOutcome::Returned(Value::String(
        OSError { errno, filename }.to_string(),
    )))
}
