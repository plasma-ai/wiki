//! The functions of the page format the probe answers for, each under the
//! name its row of `parity/format_map.toml` states.

use std::any;

use serde_json::Value;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

pub(super) mod block;
pub(super) mod grammar;
pub(super) mod index;
pub(super) mod markdown;
pub(super) mod page;
pub(super) mod patterns;
pub(super) mod read;
pub(super) mod scalar;
pub(super) mod scan;
pub(super) mod span;
pub(super) mod write;

/// The entries, in the order of the format map.
pub(super) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "_key_pattern",
    home: || any::type_name_of_val(&wiki_format::patterns::key_pattern),
    answer: key_pattern,
}];

fn key_pattern(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    Ok(ProbeOutcome::Returned(Value::String(
        wiki_format::patterns::key_pattern(key),
    )))
}
