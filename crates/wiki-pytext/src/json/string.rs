//! JSON string scanning, including escapes that Rust strings cannot represent.

use std::iter;

use crate::json::ParseError;

/// Decode adjacent escapes together so only a neighboring pair of
/// high and low surrogates can form one character.
fn unicode_escapes(text: &str, start: usize, output: &mut String) -> Result<usize, ParseError> {
    let mut end = start;
    let units = iter::from_fn(|| {
        let digits = text[end..].strip_prefix(r"\u")?.get(..4)?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let unit = u16::from_str_radix(digits, 16).ok()?;
        end += r"\u".len() + digits.len();
        Some(unit)
    });
    for point in char::decode_utf16(units) {
        output.push(point.map_err(|error| ParseError::LoneSurrogate(error.unpaired_surrogate()))?);
    }
    if end == start {
        return Err(ParseError::syntax(text, start, "invalid Unicode escape"));
    }
    Ok(end)
}

/// Moves the cursor from the opening quote to just past the closing quote.
pub(super) fn scan(text: &str, at: &mut usize) -> Result<String, ParseError> {
    let bytes = text.as_bytes();
    let start = *at;
    let unterminated = || ParseError::syntax(text, start, "unterminated string");
    let mut string = String::new();
    let mut end = start + 1;
    loop {
        let begin = end;
        while let Some(&byte) = bytes.get(end) {
            if matches!(byte, b'"' | b'\\') {
                break;
            }
            if byte < b' ' {
                return Err(ParseError::syntax(text, end, "unescaped control character"));
            }
            end += 1;
        }
        let delimiter = bytes.get(end).ok_or_else(unterminated)?;
        string.push_str(&text[begin..end]);
        if *delimiter == b'"' {
            *at = end + 1;
            return Ok(string);
        }
        let escape = bytes.get(end + 1).ok_or_else(unterminated)?;
        let c = match escape {
            b'u' => {
                end = unicode_escapes(text, end, &mut string)?;
                continue;
            }
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{C}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            _ => {
                return Err(ParseError::syntax(text, end, "unknown escape"));
            }
        };
        string.push(c);
        end += 2;
    }
}
