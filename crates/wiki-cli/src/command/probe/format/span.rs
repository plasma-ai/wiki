//! The span of a field of a frontmatter block, and the check that a repair
//! keeps a block whole, each function under the name its row of
//! `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: a span is v1's tuple of two positions, a
//! position is a count of code points, and the key lines are v1's mapping of
//! each block line to its key. The line grammar's search can run out of the
//! backtracking engine's stack, which Python's cannot, and that is answered
//! as a refusal. Where v1 splits the key line of a field past its end, which
//! no caller of v1's meets, the answer is the `IndexError` v1 raises, and
//! the engine's function is not called.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::BlockKind;
use wiki_format::FieldValue;
use wiki_format::Frontmatter;
use wiki_format::ScalarStyle;
use wiki_pytext::re::SearchError;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::TAG;
use crate::command::probe::chain;
use crate::command::probe::past_list;
use crate::command::probe::points;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;
use crate::command::probe::tuple;

/// The mark of a mapping of Python's.
const MAP: &str = "map";

/// The keys whose quoted values v1 scans for lines a quote folds in, in
/// v1's order.
const OWNED: [&str; 3] = ["name", "created", "updated"];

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
            Ok(searched(block.field_text(key), |text| json!(text)))
        },
    },
    ProbeEntry {
        name: "field_line",
        home: || any::type_name_of_val(&Frontmatter::field_line),
        answer: |arguments| {
            let block = Frontmatter::new(arguments.text("frontmatter")?);
            let key = arguments.text("key")?;
            Ok(searched(block.field_line(key), |line| json!(line)))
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
            Ok(searched(block.field_span(key), |span| {
                span.map(|span| {
                    tuple(vec![
                        json!(points(text, span.start)),
                        json!(points(text, span.end)),
                    ])
                })
                .into()
            }))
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
    let splits = match splits_past_a_key_line(&before, &after) {
        Ok(splits) => splits,
        Err(error) => return Ok(ProbeOutcome::Refused(chain(&error))),
    };
    if splits {
        return Ok(past_list());
    }
    let breaks = wiki_format::repair_breaks_frontmatter(&before, &after);
    Ok(searched(breaks, Value::Bool))
}

/// Returns whether v1 splits the key line of a field of `before` past its
/// end: where it scans a quoted value the tool owns whose field it reads
/// with no colon on its first line, before a value scanned earlier folds a
/// line in.
///
/// v1 reads such a field where the line grammar finds no key line for a
/// key the block holds, as in a mapping no writer can address, and where
/// the field's key line is the last line of a block with no closing fence.
/// No caller of v1's repairs either block.
fn splits_past_a_key_line(before: &Frontmatter, after: &Frontmatter) -> Result<bool, SearchError> {
    let read = before.block();
    let written = after.block();
    let breaks = !written.issues.is_empty() && read.issues.is_empty();
    if breaks || written.kind == BlockKind::Invalid || read.kind != BlockKind::Mapping {
        return Ok(false);
    }
    for key in OWNED {
        let quoted = matches!(
            read.field(key),
            Some(FieldValue::Scalar(scalar))
                if matches!(scalar.style, ScalarStyle::DoubleQuoted | ScalarStyle::SingleQuoted)
        );
        if !quoted {
            continue;
        }
        let field = before.field_text(key)?.unwrap_or_default();
        let key_line = field.split('\n').next().unwrap_or_default();
        if !key_line.contains(':') {
            return Ok(true);
        }
        if wiki_format::folds_structure(field) {
            return Ok(false);
        }
    }
    Ok(false)
}

/// Answers what a search of the line grammar returned, as `answer` writes
/// it, or the engine's refusal where the search ran out of its stack.
fn searched<T>(found: Result<T, SearchError>, answer: impl FnOnce(T) -> Value) -> ProbeOutcome {
    match found {
        Ok(found) => ProbeOutcome::Returned(answer(found)),
        Err(error) => ProbeOutcome::Refused(chain(&error)),
    }
}
