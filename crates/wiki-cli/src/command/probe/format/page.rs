//! The split of a page into its block and its content, each function under
//! the name its row of `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: a page with no block has the empty text
//! for one, and a file with none has the line number 0 after it.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;

use crate::command::probe;
use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "extract_frontmatter",
        home: || any::type_name_of_val(&wiki_format::extract_frontmatter),
        answer: extract_frontmatter,
    },
    ProbeEntry {
        name: "parse_page",
        home: || any::type_name_of_val(&wiki_format::parse_page),
        answer: parse_page,
    },
    ProbeEntry {
        name: "replace_heading",
        home: || any::type_name_of_val(&wiki_format::replace_heading),
        answer: |arguments| {
            let content = arguments.text("content")?;
            let name = arguments.text("name")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::replace_heading(content, name).as_ref(),
            )))
        },
    },
    ProbeEntry {
        name: "body_words",
        home: || any::type_name_of_val(&wiki_format::body_words),
        answer: |arguments| {
            let text = arguments.text("text")?;
            Ok(ProbeOutcome::Returned(json!(wiki_format::body_words(text))))
        },
    },
    ProbeEntry {
        name: "render_page",
        home: || any::type_name_of_val(&wiki_format::render_page),
        answer: |arguments| {
            let frontmatter = Frontmatter::new(arguments.text("frontmatter")?);
            let content = arguments.text("content")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::render_page(&frontmatter, content),
            )))
        },
    },
];

/// Answers the block and the line after it as Python's tuple, and v1's
/// empty text and 0 for none.
fn extract_frontmatter(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let lines = arguments.texts("lines")?;
    let (frontmatter, line_number) = match wiki_format::extract_frontmatter(&lines) {
        Some((frontmatter, line_number)) => (Value::from(frontmatter.as_str()), line_number),
        None => (Value::from(""), 0),
    };
    Ok(ProbeOutcome::Returned(probe::tuple(vec![
        frontmatter,
        json!(line_number),
    ])))
}

/// Answers the block and the content as Python's tuple.
fn parse_page(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let (frontmatter, content) = wiki_format::parse_page(text);
    let frontmatter = frontmatter.as_ref().map_or("", Frontmatter::as_str);
    Ok(ProbeOutcome::Returned(probe::tuple(vec![
        Value::from(frontmatter),
        Value::from(content),
    ])))
}
