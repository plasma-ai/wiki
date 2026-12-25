//! Scalar quoting, resolution and construction.

use std::any;

use serde_json::Value;
use wiki_format::ConstructError;
use wiki_format::ScalarTag;

use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::quote(value).into_owned(),
    )))
}

fn unquote(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::unquote(value).into_owned(),
    )))
}

fn is_plain_safe(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    Ok(ProbeOutcome::Returned(Value::Bool(
        wiki_format::is_plain_safe(value),
    )))
}

/// Returns the implicit tag of an untagged scalar.
fn yaml_resolve(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    Ok(ProbeOutcome::Returned(Value::from(
        ScalarTag::resolve(value).as_str(),
    )))
}

/// Returns the safe constructor's exception class, or null on success.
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
