//! Python regex operations and user pattern validation.
//!
//! An invalid pattern raises Python's exception. A pattern that the Rust
//! engine cannot support is a refusal.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_pytext::re;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Flags;
use wiki_pytext::re::InvalidReplacementError;
use wiki_pytext::re::LineSearch;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::Replacement;

use crate::app::matching;
use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::PythonException;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "re_search",
        home: || any::type_name_of_val(&Pattern::search),
        answer: search,
    },
    ProbeEntry {
        name: "re_match",
        home: || any::type_name_of_val(&Pattern::match_start),
        answer: match_start,
    },
    ProbeEntry {
        name: "re_fullmatch",
        home: || any::type_name_of_val(&Pattern::fullmatch),
        answer: fullmatch,
    },
    ProbeEntry {
        name: "re_finditer",
        home: || any::type_name_of_val(&Pattern::finditer),
        answer: finditer,
    },
    ProbeEntry {
        name: "re_findall",
        home: || any::type_name_of_val(&Pattern::findall),
        answer: findall,
    },
    ProbeEntry {
        name: "re_split",
        home: || any::type_name_of_val(&Pattern::split),
        answer: split,
    },
    ProbeEntry {
        name: "re_sub",
        home: || any::type_name_of_val(&Pattern::sub),
        answer: sub,
    },
    ProbeEntry {
        name: "re_escape",
        home: || any::type_name_of_val(&re::escape),
        answer: escape,
    },
    ProbeEntry {
        name: "regex_verdict",
        home: || any::type_name_of_val(&Pattern::new),
        answer: verdict,
    },
];

fn search(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        probe::found(pattern, text, pattern.search(text).as_ref())
    })
}

fn match_start(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        probe::found(pattern, text, pattern.match_start(text).as_ref())
    })
}

fn fullmatch(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        probe::found(pattern, text, pattern.fullmatch(text).as_ref())
    })
}

fn finditer(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        let matches: Vec<Value> = pattern
            .finditer(text)
            .map(|matched| probe::spelled(pattern, text, &matched))
            .collect();
        json!(matches)
    })
}

/// Python groups captures into tuples only when the pattern has multiple groups.
fn findall(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        let found = pattern.findall(text);
        if pattern.groups() < 2 {
            return json!(found);
        }
        let tuples: Vec<Value> = found
            .chunks(pattern.groups())
            .map(|groups| probe::tuple(groups.iter().map(|group| json!(group)).collect()))
            .collect();
        json!(tuples)
    })
}

fn split(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| json!(pattern.split(text)))
}

/// Python compiles the pattern before checking the replacement.
fn sub(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let source = arguments.text("pattern")?;
    let flags = flags(arguments)?;
    let text = arguments.text("text")?;
    let repl = arguments.text("repl")?;
    let pattern = match Pattern::new(source, flags) {
        Ok(pattern) => pattern,
        Err(error) => return Ok(uncompiled(&error)),
    };
    let replacement = match Replacement::new(repl, &pattern) {
        Ok(replacement) => replacement,
        Err(error) => {
            let exception = match error {
                InvalidReplacementError::Invalid { .. } => PythonException::PatternError,
                InvalidReplacementError::Digits(_) => PythonException::ValueError,
                InvalidReplacementError::UnknownGroup { .. } => PythonException::IndexError,
            };
            return Ok(ProbeOutcome::Raised {
                exception,
                text: error.to_string(),
            });
        }
    };
    Ok(ProbeOutcome::Returned(Value::String(
        pattern.sub(&replacement, text).into_owned(),
    )))
}

fn escape(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(ProbeOutcome::Returned(Value::String(
        re::escape(text).into_owned(),
    )))
}

/// Returns `wiki match` hints and three verdicts per input. Search runs both
/// directly and through the line filter. Name validation uses a full match.
///
/// Invalid patterns give null verdicts because the error wording depends on
/// the regex library. Exceeding Python's integer digit limit raises `ValueError`.
fn verdict(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let source = arguments.text("pattern")?;
    let flags = flags(arguments)?;
    let texts = arguments.texts("texts")?;
    let hints: Vec<&str> = match re::hints(source) {
        Ok(hints) => hints.into_iter().map(matching::hint_line).collect(),
        Err(error) => return Ok(uncompiled(&error)),
    };
    let pattern = match Pattern::new(source, flags) {
        Ok(pattern) => pattern,
        Err(CompileError::Invalid { .. }) => {
            return Ok(ProbeOutcome::Returned(json!([hints, null])));
        }
        Err(error @ CompileError::Digits(_)) => return Ok(uncompiled(&error)),
        Err(error) => return Ok(ProbeOutcome::Refused(probe::chain(&error))),
    };
    let search = LineSearch::new(pattern);
    let pattern = search.pattern();
    let mut verdicts = Vec::with_capacity(texts.len());
    for text in texts {
        let found = pattern.try_is_match(text);
        let filtered = search.try_is_match(text);
        let whole = pattern.try_fullmatch(text);
        match (found, filtered, whole) {
            (Ok(found), Ok(filtered), Ok(whole)) => {
                verdicts.push(json!([found, filtered, whole.is_some()]));
            }
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
                return Ok(ProbeOutcome::Refused(probe::chain(&error)));
            }
        }
    }
    Ok(ProbeOutcome::Returned(json!([hints, verdicts])))
}

/// Compiles the request's pattern and runs one operation on its text.
fn on_pattern(
    arguments: &mut Arguments<'_>,
    operate: impl FnOnce(&Pattern, &str) -> Value,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let source = arguments.text("pattern")?;
    let flags = flags(arguments)?;
    let text = arguments.text("text")?;
    Ok(match Pattern::new(source, flags) {
        Ok(pattern) => ProbeOutcome::Returned(operate(&pattern, text)),
        Err(error) => uncompiled(&error),
    })
}

fn flags(arguments: &mut Arguments<'_>) -> Result<Flags, InvalidRequestError> {
    let mut flags = Flags::default();
    for letter in arguments.text("flags")?.chars() {
        match letter {
            'i' => flags.ignore_case = true,
            'm' => flags.multiline = true,
            's' => flags.dot_all = true,
            'x' => flags.verbose = true,
            _ => {
                return Err(InvalidRequestError::WrongType {
                    name: "flags",
                    expected: "letters of i, m, s and x",
                });
            }
        }
    }
    Ok(flags)
}

fn uncompiled(error: &CompileError) -> ProbeOutcome {
    match error {
        CompileError::Invalid { .. } => ProbeOutcome::Raised {
            exception: PythonException::PatternError,
            text: error.to_string(),
        },
        CompileError::Digits(_) => ProbeOutcome::Raised {
            exception: PythonException::ValueError,
            text: error.to_string(),
        },
        CompileError::Unsupported { .. } | CompileError::Native(_) => {
            ProbeOutcome::Refused(probe::chain(error))
        }
    }
}
