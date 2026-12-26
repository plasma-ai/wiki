//! Quoting YAML scalar values and decoding them in the fallback reader.

use std::borrow::Cow;

use jiff_core::civil::DateTime;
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
const STRUCTURE: [&str; 3] = ["-", "?", ":"];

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

/// Writes text as a YAML string, even when it looks like a typed value.
///
/// Controls and line separators require double quotes and escapes. Other
/// ambiguous values use single quotes, with internal single quotes doubled.
/// Plain text is returned unchanged.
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

/// Keep real timestamps usable as dates. A custom format can also produce a
/// string that only resembles a date, such as `2026-31-01` for January 31.
pub(super) fn stamp(value: &str) -> Cow<'_, str> {
    if !value.contains(['\n', '\t'])
        && let Some(parts) = patterns::TIMESTAMP_REGEXP.match_start(value)
        && valid_timestamp(&parts)
    {
        return Cow::Borrowed(value);
    }
    quote(value)
}

fn valid_timestamp(parts: &Match<'_, '_>) -> bool {
    let year: i16 = parts
        .name("year")
        .expect("required year")
        .parse()
        .expect("four digits");
    let number = |name| {
        parts
            .name(name)
            .map_or(0, |digits| digits.parse::<i8>().expect("one or two digits"))
    };
    year != 0
        && number("tz_hour") < 24
        && number("tz_minute") < 60
        && DateTime::new(
            year,
            number("month"),
            number("day"),
            number("hour"),
            number("minute"),
            number("second"),
            0,
        )
        .is_ok()
}

fn required_quote(value: &str) -> Option<Quote> {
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
        || ScalarTag::resolve(value) != ScalarTag::Str
        || looks_numeric(value)
    {
        return Some(Quote::Single);
    }
    None
}

/// Other readers can recognize numbers and short dates that have no
/// implicit tag in YAML 1.1.
fn looks_numeric(value: &str) -> bool {
    matches!(
        value.as_bytes().first(),
        Some(b'0'..=b'9' | b'.' | b'+' | b'-')
    ) && (patterns::NUMERIC_TEXT.match_start(value).is_some()
        || patterns::TIMESTAMP_REGEXP.match_start(value).is_some())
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
