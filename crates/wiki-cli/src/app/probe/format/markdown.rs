//! Markdown masks and the first heading's line index and text.

use std::any;

use serde_json::Value;
use serde_json::json;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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
