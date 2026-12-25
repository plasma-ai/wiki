//! Python float formatting and abbreviated word counts.

use std::any;

use serde_json::Value;
use wiki_pytext::float;

use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "format_words",
        home: || any::type_name_of_val(&float::format_words),
        answer: format_words,
    },
    ProbeEntry {
        name: "float_repr",
        home: || any::type_name_of_val(&float::py_float_repr),
        answer: |arguments| on_double(arguments, float::py_float_repr),
    },
    ProbeEntry {
        name: "float_format_1f",
        home: || any::type_name_of_val(&float::format_one_decimal),
        answer: |arguments| on_double(arguments, float::format_one_decimal),
    },
];

fn format_words(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let count =
        u64::try_from(arguments.count("count")?).expect("a count read as 64 bits should fit u64");
    Ok(ProbeOutcome::Returned(Value::String(float::format_words(
        count,
    ))))
}

fn on_double(
    arguments: &mut Arguments<'_>,
    write: fn(f64) -> String,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.double("value")?;
    Ok(ProbeOutcome::Returned(Value::String(write(value))))
}
