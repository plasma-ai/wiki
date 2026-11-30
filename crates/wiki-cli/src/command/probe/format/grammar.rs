//! The line grammar of a frontmatter block, each function under the name its
//! row of `parity/format_map.toml` states.
//!
//! An answer is in Python's shape: a position is a count of code points, and
//! one v1 does not find is -1. Where v1 indexes past the end of a text or a
//! list, which no caller of v1's does, the answer is the `IndexError` v1
//! raises, and the engine's function is not called: a key line with no
//! colon, an empty value whose opening quote v1 reads, and a start at the end
//! of a value.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Comments;
use wiki_format::FlowDepth;
use wiki_format::Nulls;
use wiki_format::Quote;
use wiki_pytext::text;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::PythonException;
use crate::command::probe::points;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;
use crate::command::probe::tuple;

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "fold_lines",
        home: || any::type_name_of_val(&wiki_format::fold_lines),
        answer: |arguments| {
            let text = arguments.text("text")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::fold_lines(text),
            )))
        },
    },
    ProbeEntry {
        name: "_uncommented",
        home: || any::type_name_of_val(&wiki_format::uncommented),
        answer: uncommented,
    },
    ProbeEntry {
        name: "_properties",
        home: || any::type_name_of_val(&wiki_format::properties),
        answer: properties,
    },
    ProbeEntry {
        name: "_flow_depth",
        home: || any::type_name_of_val(&wiki_format::flow_depth),
        answer: flow_depth,
    },
    ProbeEntry {
        name: "_collection_text",
        home: || any::type_name_of_val(&wiki_format::collection_text),
        answer: collection_text,
    },
    ProbeEntry {
        name: "_line_value",
        home: || any::type_name_of_val(&wiki_format::line_value),
        answer: |arguments| {
            let line = arguments.text("line")?;
            Ok(ProbeOutcome::Returned(Value::from(
                wiki_format::line_value(line).into_owned(),
            )))
        },
    },
    ProbeEntry {
        name: "_is_valueless",
        home: || any::type_name_of_val(&wiki_format::is_valueless),
        answer: is_valueless,
    },
    ProbeEntry {
        name: "_comment_lines",
        home: || any::type_name_of_val(&wiki_format::comment_lines),
        answer: comment_lines,
    },
    ProbeEntry {
        name: "_field_comments",
        home: || any::type_name_of_val(&wiki_format::field_comments),
        answer: field_comments,
    },
    ProbeEntry {
        name: "_end_line",
        home: || any::type_name_of_val(&wiki_format::end_line),
        answer: end_line,
    },
    ProbeEntry {
        name: "_key_of",
        home: || any::type_name_of_val(&wiki_format::key_of),
        answer: |arguments| {
            let line = arguments.text("line")?;
            Ok(ProbeOutcome::Returned(json!(wiki_format::key_of(line))))
        },
    },
    ProbeEntry {
        name: "_closing_quote",
        home: || any::type_name_of_val(&wiki_format::closing_quote),
        answer: |arguments| from_start(arguments, wiki_format::closing_quote),
    },
    ProbeEntry {
        name: "_flow_close",
        home: || any::type_name_of_val(&wiki_format::flow_close),
        answer: |arguments| from_start(arguments, wiki_format::flow_close),
    },
    ProbeEntry {
        name: "_quote_close",
        home: || any::type_name_of_val(&wiki_format::quote_close),
        answer: quote_close,
    },
];

fn uncommented(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let quote = quote(arguments, "quote")?;
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::uncommented(text, quote),
    )))
}

fn properties(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let indicator = arguments.text("indicator")?;
    if !indicator.contains(':') {
        return Ok(past_list());
    }
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::properties(indicator),
    )))
}

/// Answers the depth and the quote as Python's tuple, the quote as its
/// character or `None`; v1's optional bound is the bounded walk.
fn flow_depth(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let depth = arguments.count("depth")?;
    let quote = quote(arguments, "quote")?;
    let bound = arguments.optional_count("bound")?;
    let from = FlowDepth { depth, quote };
    let reached = match bound {
        None => wiki_format::flow_depth(text, from),
        Some(bound) => wiki_format::flow_depth_bounded(text, from, bound),
    };
    let quote = reached.quote.map(|quote| quote.as_char().to_string());
    Ok(ProbeOutcome::Returned(tuple(vec![
        json!(reached.depth),
        json!(quote),
    ])))
}

