//! What a strict reader composes from a frontmatter block, each function
//! under the name its row of `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: the five parts of a composed block as
//! v1's tuple, a kind and a cause as v1's words, a style as the indicator
//! PyYAML gives it, and a key that is no scalar as the empty text.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Block;
use wiki_format::BlockIssue;
use wiki_format::BlockKind;
use wiki_format::Field;
use wiki_format::FieldValue;
use wiki_format::Frontmatter;
use wiki_format::IssueCause;
use wiki_format::ScalarStyle;

use crate::command::probe;
use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::TAG;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The mark of a mapping of Python's.
const MAP: &str = "map";

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "is_nonmapping_frontmatter",
        home: || any::type_name_of_val(&Frontmatter::is_nonmapping),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            Ok(ProbeOutcome::Returned(Value::Bool(block.is_nonmapping())))
        },
    },
    ProbeEntry {
        name: "is_unaddressable_frontmatter",
        home: || any::type_name_of_val(&Frontmatter::is_unaddressable),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            Ok(ProbeOutcome::Returned(Value::Bool(
                block.is_unaddressable(),
            )))
        },
    },
    ProbeEntry {
        name: "frontmatter_issues",
        home: || any::type_name_of_val(&Frontmatter::issues),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let issues: Vec<Value> = block.issues().iter().map(issue).collect();
            Ok(ProbeOutcome::Returned(Value::from(issues)))
        },
    },
    ProbeEntry {
        name: "_nested_too_deep",
        home: || any::type_name_of_val(&wiki_format::nested_too_deep),
        answer: |arguments| {
            let body = arguments.text("body")?;
            Ok(ProbeOutcome::Returned(json!(wiki_format::nested_too_deep(
                body
            ))))
        },
    },
    ProbeEntry {
        name: "_compose_block",
        home: || any::type_name_of_val(&Block::compose),
        answer: compose_block,
    },
    ProbeEntry {
        name: "_continues_a_scalar",
        home: || any::type_name_of_val(&wiki_format::continues_a_scalar),
        answer: |arguments| {
            let line = arguments.text("line")?;
            Ok(ProbeOutcome::Returned(Value::Bool(
                wiki_format::continues_a_scalar(line),
            )))
        },
    },
];

/// Answers a composed block as v1's tuple of five: the kind, the fields as
/// a mapping of each key to its text, style and tag or to `None` for a
/// collection, the findings, the key lines and whether a node is aliased.
fn compose_block(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let block = Block::compose(arguments.text("frontmatter")?);
    let kind = match block.kind {
        BlockKind::Mapping => "mapping",
        BlockKind::Empty => "empty",
        BlockKind::NonMapping => "nonmapping",
        BlockKind::Invalid => "invalid",
    };
    let keys = block
        .keys
        .iter()
        .map(|key| {
            probe::tuple(vec![
                json!(key.key.as_deref().unwrap_or("")),
                json!(key.line),
            ])
        })
        .collect();
    Ok(ProbeOutcome::Returned(probe::tuple(vec![
        Value::from(kind),
        fields(&block.fields),
        probe::tuple(block.issues.iter().map(issue).collect()),
        probe::tuple(keys),
        Value::Bool(block.aliased),
    ])))
}

/// Returns the fields of a block as v1's mapping of each key to the text,
/// the style and the tag of its scalar, or to `None` for a collection.
pub(in crate::command::probe) fn fields(fields: &[Field]) -> Value {
    let items: Vec<Value> = fields
        .iter()
        .map(|field| {
            let value = match &field.value {
                FieldValue::Scalar(scalar) => probe::tuple(vec![
                    Value::from(scalar.text.as_str()),
                    style(scalar.style),
                    Value::from(scalar.tag.as_str()),
                ]),
                FieldValue::Collection => Value::Null,
            };
            json!([field.key, value])
        })
        .collect();
    json!({TAG: MAP, "items": items})
}

/// Returns a finding as v1's tuple of its line, its reason and its cause.
pub(in crate::command::probe) fn issue(issue: &BlockIssue) -> Value {
    let cause = match issue.cause {
        IssueCause::Parse => "parse",
        IssueCause::Escape => "escape",
        IssueCause::NonMapping => "nonmapping",
        IssueCause::NonScalarKey => "nonscalar_key",
        IssueCause::DuplicateKey => "duplicate_key",
    };
    probe::tuple(vec![
        json!(issue.line),
        Value::from(issue.reason.as_str()),
        Value::from(cause),
    ])
}

/// Returns a style as v1 holds it: the quote or the indicator of the
/// scalar, or `None` for a plain one.
fn style(style: ScalarStyle) -> Value {
    match style {
        ScalarStyle::Plain => Value::Null,
        ScalarStyle::SingleQuoted => Value::from("'"),
        ScalarStyle::DoubleQuoted => Value::from("\""),
        ScalarStyle::Literal => Value::from("|"),
        ScalarStyle::Folded => Value::from(">"),
    }
}
