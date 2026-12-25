//! Frontmatter line grammar.
//!
//! Positions count code points, with -1 for a missing position. Inputs that
//! violate the Rust parser's preconditions receive Python's `IndexError`
//! before the parser runs.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Comments;
use wiki_format::FlowDepth;
use wiki_format::Nulls;
use wiki_format::Quote;
use wiki_pytext::text;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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
        return Ok(probe::past_list());
    }
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::properties(indicator),
    )))
}

/// Returns the final depth and any open quote.
fn flow_depth(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let depth = arguments.count("depth")?;
    let quote = quote(arguments, "quote")?;
    let reached = wiki_format::flow_depth(text, FlowDepth { depth, quote });
    let quote = reached.quote.map(|quote| quote.as_char().to_string());
    Ok(ProbeOutcome::Returned(probe::tuple(vec![
        json!(reached.depth),
        json!(quote),
    ])))
}

fn collection_text(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let key_line = text.split('\n').next().unwrap_or_default();
    if !key_line.contains(':') {
        return Ok(probe::past_list());
    }
    Ok(ProbeOutcome::Returned(json!(wiki_format::collection_text(
        text
    ))))
}

/// Accepts the two sets of null spellings used by the Python reader.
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
        return Ok(probe::past_list());
    }
    Ok(ProbeOutcome::Returned(Value::from(
        wiki_format::is_valueless(indicator, body, nulls),
    )))
}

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

/// Returns the inline comment and the comment lines.
fn field_comments(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let indicator = arguments.text("indicator")?;
    let body = arguments.text("body")?;
    if !indicator.contains(':') {
        return Ok(probe::past_list());
    }
    let (tail, lines) = wiki_format::field_comments(indicator, body);
    Ok(ProbeOutcome::Returned(probe::tuple(vec![
        Value::from(tail),
        Value::from(lines),
    ])))
}

/// Python returns -1 for empty input. The Rust parser requires at least one line.
fn end_line(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let lines = arguments.texts("lines")?;
    if lines.is_empty() {
        return Ok(ProbeOutcome::Returned(json!(-1)));
    }
    Ok(ProbeOutcome::Returned(json!(wiki_format::end_line(&lines))))
}

/// Converts both the starting position and the result between code points and bytes.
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

/// Accepts a single quote character or null.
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
    at.map_or(json!(-1), |at| json!(probe::points(value, at)))
}

/// Returns the `IndexError` Python raises for an index past a text's end.
fn past_text() -> ProbeOutcome {
    ProbeOutcome::Raised {
        exception: PythonException::IndexError,
        text: "string index out of range".to_owned(),
    }
}
