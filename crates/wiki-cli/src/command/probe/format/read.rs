//! The readers of a frontmatter block's fields, each function under the name
//! its row of `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: no value is `None`, a control character
//! is v1's tuple of its code point and its escape, the fields of a block are
//! v1's mapping of each key to the text, style and tag of its scalar, and a
//! line of a file counts from 1. Where v1 splits a key line at a colon it
//! does not hold, or reads a line past the end of the lines it is given,
//! the answer is the `IndexError` v1 raises, and the engine's function is
//! not called.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::FieldValue;
use wiki_format::Frontmatter;
use wiki_format::LineKey;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::TAG;
use crate::command::probe::format::block;
use crate::command::probe::format::scan;
use crate::command::probe::past_list;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;
use crate::command::probe::tuple;

/// The mark of a mapping of Python's.
const MAP: &str = "map";

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "is_collection_field",
        home: || any::type_name_of_val(&Frontmatter::is_collection_field),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let key = arguments.text("key")?;
            Ok(ProbeOutcome::Returned(Value::Bool(
                block.is_collection_field(key),
            )))
        },
    },
    ProbeEntry {
        name: "quoted_controls",
        home: || any::type_name_of_val(&Frontmatter::quoted_controls),
        answer: quoted_controls,
    },
    ProbeEntry {
        name: "comment_cuts_desc",
        home: || any::type_name_of_val(&Frontmatter::comment_cuts_desc),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            Ok(ProbeOutcome::Returned(Value::Bool(
                block.comment_cuts_desc(),
            )))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_field",
        home: || any::type_name_of_val(&Frontmatter::read_field),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let key = arguments.text("key")?;
            if splits_past_a_key_line(&block, key) {
                return Ok(past_list());
            }
            Ok(ProbeOutcome::Returned(json!(block.read_field(key))))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_name",
        home: || any::type_name_of_val(&Frontmatter::name),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            if splits_past_a_key_line(&block, "name") {
                return Ok(past_list());
            }
            Ok(ProbeOutcome::Returned(json!(block.name())))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_title",
        home: || any::type_name_of_val(&Frontmatter::title),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            if splits_past_a_key_line(&block, "title") {
                return Ok(past_list());
            }
            Ok(ProbeOutcome::Returned(Value::from(block.title())))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_desc",
        home: || any::type_name_of_val(&Frontmatter::desc),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            if splits_past_a_key_line(&block, "desc") {
                return Ok(past_list());
            }
            Ok(ProbeOutcome::Returned(json!(block.desc())))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_category",
        home: || any::type_name_of_val(&Frontmatter::category),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            if splits_past_a_key_line(&block, "category") {
                return Ok(past_list());
            }
            Ok(ProbeOutcome::Returned(Value::from(block.category())))
        },
    },
    ProbeEntry {
        name: "field_value",
        home: || any::type_name_of_val(&wiki_format::field_value),
        answer: |arguments| {
            let line = arguments.text("line")?;
            let key = match arguments.optional_text("key")? {
                None => LineKey::Grammar,
                Some("") => LineKey::Unkeyed,
                Some(key) => LineKey::Composed(key),
            };
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::field_value(line, key).into_owned(),
            )))
        },
    },
    ProbeEntry {
        name: "line_keys",
        home: || any::type_name_of_val(&Frontmatter::line_keys),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let items: Vec<Value> = block
                .line_keys()
                .iter()
                .map(|(line, key)| json!([line, key]))
                .collect();
            Ok(ProbeOutcome::Returned(json!({TAG: MAP, "items": items})))
        },
    },
    ProbeEntry {
        name: "field_line_ranges",
        home: || any::type_name_of_val(&Frontmatter::field_line_ranges),
        answer: field_line_ranges,
    },
    ProbeEntry {
        name: "join_lines",
        home: || any::type_name_of_val(&wiki_format::join_lines),
        answer: |arguments| {
            let text = arguments.text("text")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::join_lines(text),
            )))
        },
    },
    ProbeEntry {
        name: "_scalar_fields",
        home: || any::type_name_of_val(&Frontmatter::scalar_fields),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let fields = block.scalar_fields().map(block::fields);
            Ok(ProbeOutcome::Returned(fields.into()))
        },
    },
    ProbeEntry {
        name: "_read_field_lines",
        home: || any::type_name_of_val(&Frontmatter::read_field_lines),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let key = arguments.text("key")?;
            Ok(ProbeOutcome::Returned(json!(block.read_field_lines(key))))
        },
    },
    ProbeEntry {
        name: "_is_unset_field",
        home: || any::type_name_of_val(&Frontmatter::is_unset_field),
        answer: is_unset_field,
    },
];

/// Answers the control characters of a quoted value as v1's tuples of the
/// code point, as `U+` and four or more hexadecimal digits, and the escape
/// the writer spells the character with, or `None` where it has no letter.
fn quoted_controls(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let controls: Vec<Value> = block
        .quoted_controls(key)
        .into_iter()
        .map(|control| {
            let escape = wiki_format::short_escape(control).map(|letter| format!("\\{letter}"));
            tuple(vec![
                Value::from(format!("U+{:04X}", u32::from(control))),
                json!(escape),
            ])
        })
        .collect();
    Ok(ProbeOutcome::Returned(Value::from(controls)))
}

/// Answers the lines of the fields of some keys as v1's set, or the
/// `IndexError` v1 raises where `lines` ends above a line of the block it
/// reads.
fn field_line_ranges(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let lines = arguments.texts("lines")?;
    let fields = arguments.texts("fields")?;
    let block_lines: Vec<&str> = block.as_str().split('\n').collect();
    if wiki_format::end_line(&block_lines) > lines.len().max(1) {
        return Ok(past_list());
    }
    let ranges = block.field_line_ranges(&lines, &fields);
    Ok(ProbeOutcome::Returned(scan::set(&ranges)))
}

/// Answers whether `key` is unset, or the `IndexError` v1 raises where the
/// line grammar reads the block and the first line of the field of `key`
/// holds no colon, as where `key` holds a line break. No caller of v1's asks
/// for such a key.
fn is_unset_field(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let first_line = block
        .field_text(key)
        .and_then(|text| text.split('\n').next());
    if block.scalar_fields().is_none() && first_line.is_some_and(|line| !line.contains(':')) {
        return Ok(past_list());
    }
    Ok(ProbeOutcome::Returned(Value::Bool(
        block.is_unset_field(key),
    )))
}

/// Returns whether v1 splits the key line of the field of `key` at a colon it
/// does not hold: where a strict reader composes the value of `key` as a
/// collection, and the line the composed block names as its key line holds
/// no colon. v1 reads every collection's text from after that colon, and in
/// a body two byte order marks open it names each key line a character
/// early, which is the line above it. A page can hold such a body, and
/// `wiki search` reads `tags` of every page.
fn splits_past_a_key_line(block: &Frontmatter, key: &str) -> bool {
    // TODO: drop this guard and the colon test in `Frontmatter::read_field`
    // once v1 reads such a collection without raising, because the engine
    // reads no value where v1 fails the command, a difference the registry
    // does not hold.
    let collection = block
        .scalar_fields()
        .and_then(|fields| fields.iter().find(|field| field.key == key))
        .is_some_and(|field| matches!(field.value, FieldValue::Collection));
    let key_line = block
        .field_text(key)
        .and_then(|text| text.split('\n').next());
    collection && key_line.is_some_and(|line| !line.contains(':'))
}
