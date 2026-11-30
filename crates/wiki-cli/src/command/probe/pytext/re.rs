//! Python's `re`: the operations of a compiled pattern, and `escape`.
//!
//! An operation takes the pattern, the letters of its flags and the text,
//! as the reference side's functions of the same names do. A pattern that
//! does not compile is answered as Python raises, or as a refusal where the
//! gateway does not run it.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_pytext::re;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Flags;
use wiki_pytext::re::InvalidReplacementError;
use wiki_pytext::re::Match;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::Replacement;

use crate::command::probe::Entry;
use crate::command::probe::Exception;
use crate::command::probe::Outcome;
use crate::command::probe::chain;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The key that marks a value JSON has no form for, as the spec states.
const TAG: &str = "~";

/// The mark of a tuple.
const TUPLE: &str = "tuple";

/// The entries, in the order of the reference side's names.
pub(in crate::command::probe) const ENTRIES: &[Entry] = &[
    Entry {
        name: "re_search",
        home: || any::type_name_of_val(&Pattern::search),
        answer: search,
    },
    Entry {
        name: "re_match",
        home: || any::type_name_of_val(&Pattern::match_start),
        answer: match_start,
    },
    Entry {
        name: "re_fullmatch",
        home: || any::type_name_of_val(&Pattern::fullmatch),
        answer: fullmatch,
    },
    Entry {
        name: "re_finditer",
        home: || any::type_name_of_val(&Pattern::finditer),
        answer: finditer,
    },
    Entry {
        name: "re_findall",
        home: || any::type_name_of_val(&Pattern::findall),
        answer: findall,
    },
    Entry {
        name: "re_split",
        home: || any::type_name_of_val(&Pattern::split),
        answer: split,
    },
    Entry {
        name: "re_sub",
        home: || any::type_name_of_val(&Pattern::sub),
        answer: sub,
    },
    Entry {
        name: "re_escape",
        home: || any::type_name_of_val(&re::escape),
        answer: escape,
    },
];

fn search(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        found(pattern, text, pattern.search(text).as_ref())
    })
}

fn match_start(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        found(pattern, text, pattern.match_start(text).as_ref())
    })
}

fn fullmatch(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        found(pattern, text, pattern.fullmatch(text).as_ref())
    })
}

fn finditer(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        let matches: Vec<Value> = pattern
            .finditer(text)
            .map(|matched| spelled(pattern, text, &matched))
            .collect();
        json!(matches)
    })
}

/// Answers Python's list: the flat list of the gateway where the pattern has
/// at most one group, and a tuple of the groups of each match otherwise.
fn findall(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| {
        let found = pattern.findall(text);
        if pattern.groups() < 2 {
            return json!(found);
        }
        let tuples: Vec<Value> = found
            .chunks(pattern.groups())
            .map(|groups| json!({TAG: TUPLE, "items": groups}))
            .collect();
        json!(tuples)
    })
}

fn split(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
    on_pattern(arguments, |pattern, text| json!(pattern.split(text)))
}

/// Answers as Python's `sub` does, which reads the pattern before the
/// replacement.
fn sub(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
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
        Err(error @ InvalidReplacementError::Invalid { .. }) => {
            return Ok(Outcome::Raised {
                exception: Exception::PatternError,
                text: error.to_string(),
            });
        }
        // NOTE: the text is Python's, which an answer of `IndexError` is held
        //   to whole. A group name is an identifier, which its `repr` quotes
        //   and leaves as it is.
        Err(InvalidReplacementError::UnknownGroup { name }) => {
            return Ok(Outcome::Raised {
                exception: Exception::IndexError,
                text: format!("unknown group name '{name}'"),
            });
        }
    };
    Ok(Outcome::Returned(Value::String(
        pattern.sub(&replacement, text).into_owned(),
    )))
}

fn escape(arguments: &mut Arguments<'_>) -> Result<Outcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(Outcome::Returned(Value::String(
        re::escape(text).into_owned(),
    )))
}

/// Answers with what `operate` makes of the pattern of a request, compiled
/// under its flags, and of its text: or as Python does where the pattern
/// does not compile.
fn on_pattern(
    arguments: &mut Arguments<'_>,
    operate: impl FnOnce(&Pattern, &str) -> Value,
) -> Result<Outcome, InvalidRequestError> {
    let source = arguments.text("pattern")?;
    let flags = flags(arguments)?;
    let text = arguments.text("text")?;
    Ok(match Pattern::new(source, flags) {
        Ok(pattern) => Outcome::Returned(operate(&pattern, text)),
        Err(error) => uncompiled(&error),
    })
}

/// Returns the flags the letters of the argument `flags` name: `i`, `m`,
/// `s` and `x`.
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

/// Returns the answer for a pattern that does not compile: Python's error
/// where Python does not compile it either, and a refusal where the gateway
/// does not run it.
fn uncompiled(error: &CompileError) -> Outcome {
    match error {
        CompileError::Invalid { .. } => Outcome::Raised {
            exception: Exception::PatternError,
            text: error.to_string(),
        },
        CompileError::Unsupported { .. } | CompileError::Native(_) => {
            Outcome::Refused(chain(error))
        }
    }
}

/// Returns a match, or none, as the spec states it.
fn found(pattern: &Pattern, text: &str, matched: Option<&Match<'_, '_>>) -> Value {
    matched.map_or(Value::Null, |matched| spelled(pattern, text, matched))
}

/// Returns a match as the spec states it: the span of each group by its
/// number, the whole match first, then each named group with its span, every
/// position a count of code points.
fn spelled(pattern: &Pattern, text: &str, matched: &Match<'_, '_>) -> Value {
    let spans: Vec<Value> = (0..=pattern.groups())
        .map(|group| {
            matched.span(group).map_or(Value::Null, |span| {
                json!([points(text, span.start), points(text, span.end)])
            })
        })
        .collect();
    let named: Vec<Value> = pattern
        .group_names()
        .map(|(name, group)| json!([name, spans[group]]))
        .collect();
    json!([spans, named])
}

/// Returns how many code points of `text` come before the byte offset `at`.
fn points(text: &str, at: usize) -> usize {
    text[..at].chars().count()
}
