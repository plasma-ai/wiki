//! Frontmatter field reads.
//!
//! Missing values return null and line numbers start at one. If a collection
//! has no colon on its key line, report Python's `IndexError` at the field
//! read. For inputs outside the engine's preconditions, report that error
//! before calling the reader.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;
use wiki_format::LineKey;
use wiki_format::ReadFieldError;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::format::block;
use crate::app::probe::format::scan;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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
            Ok(field(block.read_field(key)))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_name",
        home: || any::type_name_of_val(&Frontmatter::name),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            Ok(field(block.name()))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_title",
        home: || any::type_name_of_val(&Frontmatter::title),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            Ok(field(block.title()))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_desc",
        home: || any::type_name_of_val(&Frontmatter::desc),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            Ok(field(block.desc()))
        },
    },
    ProbeEntry {
        name: "read_frontmatter_category",
        home: || any::type_name_of_val(&Frontmatter::category),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            Ok(field(block.category()))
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
            Ok(ProbeOutcome::Returned(probe::mapping(items)))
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

fn field(read: Result<impl Into<Value>, ReadFieldError>) -> ProbeOutcome {
    match read {
        Ok(value) => ProbeOutcome::Returned(value.into()),
        Err(ReadFieldError::NoKeyLine(_)) => probe::past_list(),
    }
}

/// Pairs each control character's `U+XXXX` spelling with its short escape,
/// or null if it has none.
fn quoted_controls(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let controls: Vec<Value> = block
        .quoted_controls(key)
        .into_iter()
        .map(|control| {
            let escape = wiki_format::short_escape(control).map(|letter| format!("\\{letter}"));
            probe::tuple(vec![
                Value::from(format!("U+{:04X}", u32::from(control))),
                json!(escape),
            ])
        })
        .collect();
    Ok(ProbeOutcome::Returned(Value::from(controls)))
}

/// An input shorter than the block can raise Python's `IndexError`.
fn field_line_ranges(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let lines = arguments.texts("lines")?;
    let fields = arguments.texts("fields")?;
    let block_lines: Vec<&str> = block.as_str().split('\n').collect();
    if wiki_format::end_line(&block_lines) > lines.len().max(1) {
        return Ok(probe::past_list());
    }
    let ranges = block.field_line_ranges(&lines, &fields);
    Ok(ProbeOutcome::Returned(scan::set(&ranges)))
}

/// A multiline key can leave the line parser without a colon on the first line.
fn is_unset_field(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let first_line = block
        .field_text(key)
        .and_then(|text| text.split('\n').next());
    if block.scalar_fields().is_none() && first_line.is_some_and(|line| !line.contains(':')) {
        return Ok(probe::past_list());
    }
    Ok(ProbeOutcome::Returned(Value::Bool(
        block.is_unset_field(key),
    )))
}
