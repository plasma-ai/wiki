//! How a scalar is quoted, read and resolved, which the probe answers for
//! under the names the format map states, and the strict reader's resolver
//! and constructor under names of their own.

use std::any;

use serde_json::Value;
use wiki_format::ConstructError;
use wiki_format::ScalarTag;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::PythonException;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The text of the `OverflowError` Python raises where it turns an integer
/// too large for a double into one.
const FLOAT_OVERFLOW: &str = "int too large to convert to float";

/// The entries, in the order of the format map, and then the two of the
/// strict reader's loader.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "quote",
        home: || any::type_name_of_val(&wiki_format::quote),
        answer: quote,
    },
    ProbeEntry {
        name: "unquote",
        home: || any::type_name_of_val(&wiki_format::unquote),
        answer: unquote,
    },
    ProbeEntry {
        name: "_is_plain_safe",
        home: || any::type_name_of_val(&wiki_format::is_plain_safe),
        answer: is_plain_safe,
    },
    ProbeEntry {
        name: "yaml_resolve",
        home: || any::type_name_of_val(&ScalarTag::resolve),
        answer: yaml_resolve,
    },
    ProbeEntry {
        name: "yaml_constructs",
        home: || any::type_name_of_val(&ScalarTag::construct),
        answer: yaml_constructs,
    },
];

fn quote(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    Ok(match wiki_format::quote(value) {
        Ok(quoted) => ProbeOutcome::Returned(Value::from(quoted.into_owned())),
        Err(error) => raised(error),
    })
}

fn unquote(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::unquote(value).into_owned(),
    )))
}

fn is_plain_safe(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    Ok(match wiki_format::is_plain_safe(value) {
        Ok(safe) => ProbeOutcome::Returned(Value::Bool(safe)),
        Err(error) => raised(error),
    })
}

/// Answers the tag the loader resolves a value to where its text states
/// none, as `Resolver.resolve` gives it.
fn yaml_resolve(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    Ok(ProbeOutcome::Returned(Value::from(
        ScalarTag::resolve(value).as_str(),
    )))
}

/// Answers the name of the class of the error the loader's safe constructor
/// raises on a value once it is resolved, or null where it builds a value.
fn yaml_constructs(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    let class = ScalarTag::construct(value).err().map(|error| match error {
        ConstructError::NoDigits
        | ConstructError::TooManyDigits
        | ConstructError::Date
        | ConstructError::Time
        | ConstructError::Offset
        | ConstructError::UnreadFloat => "ValueError",
        ConstructError::FloatOverflow => "OverflowError",
        ConstructError::NoConstructor => "ConstructorError",
        ConstructError::UnreadBool => "KeyError",
    });
    Ok(ProbeOutcome::Returned(
        class.map_or(Value::Null, Value::from),
    ))
}

/// Answers the error a writer passes on as the `OverflowError` the Python
/// tool raises: the one error a value that passes the tests of white space
/// can meet.
pub(in crate::command::probe) fn raised(error: ConstructError) -> ProbeOutcome {
    debug_assert_eq!(error, ConstructError::FloatOverflow);
    ProbeOutcome::Raised {
        exception: PythonException::OverflowError,
        text: FLOAT_OVERFLOW.to_owned(),
    }
}
