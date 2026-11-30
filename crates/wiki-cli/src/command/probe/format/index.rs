//! The rows of an index, each function under the name its row of
//! `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: a row is a tuple of its target, its label
//! and its description, and an index with no block has the empty text for
//! one.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;
use wiki_format::Link;
use wiki_format::patterns;
use wiki_pytext::text;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;
use crate::command::probe::tuple;

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "match_link_row",
        home: || any::type_name_of_val(&wiki_format::match_link_row),
        answer: match_link_row,
    },
    ProbeEntry {
        name: "parse_index",
        home: || any::type_name_of_val(&wiki_format::parse_index),
        answer: parse_index,
    },
    ProbeEntry {
        name: "reclaim_link_run",
        home: || any::type_name_of_val(&wiki_format::reclaim_link_run),
        answer: reclaim_link_run,
    },
    ProbeEntry {
        name: "render_index",
        home: || any::type_name_of_val(&wiki_format::render_index),
        answer: render_index,
    },
    ProbeEntry {
        name: "format_link",
        home: || any::type_name_of_val(&wiki_format::format_link),
        answer: format_link,
    },
    ProbeEntry {
        name: "escape_desc",
        home: || any::type_name_of_val(&wiki_format::escape_desc),
        answer: |arguments| {
            let desc = arguments.text("desc")?;
            let delimiter = arguments.text("delimiter")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::escape_desc(desc, delimiter),
            )))
        },
    },
];

/// Answers for v1's flag `repair`. No caller of v1 clears it, so the port
/// has no reader for that value, and the probe answers it from the pattern
/// the reader runs on the stripped line.
fn match_link_row(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let line = arguments.text("line")?;
    let link = if arguments.boolean("repair")? {
        wiki_format::match_link_row(line)
    } else {
        patterns::LINK_ROW
            .match_start(text::strip(line))
            .map(|found| Link {
                target: found
                    .get(1)
                    .expect("the target of a link row should take part in every match")
                    .to_owned(),
                label: found
                    .get(2)
                    .expect("the label of a link row should take part in every match")
                    .to_owned(),
                desc: found.get(3).unwrap_or_default().to_owned(),
            })
    };
    Ok(ProbeOutcome::Returned(
        link.as_ref().map_or(Value::Null, row),
    ))
}

/// Answers the block, the rows and the user content as Python's tuple.
fn parse_index(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let delimiter = arguments.text("delimiter")?;
    let index = wiki_format::parse_index(text, delimiter);
    let frontmatter = index.frontmatter.as_ref().map_or("", Frontmatter::as_str);
    Ok(ProbeOutcome::Returned(tuple(vec![
        Value::from(frontmatter),
        rows(&index.links),
        Value::from(index.user_content),
    ])))
}

/// Answers the rows and the lines after them as Python's tuple.
fn reclaim_link_run(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let body = arguments.texts("body")?;
    let (links, remainder) = wiki_format::reclaim_link_run(&body);
    Ok(ProbeOutcome::Returned(tuple(vec![
        rows(&links),
        json!(remainder),
    ])))
}

fn render_index(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let heading = arguments.text("heading")?;
    let frontmatter = Frontmatter::new(arguments.text("frontmatter")?);
    let links = arguments
        .text_tuples("links")?
        .into_iter()
        .map(|items| match items.as_slice() {
            [target, label, desc] => Ok(Link {
                target: (*target).to_owned(),
                label: (*label).to_owned(),
                desc: (*desc).to_owned(),
            }),
            _ => Err(InvalidRequestError::WrongType {
                name: "links",
                expected: "a list of tuples of a target, a label and a description",
            }),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let user_content = arguments.text("user_content")?;
    let delimiter = arguments.text("delimiter")?;
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::render_index(heading, &frontmatter, &links, user_content, delimiter),
    )))
}

fn format_link(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let target = arguments.text("target")?;
    let label = arguments.text("label")?;
    let description = arguments.text("description")?;
    let row = wiki_format::format_link(target, label, description);
    Ok(ProbeOutcome::Returned(Value::String(row)))
}

/// Returns `links` as Python's list of tuples.
fn rows(links: &[Link]) -> Value {
    Value::Array(links.iter().map(row).collect())
}

/// Returns `link` as Python's tuple of its target, its label and its
/// description.
fn row(link: &Link) -> Value {
    tuple(vec![
        Value::from(link.target.as_str()),
        Value::from(link.label.as_str()),
        Value::from(link.desc.as_str()),
    ])
}
