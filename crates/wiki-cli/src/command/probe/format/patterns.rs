//! The patterns of the page format the probe answers for, each under the
//! name its row of `parity/format_map.toml` states.
//!
//! A request gives the text a pattern runs over, and the answer holds what
//! each operation the entry lists finds in it, as Python's `re` names the
//! operation: a match as the span of each group by its number, the whole
//! match first, and then the named groups, with every position a count of
//! code points. A pattern built for a key also takes the key, and its
//! answer holds the text it built, as `pattern`.

use std::ops::Range;

use serde_json::Value;
use serde_json::json;
use wiki_format::patterns;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::command::probe::PatternEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::found;
use crate::command::probe::points;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;
use crate::command::probe::spelled;

/// The four operations of `re` a compiled pattern answers.
pub(in crate::command::probe) const OPERATIONS: [&str; 4] =
    ["search", "match", "fullmatch", "finditer"];

/// The key a pattern built for a key is built for where `--list` reads its
/// flags.
const ANY_KEY: &str = "";

/// Makes the entry of a static of the gateway, which answers under its name
/// with every operation: `gateway!(LINK_ROW)`.
macro_rules! gateway {
    ($name:ident) => {
        PatternEntry {
            name: stringify!($name),
            home: concat!("wiki_format::patterns::", stringify!($name)),
            text: Some(|| patterns::$name.as_str()),
            flags: || patterns::$name.flags(),
            operations: &OPERATIONS,
            answer: |arguments| operated(&patterns::$name, arguments),
        }
    };
}

/// Makes the entry of a hand scanner, which answers under the name of its
/// static with the operations it offers:
/// `scanner!(FENCE_OPEN, ["match"], fence_open)`.
macro_rules! scanner {
    ($name:ident, $operations:expr, $answer:ident) => {
        PatternEntry {
            name: stringify!($name),
            home: concat!("wiki_format::patterns::", stringify!($name)),
            text: Some(|| patterns::$name.as_str()),
            flags: Flags::default,
            operations: &$operations,
            answer: $answer,
        }
    };
}

/// Makes the entry of a function that builds a pattern for a key, which
/// answers under its name with every operation and the text it built:
/// `built!(key_value, patterns::key_value(ANY_KEY), key_value)`.
macro_rules! built {
    ($name:ident, $flags:expr, $answer:ident) => {
        PatternEntry {
            name: stringify!($name),
            home: concat!("wiki_format::patterns::", stringify!($name)),
            text: None,
            flags: || $flags.flags(),
            operations: &OPERATIONS,
            answer: $answer,
        }
    };
}

/// The entries, in the order of the format map.
pub(in crate::command::probe) const ENTRIES: &[PatternEntry] = &[
    gateway!(LINK_ROW),
    gateway!(REGION_DIRECTIVE),
    scanner!(ESCAPED_WIKILINK, ["search"], escaped_wikilink),
    gateway!(HYPHEN_DANGLE),
    gateway!(WORD_START),
    gateway!(SUSPENDED_HYPHEN),
    gateway!(LIST_MARKER),
    gateway!(BULLET),
    gateway!(THEMATIC_BREAK),
    gateway!(SCALAR_HEADER),
    gateway!(ESCAPED_CHARS),
    gateway!(FIELD_CONTROLS),
    gateway!(CONTENT_CONTROLS),
    gateway!(KEY_LINE),
    gateway!(FORMATTER_ESCAPE),
    gateway!(H1_LINE),
    gateway!(PROPERTIES_THEN_SPACE),
    gateway!(BLOCK_HEADER),
    gateway!(LINE_BOM),
    gateway!(GRAMMAR_KEY),
    gateway!(PROPERTIES_THEN_SPACE_OR_END),
    gateway!(KEYED_LINE),
    gateway!(ITEM_LINE),
    gateway!(COMMENT_AFTER_TEXT),
    built!(keyed_value, patterns::keyed_value(None), keyed_value),
    gateway!(PROPERTIES_THEN_BLANK),
    gateway!(DOUBLE_QUOTED_ESCAPE),
    gateway!(PROPERTIES_RUN),
    gateway!(INDICATOR_CHAIN),
    gateway!(COMMENTED_BLOCK_HEADER),
    gateway!(ITEM_MARKERS),
    gateway!(KEY_PREFIX),
    gateway!(BARE_BLOCK_HEADER),
    gateway!(COMMENT_TAIL),
    gateway!(COMMENT_LINE),
    gateway!(DOCUMENT_END),
    built!(field_extent, patterns::field_extent(ANY_KEY), field_extent),
    built!(
        valued_extent,
        patterns::valued_extent(ANY_KEY),
        valued_extent
    ),
    built!(key_value, patterns::key_value(ANY_KEY), key_value),
    gateway!(PROPERTIES_THEN_BLANK_OR_END),
    built!(plain_body, patterns::plain_body(ANY_KEY, false), plain_body),
    built!(block_body, patterns::block_body(ANY_KEY), block_body),
    gateway!(INDENT_DIGIT),
    gateway!(QUOTE_TAIL),
    scanner!(FENCE_OPEN, ["match"], fence_open),
    gateway!(FENCE_CLOSE),
    scanner!(CODE_SPAN, ["finditer"], code_span),
    gateway!(LIST_MARKER_LINE),
    gateway!(HEADING),
    gateway!(HTML_COMMENT),
    gateway!(IMPLICIT_BOOL),
    gateway!(IMPLICIT_FLOAT),
    gateway!(IMPLICIT_INT),
    gateway!(IMPLICIT_MERGE),
    gateway!(IMPLICIT_NULL),
    gateway!(IMPLICIT_TIMESTAMP),
    gateway!(IMPLICIT_VALUE),
    gateway!(IMPLICIT_YAML),
    gateway!(TIMESTAMP_REGEXP),
    gateway!(NON_PRINTABLE),
];

