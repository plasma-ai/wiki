//! The span of a field of a frontmatter block, and the check that a repair
//! keeps a block whole, each function under the name its row of
//! `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: a span is v1's tuple of two positions, a
//! position is a count of code points, and the key lines are v1's mapping of
//! each block line to its key. Where v1 splits the key line of a field past
//! its end, the check errs at v1's step, and the answer is the `IndexError`
//! v1 raises.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;
use wiki_format::RepairError;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::TAG;
use crate::command::probe::past_list;
use crate::command::probe::points;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;
use crate::command::probe::tuple;

/// The mark of a mapping of Python's.
const MAP: &str = "map";

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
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
                json!({TAG: MAP, "items": items})
            });
            Ok(ProbeOutcome::Returned(json!(keys)))
        },
    },
    ProbeEntry {
        name: "_block_end",
        home: || any::type_name_of_val(&Frontmatter::block_end),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let end = points(block.as_str(), block.block_end());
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
                tuple(vec![
                    json!(points(text, span.start)),
                    json!(points(text, span.end)),
                ])
            });
            Ok(ProbeOutcome::Returned(span.into()))
        },
    },
];

/// Answers whether a repair breaks a block, or the `IndexError` v1 raises
/// where it splits a field's key line past its end.
fn repair_breaks_frontmatter(
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let before = Frontmatter::new(arguments.text("before")?);
    let after = Frontmatter::new(arguments.text("after")?);
    Ok(
        match wiki_format::repair_breaks_frontmatter(&before, &after) {
            Ok(breaks) => ProbeOutcome::Returned(Value::Bool(breaks)),
            Err(RepairError::NoKeyLine(_)) => past_list(),
        },
    )
}