fn collection_text(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let key_line = text.split('\n').next().unwrap_or_default();
    if !key_line.contains(':') {
        return Ok(past_list());
    }
    Ok(ProbeOutcome::Returned(json!(wiki_format::collection_text(
        text
    ))))
}

/// Answers for one of v1's two tuples of nulls, the spellings the enum
/// stands for.
fn is_valueless(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let indicator = arguments.text("indicator")?;
    let body = arguments.text("body")?;
    let nulls = match arguments.text_tuple("nulls")?.as_slice() {
        ["", "''", "\"\""] => Nulls::Blank,
        ["", "null"] => Nulls::Null,
        _ => {
            return Err(InvalidRequestError::WrongType {
                name: "nulls",
                expected: "one of the two tuples of nulls v1 gives",
            });
        }
    };
    if !indicator.contains(':') {
        return Ok(past_list());
    }
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::is_valueless(indicator, body, nulls),
    )))
}

/// Answers for v1's flag `indented`, the comment lines the enum stands for.
fn comment_lines(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let body = arguments.text("body")?;
    let comments = if arguments.boolean("indented")? {
        Comments::Any
    } else {
        Comments::Unindented
    };
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::comment_lines(body, comments),
    )))
}

/// Answers the comment and the lines as Python's tuple.
fn field_comments(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let indicator = arguments.text("indicator")?;
    let body = arguments.text("body")?;
    if !indicator.contains(':') {
        return Ok(past_list());
    }
    let (tail, lines) = wiki_format::field_comments(indicator, body);
    Ok(ProbeOutcome::Returned(tuple(vec![
        Value::from(tail),
        Value::from(lines),
    ])))
}

/// Answers -1 for no lines, as v1 does, though no caller of v1's gives none
/// and the engine's function takes one at least.
fn end_line(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let lines = arguments.texts("lines")?;
    if lines.is_empty() {
        return Ok(ProbeOutcome::Returned(json!(-1)));
    }
    Ok(ProbeOutcome::Returned(json!(wiki_format::end_line(&lines))))
}

/// Answers a function of `value` and `start`, which is given and answered
/// as a count of code points.
fn from_start(
    arguments: &mut Arguments<'_>,
    function: fn(&str, usize) -> Option<usize>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    let start = arguments.count("start")?;
    if start >= text::len(value) {
        return Ok(past_text());
    }
    let at = function(value, text::offset(value, start));
    Ok(ProbeOutcome::Returned(position(value, at)))
}

fn quote_close(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let value = arguments.text("value")?;
    if value.is_empty() {
        return Ok(past_text());
    }
    let at = wiki_format::quote_close(value);
    Ok(ProbeOutcome::Returned(position(value, at)))
}

/// Returns the argument of the parameter `name`, the character of a quote
/// or `None`.
fn quote(
    arguments: &mut Arguments<'_>,
    name: &'static str,
) -> Result<Option<Quote>, InvalidRequestError> {
    let Some(given) = arguments.optional_text(name)? else {
        return Ok(None);
    };
    let mut chars = given.chars();
    match (chars.next().and_then(Quote::of), chars.next()) {
        (Some(quote), None) => Ok(Some(quote)),
        _ => Err(InvalidRequestError::WrongType {
            name,
            expected: "a quote or null",
        }),
    }
}

/// Returns the position `at` of `value` as Python counts it, or -1 for none.
fn position(value: &str, at: Option<usize>) -> Value {
    at.map_or(json!(-1), |at| json!(points(value, at)))
}

/// Returns the `IndexError` Python raises for an index past a list's end, as
/// v1's split of a key line at its colon does for a line with none.
fn past_list() -> ProbeOutcome {
    ProbeOutcome::Raised {
        exception: PythonException::IndexError,
        text: "list index out of range".to_owned(),
    }
}

/// Returns the `IndexError` Python raises for an index past a text's end.
fn past_text() -> ProbeOutcome {
    ProbeOutcome::Raised {
        exception: PythonException::IndexError,
        text: "string index out of range".to_owned(),
    }
}