fn keyed_value(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.optional_text("key")?;
    built(&patterns::keyed_value(key), arguments)
}

fn field_extent(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::field_extent(key), arguments)
}

fn valued_extent(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::valued_extent(key), arguments)
}

fn key_value(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::key_value(key), arguments)
}

fn plain_body(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    let items = arguments.boolean("items")?;
    built(&patterns::plain_body(key, items), arguments)
}

fn block_body(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::block_body(key), arguments)
}

/// Answers what each operation of `re` finds with `pattern` in the text of
/// a request.
pub(in crate::command::probe) fn operated(
    pattern: &Pattern,
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(ProbeOutcome::Returned(operations(pattern, text)))
}

/// Answers as [`operated`] does, with the text of `pattern`, which was built
/// for the key of the request.
fn built(
    pattern: &Pattern,
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let mut found = operations(pattern, text);
    found["pattern"] = Value::from(pattern.as_str());
    Ok(ProbeOutcome::Returned(found))
}

/// Returns what each operation of `re` finds with `pattern` in `text`.
fn operations(pattern: &Pattern, text: &str) -> Value {
    let matches: Vec<Value> = pattern
        .finditer(text)
        .map(|matched| spelled(pattern, text, &matched))
        .collect();
    json!({
        "search": found(pattern, text, pattern.search(text).as_ref()),
        "match": found(pattern, text, pattern.match_start(text).as_ref()),
        "fullmatch": found(pattern, text, pattern.fullmatch(text).as_ref()),
        "finditer": matches,
    })
}

fn escaped_wikilink(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let found = patterns::ESCAPED_WIKILINK
        .search(text)
        .map_or(Value::Null, |whole| scanned(text, &[whole]));
    Ok(ProbeOutcome::Returned(json!({"search": found})))
}

/// Answers the whole match beside the fence the scanner returns: the pattern
/// is anchored, so the match runs from the start of the text to the end of
/// the fence.
fn fence_open(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let found = patterns::FENCE_OPEN
        .match_start(text)
        .map_or(Value::Null, |fence| scanned(text, &[0..fence.end, fence]));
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
            scanned(text, &[whole, opening])
        })
        .collect();
    Ok(ProbeOutcome::Returned(json!({"finditer": found})))
}

/// Returns a match a scanner found as the spec states it: the span of each
/// group, the whole match first, and no named group, since the three
/// patterns have none.
fn scanned(text: &str, groups: &[Range<usize>]) -> Value {
    let spans: Vec<Value> = groups
        .iter()
        .map(|span| json!([points(text, span.start), points(text, span.end)]))
        .collect();
    json!([spans, []])
}
