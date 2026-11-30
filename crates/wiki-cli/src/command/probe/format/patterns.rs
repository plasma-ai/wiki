//! The patterns of the page format the probe answers for, each under the
//! name its row of `parity/format_map.toml` states.
//!
//! A request gives the text a pattern runs over, and the answer holds what
//! each operation the entry lists finds in it, as Python's `re` names the
//! operation: a match as the span of each group by its number, the whole
//! match first, and then the named groups, with every position a count of
//! code points.

use std::ops::Range;

use serde_json::Value;
use serde_json::json;
use wiki_format::patterns;

use crate::command::probe::ProbeOutcome;
use crate::command::probe::points;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// One pattern the probe answers for.
pub(in crate::command::probe) struct PatternEntry {
    /// The name a request asks for the pattern under.
    pub(in crate::command::probe) name: &'static str,
    /// The Rust path of the static that holds the pattern.
    pub(in crate::command::probe) home: &'static str,
    /// Returns the text of the pattern.
    pub(in crate::command::probe) text: fn() -> &'static str,
    /// The letters of the flags the pattern is compiled under, of `i`, `m`,
    /// `s` and `x` in that order.
    pub(in crate::command::probe) flags: &'static str,
    /// The operations an answer holds, by the names of Python's `re`.
    pub(in crate::command::probe) operations: &'static [&'static str],
    /// Runs the operations on the text of one request.
    pub(in crate::command::probe) answer:
        fn(&mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError>,
}

/// Makes the entry of a hand scanner, which answers under the name of its
/// static with the operations it offers:
/// `scanner!(FENCE_OPEN, ["match"], fence_open)`.
macro_rules! scanner {
    ($name:ident, $operations:expr, $answer:ident) => {
        PatternEntry {
            name: stringify!($name),
            home: concat!("wiki_format::patterns::", stringify!($name)),
            text: || patterns::$name.as_str(),
            flags: "",
            operations: &$operations,
            answer: $answer,
        }
    };
}

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[PatternEntry] = &[
    scanner!(ESCAPED_WIKILINK, ["search"], escaped_wikilink),
    scanner!(FENCE_OPEN, ["match"], fence_open),
    scanner!(CODE_SPAN, ["finditer"], code_span),
];

fn escaped_wikilink(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let found = patterns::ESCAPED_WIKILINK
        .search(text)
        .map_or(Value::Null, |whole| spelled(text, &[whole]));
    Ok(ProbeOutcome::Returned(json!({"search": found})))
}

/// Answers the whole match beside the fence the scanner returns: the pattern
/// is anchored, so the match runs from the start of the text to the end of
/// the fence.
fn fence_open(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let found = patterns::FENCE_OPEN
        .match_start(text)
        .map_or(Value::Null, |fence| spelled(text, &[0..fence.end, fence]));
    Ok(ProbeOutcome::Returned(json!({"match": found})))
}

/// Answers the opening run of backticks beside each span the scanner
/// returns: group 1 of the pattern is the run a match opens with.
fn code_span(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let found: Vec<Value> = patterns::CODE_SPAN
        .finditer(text)
        .map(|whole| {
            let ticks = text[whole.clone()]
                .bytes()
                .take_while(|byte| *byte == b'`')
                .count();
            let opening = whole.start..whole.start + ticks;
            spelled(text, &[whole, opening])
        })
        .collect();
    Ok(ProbeOutcome::Returned(json!({"finditer": found})))
}

/// Returns a match of a pattern with no named group as the spec states it:
/// the span of each group, the whole match first, and no named group.
fn spelled(text: &str, groups: &[Range<usize>]) -> Value {
    let spans: Vec<Value> = groups
        .iter()
        .map(|span| json!([points(text, span.start), points(text, span.end)]))
        .collect();
    json!([spans, []])
}
