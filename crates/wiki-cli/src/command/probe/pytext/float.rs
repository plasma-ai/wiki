//! Python's text of a float, and v1's abbreviation of a word count.

use std::any;

use serde_json::Value;
use wiki_pytext::float;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The entries: v1's function under the name its row of the format map
/// states, then Python's own in the order of the reference side's names.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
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

/// Answers what `write` writes for the double of the parameter `value`.
fn on_double(
    arguments: &mut Arguments<'_>,
    write: fn(f64) -> String,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.double("value")?;
    Ok(ProbeOutcome::Returned(Value::String(write(value))))
}
