//! The patterns of the page format the probe answers for, each under the
//! name its row of the format map states.
//!
//! A request gives the text a pattern runs over, and the answer holds what
//! each operation the entry lists finds in it, as Python's `re` names the
//! operation: a match as the span of each group by its number, the whole
//! match first, and then the named groups, with every position a count of
//! code points. A pattern built for a key also takes the key, and its
//! answer holds the text it built, as `pattern`.

use std::ops::Range;

use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use wiki_format::patterns;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::app::probe;
use crate::app::probe::PatternEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// An operation of Python's `re` that a compiled pattern answers, as v1
/// calls it on the pattern; `findall`, `split` and `sub` step through the
/// matches of `finditer`.
#[derive(Clone, Copy)]
pub(in crate::app::probe) enum Operation {
    /// `search`: the first match.
    Search,
    /// `match`: a match at the start of the text.
    Match,
    /// `fullmatch`: a match of the whole text.
    Fullmatch,
    /// `finditer`: every match.
    Finditer,
}

impl Operation {
    /// Returns the name Python's `re` gives the operation.
    pub(in crate::app::probe) const fn name(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Match => "match",
            Self::Fullmatch => "fullmatch",
            Self::Finditer => "finditer",
        }
    }

    /// Returns what the operation finds with `pattern` in `text`: a match or
    /// none, or for `finditer` the list of every match.
    fn found(self, pattern: &Pattern, text: &str) -> Value {
        match self {
            Self::Search => probe::found(pattern, text, pattern.search(text).as_ref()),
            Self::Match => probe::found(pattern, text, pattern.match_start(text).as_ref()),
            Self::Fullmatch => probe::found(pattern, text, pattern.fullmatch(text).as_ref()),
            Self::Finditer => pattern
                .finditer(text)
                .map(|matched| probe::spelled(pattern, text, &matched))
                .collect(),
        }
    }
}

/// The key a pattern built for a key is built for where `--list` reads its
/// flags.
const ANY_KEY: &str = "";

/// Makes the entry of a static of the gateway, which answers under its name
/// with the operations v1 calls on it: `gateway!(LINK_ROW, [Match])`.
/// Give the full Rust path for a static outside `wiki_format::patterns`:
/// `gateway!(GLOB_STAR_RUN, wiki_core::glob::STAR_RUN, [Finditer])`.
macro_rules! gateway {
    ($name:ident, [$($operation:ident),+]) => {
        gateway!($name, wiki_format::patterns::$name, [$($operation),+])
    };
    ($name:ident, $root:ident $(::$part:ident)+, [$($operation:ident),+]) => {{
        use $crate::app::probe::format::patterns;
        use $root$(::$part)+ as PATTERN;

        const OPERATIONS: &[patterns::Operation] = &[$(patterns::Operation::$operation),+];
        $crate::app::probe::PatternEntry {
            name: stringify!($name),
            // Stringifying a path as a whole can add spaces around `::`.
            home: concat!(stringify!($root), $("::", stringify!($part)),+),
            text: Some(|| PATTERN.as_str()),
            flags: || PATTERN.flags(),
            operations: OPERATIONS,
            answer: |arguments| patterns::operated(&PATTERN, OPERATIONS, arguments),
        }
    }};
}

pub(in crate::app::probe) use gateway;

/// Makes the entry of a hand scanner, which answers under the name of its
/// static with the operations v1 calls on the pattern it stands for:
/// `scanner!(FENCE_OPEN, [Match], fence_open)`.
macro_rules! scanner {
    ($name:ident, [$($operation:ident),+], $answer:ident) => {
        PatternEntry {
            name: stringify!($name),
            home: concat!("wiki_format::patterns::", stringify!($name)),
            text: Some(|| patterns::$name.as_str()),
            flags: Flags::default,
            operations: &[$(Operation::$operation),+],
            answer: $answer,
        }
    };
}

/// Makes the entry of a function that builds a pattern for a key, which
/// answers under its name with the operations v1 calls on the pattern and
/// the text it built:
/// `built!(key_value, patterns::key_value(ANY_KEY), [Search], key_value)`.
macro_rules! built {
    ($name:ident, $flags:expr, [$($operation:ident),+], $answer:ident) => {
        PatternEntry {
            name: stringify!($name),
            home: concat!("wiki_format::patterns::", stringify!($name)),
            text: None,
            flags: || $flags.flags(),
            operations: &[$(Operation::$operation),+],
            answer: |arguments| $answer(arguments, &[$(Operation::$operation),+]),
        }
    };
}

