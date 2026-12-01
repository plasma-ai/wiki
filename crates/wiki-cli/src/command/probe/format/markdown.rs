//! The masks of a Markdown text and its first heading, each function under
//! the name its row of `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: a heading is v1's tuple of the index of
//! its line and its text.

use std::any;

use serde_json::Value;
use serde_json::json;

use crate::command::probe;
use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "mask_code",
        home: || any::type_name_of_val(&wiki_format::mask_code),
        answer: |arguments| {
            let text = arguments.text("text")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::mask_code(text).as_ref(),
            )))
        },
    },
    ProbeEntry {
        name: "mask_comments",
        home: || any::type_name_of_val(&wiki_format::mask_comments),
        answer: |arguments| {
            let text = arguments.text("text")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::mask_comments(text).as_ref(),
            )))
        },
    },
    ProbeEntry {
        name: "mask_indented_code",
        home: || any::type_name_of_val(&wiki_format::mask_indented_code),
        answer: |arguments| {
            let text = arguments.text("text")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::mask_indented_code(text).as_ref(),
            )))
        },
    },
    ProbeEntry {
        name: "find_heading",
        home: || any::type_name_of_val(&wiki_format::find_heading),
        answer: |arguments| {
            let text = arguments.text("text")?;
            let heading = wiki_format::find_heading(text)
                .map(|heading| probe::tuple(vec![json!(heading.line), Value::from(heading.title)]));
            Ok(ProbeOutcome::Returned(heading.unwrap_or(Value::Null)))
        },
    },
];
