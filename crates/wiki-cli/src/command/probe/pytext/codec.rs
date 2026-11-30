//! What Python says of bytes it reads and of a failed call into the
//! operating system: a read in text mode, a decode that replaces what does
//! not decode, and the text of an `OSError`.

use std::any;

use serde_json::Value;
use wiki_pytext::codec;
use wiki_pytext::codec::OSError;
use wiki_pytext::text;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::PythonException;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The entries, in the order of the reference side's names.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "read_text",
        home: || any::type_name_of_val(&codec::decode_utf8),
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

/// Answers the text a read of `data` in text mode returns, as v1 reads a
/// file: decoded as UTF-8, with its line ends written as `\n`.
fn read_text(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let data = arguments.bytes("data")?;
    Ok(match codec::decode_utf8(&data) {
        Ok(decoded) => ProbeOutcome::Returned(Value::String(
            text::universal_newlines(decoded).into_owned(),
        )),
        Err(error) => ProbeOutcome::Raised {
            exception: PythonException::UnicodeDecodeError,
            text: error.to_string(),
        },
    })
}

/// Answers `data` decoded as UTF-8 with each sequence that does not decode
/// replaced by U+FFFD, as v1 decodes what git gives it.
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
