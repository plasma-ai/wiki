//! Field spans and frontmatter repair checks.
//!
//! Spans are pairs of code point offsets. Key lines map line numbers to keys.
//! A missing colon on a key line can raise Python's `IndexError`.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;
use wiki_format::RepairError;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "repair_breaks_frontmatter",
        home: || any::type_name_of_val(&wiki_format::repair_breaks_frontmatter),
        answer: repair_breaks_frontmatter,
    },
    ProbeEntry {
        name: "field_text",
        home: || any::type_name_of_val(&Frontmatter::field_text),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let key = arguments.text("key")?;
            Ok(ProbeOutcome::Returned(json!(block.field_text(key))))
        },
    },
    ProbeEntry {
        name: "field_line",
        home: || any::type_name_of_val(&Frontmatter::field_line),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let key = arguments.text("key")?;
            Ok(ProbeOutcome::Returned(json!(block.field_line(key))))
        },
    },
    ProbeEntry {
        name: "_key_at",
        home: || any::type_name_of_val(&Frontmatter::key_at),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let keys = block.key_at().map(|keys| {
                let items: Vec<Value> = keys.iter().map(|(line, key)| json!([line, key])).collect();
                probe::mapping(items)
            });
            Ok(ProbeOutcome::Returned(json!(keys)))
        },
    },
    ProbeEntry {
        name: "_block_end",
        home: || any::type_name_of_val(&Frontmatter::block_end),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let end = probe::points(block.as_str(), block.block_end());
            Ok(ProbeOutcome::Returned(json!(end)))
        },
    },
    ProbeEntry {
        name: "_field_span",
        home: || any::type_name_of_val(&Frontmatter::field_span),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let key = arguments.text("key")?;
            let text = block.as_str();
            let span = block.field_span(key).map(|span| {
                probe::tuple(vec![
                    json!(probe::points(text, span.start)),
                    json!(probe::points(text, span.end)),
                ])
            });
            Ok(ProbeOutcome::Returned(span.into()))
        },
    },
];

fn repair_breaks_frontmatter(
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let before = Frontmatter::new(arguments.text("before")?);
    let after = Frontmatter::new(arguments.text("after")?);
    Ok(
        match wiki_format::repair_breaks_frontmatter(&before, &after) {
            Ok(breaks) => ProbeOutcome::Returned(Value::Bool(breaks)),
            Err(RepairError::NoKeyLine(_)) => probe::past_list(),
        },
    )
}
