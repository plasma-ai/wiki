//! The functions of the page format the probe answers for, each under the
//! name its row of `parity/format_map.toml` states.

use std::any;

use serde_json::Value;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

pub(super) mod patterns;

/// The entries, in the order of the format map.
pub(super) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "format_link",
    home: || any::type_name_of_val(&wiki_format::format_link),
    answer: format_link,
}];

fn format_link(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let target = arguments.text("target")?;
    let label = arguments.text("label")?;
    let description = arguments.text("description")?;
    let row = wiki_format::format_link(target, label, description);
    Ok(ProbeOutcome::Returned(Value::String(row)))
}
