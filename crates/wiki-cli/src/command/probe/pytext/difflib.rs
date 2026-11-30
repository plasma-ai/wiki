//! Python's unified diff of two sequences of lines.

use std::any;

use serde_json::json;
use wiki_pytext::difflib;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The entries: Python's own, in the order of the reference side's names.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "unified_diff",
    home: || any::type_name_of_val(&difflib::unified_diff),
    answer: unified_diff,
}];

fn unified_diff(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let a = arguments.texts("a")?;
    let b = arguments.texts("b")?;
    Ok(ProbeOutcome::Returned(json!(difflib::unified_diff(&a, &b))))
}
