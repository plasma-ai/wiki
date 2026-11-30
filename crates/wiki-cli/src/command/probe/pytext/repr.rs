//! Python's `repr` of a `str`.

use std::any;

use serde_json::Value;
use wiki_pytext::repr;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The entries, in the order of the reference side's names.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "py_repr",
    home: || any::type_name_of_val(&repr::py_repr),
    answer: py_repr,
}];

fn py_repr(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(ProbeOutcome::Returned(Value::String(repr::py_repr(text))))
}
