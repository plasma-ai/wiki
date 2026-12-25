//! Quoting YAML scalar values and decoding them in the fallback reader.

use std::borrow::Cow;

use wiki_pytext::re::Match;
use wiki_pytext::text;

use crate::frontmatter::grammar::Quote;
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

/// Quotes a scalar so [`unquote`] can recover its original text.
///
/// Controls and line separators require double quotes and escapes. Other
/// values that fail [`is_plain_safe`] use single quotes, with each internal
/// single quote doubled. Plain values are returned unchanged.
pub fn quote(value: &str) -> Cow<'_, str> {
    match required_quote(value) {
        Some(Quote::Double) => {
            let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
            let escaped = patterns::ESCAPED_CHARS.sub_with(&escaped, escape);
            Cow::Owned(format!("\"{escaped}\""))
        }
        Some(Quote::Single) => {
            let escaped = value.replace('\'', "''");
            Cow::Owned(format!("'{escaped}'"))
        }
        None => Cow::Borrowed(value),
    }
}

/// Decodes a scalar surrounded by matching quotes.
///
/// Double quotes allow YAML backslash escapes, including hexadecimal code
/// points. Single quotes allow doubled single quotes. Unknown escapes and
/// unquoted text stay literal.
pub fn unquote(value: &str) -> Cow<'_, str> {
    let mut chars = value.chars();
    let (Some(first), Some(last)) = (chars.next(), chars.next_back()) else {
        return Cow::Borrowed(value);
    };
    if (first != last) || !matches!(first, '"' | '\'') {
        return Cow::Borrowed(value);
    }
    let body = chars.as_str();
    if first == '"' {
        return patterns::DOUBLE_QUOTED_ESCAPE.sub_with(body, unescape);
    }
    if body.contains("''") {
        return Cow::Owned(body.replace("''", "'"));
    }
    Cow::Borrowed(body)
}

/// Returns whether `value` can be written without quotes.
///
/// Plain text must survive YAML tokenization, whitespace handling and the
/// implicit constructor. A valid date retains its spelling, for example,
/// but a date such as `1900-02-29` needs quotes to prevent a loader error.
pub fn is_plain_safe(value: &str) -> bool {
    required_quote(value).is_none()
}

fn required_quote(value: &str) -> Option<Quote> {
    if value.is_empty() {
        return None;
    }
    // Only double quotes can escape controls and Unicode line separators.
    if patterns::ESCAPED_CHARS.search(value).is_some() {
        return Some(Quote::Double);
    }
    if value != text::strip(value)
        || value.contains(": ")
        || value.ends_with(':')
        || value.contains(" #")
        || value.contains('\t')
        || value.starts_with(|first| INDICATOR_CHARS.contains(first))
        || STRUCTURE.contains(&value)
        || STRUCTURE_OPENERS
            .iter()
            .any(|opener| value.starts_with(opener))
        || ScalarTag::construct(value).is_err()
    {
        return Some(Quote::Single);
    }
    None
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

/// Preserves unknown escapes, surrogates and code points beyond U+10FFFF.
fn unescape(matched: &Match<'_, '_>) -> String {
    let digits = matched
        .get(1)
        .or_else(|| matched.get(2))
        .or_else(|| matched.get(3));
    let character = if let Some(digits) = digits {
        u32::from_str_radix(digits, 16)
            .ok()
            .and_then(char::from_u32)
    } else {
        let letter = matched.get(4).unwrap_or_default();
        ESCAPES
            .iter()
            .find(|(escape, _)| letter.chars().eq([*escape]))
            .map(|&(_, character)| character)
    };
    character.map_or_else(|| matched.as_str().to_owned(), String::from)
}
