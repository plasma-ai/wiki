//! The character tables of Python's `str` and `re`, and its normal form C.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_pytext::unicode;
use wiki_pytext::unicode::CharMap;
use wiki_pytext::unicode::CharSet;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// Makes the entry of a character table, which answers under the name of
/// its static: `table!(held, WHITESPACE)` for a set, and
/// `table!(mapped, LOWER, text)` for a mapping, with the function that
/// spells what the mapping maps to as code points.
macro_rules! table {
    ($answer:ident, $name:ident $(, $spell:ident)?) => {
        ProbeEntry {
            name: stringify!($name),
            home: || concat!("wiki_pytext::unicode::", stringify!($name)),
            answer: |arguments| $answer(&unicode::$name, arguments $(, $spell)?),
        }
    };
}

/// The entries: the character tables in the order the harness lists them,
/// then the functions.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    table!(held, WHITESPACE),
    table!(held, LINE_BREAK),
    table!(held, PRINTABLE),
    table!(held, ALPHA),
    table!(held, ALNUM),
    table!(held, DECIMAL),
    table!(held, IDENTIFIER_START),
    table!(held, IDENTIFIER_CONTINUE),
    table!(held, CASED),
    table!(held, CASE_IGNORABLE),
    table!(mapped, LOWER, text),
    table!(mapped, CASEFOLD, text),
    table!(mapped, DECIMAL_VALUE, digit),
    table!(mapped, RE_LOWER, character),
    table!(mapped, RE_UPPER, character),
    table!(mapped, RE_CASES, characters),
    ProbeEntry {
        name: "nfc",
        home: || any::type_name_of_val(&unicode::nfc),
        answer: nfc,
    },
];

/// Returns the code points from `first` through `last` that `set` holds, as
/// ranges of a first and a last code point, no two of which touch.
///
/// Every character of the span is looked up by itself, so the answer is what
/// the lookup makes of each one and not what the set lists.
fn held(set: &CharSet, arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for point in arguments.code_point("first")?..=arguments.code_point("last")? {
        if !char::from_u32(point).is_some_and(|c| set.contains(c)) {
            continue;
        }
        match ranges.last_mut() {
            Some((_, last)) if *last + 1 == point => *last = point,
            _ => ranges.push((point, point)),
        }
    }
    Ok(ProbeOutcome::Returned(json!(ranges)))
}

/// Returns the code points from `first` through `last` that `map` holds, each
/// with the code points it maps to.
fn mapped<V: Copy>(
    map: &CharMap<V>,
    arguments: &mut Arguments<'_>,
    spell: fn(V) -> Vec<u32>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let entries: Vec<(u32, Vec<u32>)> = (arguments.code_point("first")?
        ..=arguments.code_point("last")?)
        .filter_map(|point| Some((point, spell(map.get(char::from_u32(point)?)?))))
        .collect();
    Ok(ProbeOutcome::Returned(json!(entries)))
}

fn nfc(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(ProbeOutcome::Returned(Value::String(
        unicode::nfc(text).into_owned(),
    )))
}

/// Returns the code points of `text`.
fn text(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).collect()
}

/// Returns the code point of `c`, as the one thing a mapping maps to.
fn character(c: char) -> Vec<u32> {
    vec![u32::from(c)]
}

/// Returns the code points of `characters`.
fn characters(characters: &[char]) -> Vec<u32> {
    characters.iter().copied().map(u32::from).collect()
}

/// Returns `digit`, as the one thing a mapping maps to.
fn digit(digit: u8) -> Vec<u32> {
    vec![u32::from(digit)]
}
