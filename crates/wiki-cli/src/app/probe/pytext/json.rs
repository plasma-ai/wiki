//! Python's `json`: v1's strict and bounded readers, the plain reader with
//! the `repr` of what it reads, and the writer.

use std::any;

use serde_json::Value;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::LoadError;
use wiki_pytext::json::StrictLoadError;

use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::TAG;
use crate::app::probe::format::patterns;
use crate::app::probe::format::patterns::Operation;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// The entries: v1's readers in the order of the format map, then Python's
/// own in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "strict_loads",
        home: || any::type_name_of_val(&json::strict_loads),
        answer: strict_loads,
    },
    ProbeEntry {
        name: "bounded_loads",
        home: || any::type_name_of_val(&json::loads),
        answer: bounded_loads,
    },
    ProbeEntry {
        name: "json_repr",
        home: || any::type_name_of_val(&json::Value::py_repr),
        answer: json_repr,
    },
    ProbeEntry {
        name: "json_dumps",
        home: || any::type_name_of_val(&json::dumps),
        answer: json_dumps,
    },
];

/// The pattern v1's strict reader counts the nesting of a text with, under
/// the name its row of the format map states, with the one operation v1
/// calls on it.
pub(in crate::app::probe) const PATTERNS: &[PatternEntry] = &[PatternEntry {
    name: "JSON_NESTING_TOKEN",
    home: "wiki_pytext::json::NESTING_TOKEN",
    text: Some(|| json::NESTING_TOKEN.as_str()),
    flags: || json::NESTING_TOKEN.flags(),
    operations: &[Operation::Finditer],
    answer: |arguments| patterns::operated(&json::NESTING_TOKEN, &[Operation::Finditer], arguments),
}];

/// Answers the value v1's strict reader reads from `text`, in the form of
/// an answer: an object as a tagged mapping of its pairs.
fn strict_loads(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(match json::strict_loads(text) {
        Ok(value) => ProbeOutcome::Written(json::dumps(&answered(value), DumpOptions::default())),
        Err(error) => ProbeOutcome::Raised {
            exception: match error {
                StrictLoadError::Syntax(_) => PythonException::JSONDecodeError,
                StrictLoadError::Nesting
                | StrictLoadError::Constant(_)
                | StrictLoadError::TooLarge
                | StrictLoadError::DuplicateKey(_)
                | StrictLoadError::LoneSurrogate(_) => PythonException::ValueError,
            },
            text: error.to_string(),
        },
    })
}

/// Answers as v1's bounded reader does: a lone surrogate and nesting past
/// the bound raise the same exception as a syntax error.
fn bounded_loads(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(match json::loads(text) {
        Ok(value) => ProbeOutcome::Written(json::dumps(&answered(value), DumpOptions::default())),
        Err(error) => ProbeOutcome::Raised {
            exception: match error {
                LoadError::Digits(_) => PythonException::ValueError,
                LoadError::Syntax(_) | LoadError::UnheldSurrogate(_) | LoadError::TooDeep => {
                    PythonException::JSONDecodeError
                }
            },
            text: error.to_string(),
        },
    })
}

/// Answers the `repr` of the value `json.loads` reads from `text`.
fn json_repr(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(match json::loads(text) {
        Ok(value) => ProbeOutcome::Returned(Value::String(value.py_repr())),
        Err(error) => not_loaded(&error),
    })
}

/// Answers the text `json.dumps` writes for the value `json.loads` reads
/// from `text`, under the options of the request.
fn json_dumps(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let options = DumpOptions {
        indent: arguments.optional_count("indent")?,
        sort_keys: arguments.boolean("sort_keys")?,
        ensure_ascii: arguments.boolean("ensure_ascii")?,
    };
    Ok(match json::loads(text) {
        Ok(value) => ProbeOutcome::Returned(Value::String(json::dumps(&value, options))),
        Err(error) => not_loaded(&error),
    })
}

/// Returns `value` in the form of an answer, as the reference side writes a
/// value: a `dict` as an object of [`TAG`] and its pairs as `items`.
pub(in crate::app::probe) fn answered(value: json::Value) -> json::Value {
    match value {
        json::Value::List(items) => json::Value::List(items.into_iter().map(answered).collect()),
        json::Value::Dict(pairs) => {
            let items = pairs
                .into_iter()
                .map(|(key, item)| json::Value::List(vec![json::Value::Str(key), answered(item)]))
                .collect();
            json::Value::Dict(vec![
                (TAG.to_owned(), json::Value::Str("map".to_owned())),
                ("items".to_owned(), json::Value::List(items)),
            ])
        }
        scalar => scalar,
    }
}

/// Returns the answer of a plain read that failed with `error`: the
/// exception Python raises, or a refusal where the engine's limit stops a
/// text Python reads.
fn not_loaded(error: &LoadError) -> ProbeOutcome {
    let exception = match error {
        LoadError::Syntax(_) => PythonException::JSONDecodeError,
        LoadError::Digits(_) => PythonException::ValueError,
        LoadError::UnheldSurrogate(_) | LoadError::TooDeep => {
            return ProbeOutcome::Refused(error.to_string());
        }
    };
    ProbeOutcome::Raised {
        exception,
        text: error.to_string(),
    }
}