/// The entries, in the order of the format map.
pub(in crate::app::probe) const ENTRIES: &[PatternEntry] = &[
    gateway!(LINK_ROW, [Match]),
    gateway!(REGION_DIRECTIVE, [Fullmatch]),
    scanner!(ESCAPED_WIKILINK, [Search], escaped_wikilink),
    gateway!(HYPHEN_DANGLE, [Search]),
    gateway!(WORD_START, [Match]),
    gateway!(SUSPENDED_HYPHEN, [Match]),
    gateway!(LIST_MARKER, [Match]),
    gateway!(BULLET, [Match]),
    gateway!(THEMATIC_BREAK, [Fullmatch]),
    gateway!(SCALAR_HEADER, [Fullmatch]),
    gateway!(ESCAPED_CHARS, [Search, Finditer]),
    gateway!(FIELD_CONTROLS, [Finditer]),
    gateway!(CONTENT_CONTROLS, [Search, Finditer]),
    gateway!(KEY_LINE, [Match]),
    gateway!(FORMATTER_ESCAPE, [Finditer]),
    gateway!(H1_LINE, [Match]),
    gateway!(PROPERTIES_THEN_SPACE, [Finditer]),
    gateway!(BLOCK_HEADER, [Fullmatch]),
    gateway!(LINE_BOM, [Finditer]),
    gateway!(GRAMMAR_KEY, [Fullmatch]),
    gateway!(PROPERTIES_THEN_SPACE_OR_END, [Finditer]),
    gateway!(KEYED_LINE, [Match]),
    gateway!(ITEM_LINE, [Match]),
    gateway!(COMMENT_AFTER_TEXT, [Search]),
    built!(
        keyed_value,
        patterns::keyed_value(None),
        [Match],
        keyed_value
    ),
    gateway!(PROPERTIES_THEN_BLANK, [Finditer]),
    gateway!(DOUBLE_QUOTED_ESCAPE, [Finditer]),
    gateway!(PROPERTIES_RUN, [Match]),
    gateway!(ITEM_MARKERS, [Finditer]),
    gateway!(KEY_PREFIX, [Finditer]),
    gateway!(BARE_BLOCK_HEADER, [Fullmatch]),
    gateway!(COMMENT_TAIL, [Search]),
    gateway!(COMMENT_LINE, [Match]),
    gateway!(DOCUMENT_END, [Fullmatch]),
    built!(
        field_extent,
        patterns::field_extent(ANY_KEY),
        [Search],
        field_extent
    ),
    built!(
        valued_extent,
        patterns::valued_extent(ANY_KEY),
        [Search],
        valued_extent
    ),
    built!(key_value, patterns::key_value(ANY_KEY), [Search], key_value),
    gateway!(PROPERTIES_THEN_BLANK_OR_END, [Finditer]),
    built!(
        plain_body,
        patterns::plain_body(ANY_KEY, false),
        [Search],
        plain_body
    ),
    built!(
        block_body,
        patterns::block_body(ANY_KEY),
        [Search],
        block_body
    ),
    gateway!(INDENT_DIGIT, [Search]),
    gateway!(QUOTE_TAIL, [Fullmatch]),
    scanner!(FENCE_OPEN, [Match], fence_open),
    gateway!(FENCE_CLOSE, [Match]),
    scanner!(CODE_SPAN, [Finditer], code_span),
    gateway!(LIST_MARKER_LINE, [Match]),
    gateway!(HEADING, [Match]),
    gateway!(HTML_COMMENT, [Finditer]),
    gateway!(IMPLICIT_BOOL, [Match]),
    gateway!(IMPLICIT_FLOAT, [Match]),
    gateway!(IMPLICIT_INT, [Match]),
    gateway!(IMPLICIT_MERGE, [Match]),
    gateway!(IMPLICIT_NULL, [Match]),
    gateway!(IMPLICIT_TIMESTAMP, [Match]),
    gateway!(IMPLICIT_VALUE, [Match]),
    gateway!(IMPLICIT_YAML, [Match]),
    gateway!(TIMESTAMP_REGEXP, [Match]),
    gateway!(NON_PRINTABLE, [Search]),
];

fn keyed_value(
    arguments: &mut Arguments<'_>,
    operations: &[Operation],
) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.optional_text("key")?;
    built(&patterns::keyed_value(key), operations, arguments)
}

fn field_extent(
    arguments: &mut Arguments<'_>,
    operations: &[Operation],
) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::field_extent(key), operations, arguments)
}

fn valued_extent(
    arguments: &mut Arguments<'_>,
    operations: &[Operation],
) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::valued_extent(key), operations, arguments)
}

fn key_value(
    arguments: &mut Arguments<'_>,
    operations: &[Operation],
) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::key_value(key), operations, arguments)
}

fn plain_body(
    arguments: &mut Arguments<'_>,
    operations: &[Operation],
) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    let items = arguments.boolean("items")?;
    built(&patterns::plain_body(key, items), operations, arguments)
}

fn block_body(
    arguments: &mut Arguments<'_>,
    operations: &[Operation],
) -> Result<ProbeOutcome, InvalidRequestError> {
    let key = arguments.text("key")?;
    built(&patterns::block_body(key), operations, arguments)
}

/// Answers what each of `operations` finds with `pattern` in the text of a
/// request.
pub(in crate::app::probe) fn operated(
    pattern: &Pattern,
    operations: &[Operation],
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    Ok(ProbeOutcome::Returned(found(pattern, operations, text)))
}

/// Answers as [`operated`] does, with the text of `pattern`, which was built
/// for the key of the request.
fn built(
    pattern: &Pattern,
    operations: &[Operation],
    arguments: &mut Arguments<'_>,
) -> Result<ProbeOutcome, InvalidRequestError> {
    let text = arguments.text("text")?;
    let mut found = found(pattern, operations, text);
    found["pattern"] = Value::from(pattern.as_str());
    Ok(ProbeOutcome::Returned(found))
}

/// Returns what each of `operations` finds with `pattern` in `text`, under
/// the operation's name. No other runs: one v1 never calls on the pattern
/// can run out of time on a text v1 puts it to.
fn found(pattern: &Pattern, operations: &[Operation], text: &str) -> Value {
    operations
        .iter()
        .map(|operation| (operation.name().to_owned(), operation.found(pattern, text)))
        .collect::<Map<String, Value>>()
        .into()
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
        .map(|span| {
            json!([
                probe::points(text, span.start),
                probe::points(text, span.end)
            ])
        })
        .collect();
    json!([spans, []])
}
