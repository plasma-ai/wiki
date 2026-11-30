//! How a value is quoted to be written into a block, and how a quoted value
//! reads.

use std::borrow::Cow;

use wiki_pytext::re::Match;
use wiki_pytext::text;

use crate::frontmatter::resolve::ConstructError;
use crate::frontmatter::resolve::ScalarTag;
use crate::patterns;

/// The characters that open a YAML indicator where they lead a value: a flow
/// collection, a comment, a node property, a block scalar, a quote, a
/// directive and the reserved ones.
const INDICATOR_CHARS: &str = ",[]{}#&*!|>'\"%@`";

/// The values that read as structure where they stand alone.
const STRUCTURE: [&str; 5] = ["-", "?", ":", "<<", "="];

/// The openings that read as structure: an item, a complex key and a value.
const STRUCTURE_OPENERS: [&str; 3] = ["- ", "? ", ": "];

/// The single-character escapes of a double-quoted scalar, by the letter
/// after the backslash (YAML 1.1 section 5.7).
const ESCAPES: [(char, char); 18] = [
    ('0', '\x00'),
    ('a', '\x07'),
    ('b', '\x08'),
    ('t', '\t'),
    ('\t', '\t'),
    ('n', '\n'),
    ('v', '\x0b'),
    ('f', '\x0c'),
    ('r', '\r'),
    ('e', '\x1b'),
    (' ', ' '),
    ('"', '"'),
    ('/', '/'),
    ('\\', '\\'),
    ('N', '\u{85}'),
    ('_', '\u{a0}'),
    ('L', '\u{2028}'),
    ('P', '\u{2029}'),
];

/// The letters of [`ESCAPES`] the writer never spells a character with: a
/// tab is written `\t`, and the others need no escape.
const UNWRITTEN_ESCAPES: [char; 5] = ['\t', ' ', '"', '/', '\\'];

/// Quotes a scalar where writing it plain would read back otherwise.
///
/// A value that holds a character no stream may carry plain, such as a
/// control or a line separator, is written double-quoted, with each such
/// character escaped. A value that a strict reader does not read back as the
/// same text when it is plain ([`is_plain_safe`]) is written single-quoted,
/// with each single quote doubled. Any other value is written as it is.
/// [`unquote`] reads back every value this writes.
///
/// # Errors
///
/// Returns [`ConstructError::FloatOverflow`] where [`is_plain_safe`] does.
pub fn quote(value: &str) -> Result<Cow<'_, str>, ConstructError> {
    if patterns::ESCAPED_CHARS.search(value).is_some() {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        let escaped = patterns::ESCAPED_CHARS.sub_with(&escaped, escape);
        return Ok(Cow::Owned(format!("\"{escaped}\"")));
    }
    if !is_plain_safe(value)? {
        let escaped = value.replace('\'', "''");
        return Ok(Cow::Owned(format!("'{escaped}'")));
    }
    Ok(Cow::Borrowed(value))
}

/// Reads a scalar that one pair of matching quotes may surround.
///
/// A double-quoted value reads as its body with each backslash escape
/// undone: a quote, a backslash, a line break, a tab, and a code point
/// written in hexadecimal. A single-quoted value reads as its body with each
/// doubled single quote made one. Any other value reads as it is.
pub fn unquote(value: &str) -> Cow<'_, str> {
    let mut chars = value.chars();
    let (Some(first), Some(last)) = (chars.next(), chars.next_back()) else {
        return Cow::Borrowed(value);
    };
    if (first != last) || !matches!(first, '"' | '\'') {
        return Cow::Borrowed(value);
    }
    let body = &value[1..value.len() - 1];
    if first == '"' {
        return patterns::DOUBLE_QUOTED_ESCAPE.sub_with(body, unescape);
    }
    if body.contains("''") {
        return Cow::Owned(body.replace("''", "'"));
    }
    Cow::Borrowed(body)
}

/// Returns whether a strict YAML reader reads `value` back as the same text
/// where it is written plain.
///
/// A value that holds `": "` or ends with `:` reads as a mapping, one that
/// holds `" #"` loses what follows the hash to a comment, one that opens
/// with an indicator, or with `"- "`, `"? "` or `": "`, reads as structure,
/// a node property or a quoted scalar, and white space at either end, or a
/// tab anywhere, is dropped or rejected. A value that passes those tests and
/// that the reader resolves to a type it then cannot build, such as a date no
/// calendar has, is rejected too.
///
/// # Errors
///
/// Returns [`ConstructError::FloatOverflow`] for a value shaped like a
/// sexagesimal float of 175 places or more, where the Python tool's reader
/// raises an `OverflowError` that the tool does not catch.
pub fn is_plain_safe(value: &str) -> Result<bool, ConstructError> {
    if value.is_empty() {
        return Ok(true);
    }
    if value != text::strip(value) {
        return Ok(false);
    }
    if value.contains(": ") || value.ends_with(':') || value.contains(" #") || value.contains('\t')
    {
        return Ok(false);
    }
    if patterns::ESCAPED_CHARS.search(value).is_some() {
        return Ok(false);
    }
    if value.starts_with(|first| INDICATOR_CHARS.contains(first)) {
        return Ok(false);
    }
    if STRUCTURE.contains(&value)
        || STRUCTURE_OPENERS
            .iter()
            .any(|opener| value.starts_with(opener))
    {
        return Ok(false);
    }
    // NOTE: A value with a line break at its end has failed the test of white
    // space above, so the one error that reaches here and that the Python
    // tool does not catch is the overflow.
    match ScalarTag::construct(value) {
        Ok(_) => Ok(true),
        Err(error) if error.is_rejection() => Ok(false),
        Err(error) => Err(error),
    }
}

/// Returns the letter the writer spells `character` with after a backslash
/// in a double-quoted scalar, or `None` where it spells the character by
/// its code point.
pub fn short_escape(character: char) -> Option<char> {
    ESCAPES
        .iter()
        .find(|(letter, escaped)| (*escaped == character) && !UNWRITTEN_ESCAPES.contains(letter))
        .map(|(letter, _)| *letter)
}

/// Spells one character no stream may carry plain as its escape in a
/// double-quoted scalar: a letter where [`short_escape`] gives one, else
/// four hexadecimal digits.
fn escape(matched: &Match<'_, '_>) -> String {
    let character = matched.as_str().chars().next().unwrap_or_default();
    match short_escape(character) {
        Some(letter) => format!("\\{letter}"),
        None => format!("\\u{:04x}", u32::from(character)),
    }
}

/// Reads one backslash escape of a double-quoted scalar. An escape that
/// names no character, past U+10FFFF or in the range of surrogates, stays
/// as it is written, as libyaml reads it, and so does a letter
/// [`ESCAPES`] does not hold.
fn unescape(matched: &Match<'_, '_>) -> String {
    let digits = matched
        .get(1)
        .or_else(|| matched.get(2))
        .or_else(|| matched.get(3));
    if let Some(digits) = digits {
        let named = u32::from_str_radix(digits, 16)
            .ok()
            .and_then(char::from_u32);
        return named.map_or_else(|| matched.as_str().to_owned(), String::from);
    }
    let letter = matched.get(4).unwrap_or_default();
    ESCAPES
        .iter()
        .find(|(escape, _)| letter.chars().eq([*escape]))
        .map_or_else(
            || format!("\\{letter}"),
            |(_, character)| String::from(*character),
        )
}
