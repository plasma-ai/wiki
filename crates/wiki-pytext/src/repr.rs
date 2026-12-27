//! Python string quoting for diagnostic messages.

use std::fmt::Write as _;

use crate::codec;
use crate::unicode;

/// Returns the text Python's `repr` writes for `text`.
///
/// Uses single quotes unless double quotes avoid escaping a single quote.
/// Escapes the delimiter, backslashes, tabs, newlines and carriage returns.
/// Other characters outside [`unicode::PRINTABLE`] use the shortest of
/// `\xhh`, `\uhhhh` and `\Uhhhhhhhh` that fits the code point.
pub fn py_repr(text: &str) -> String {
    py_repr_code_points(text.chars().map(u32::from))
}

/// Quotes bytes from an OS or Git value. Each invalid UTF-8 byte gets
/// a distinct escape, so the diagnostic still identifies the input.
pub fn py_repr_bytes(bytes: &[u8]) -> String {
    py_repr_code_points(codec::decode_surrogateescape(bytes))
}

/// Quotes Python code points, including unpaired surrogates, as [`py_repr`]
/// quotes UTF-8 text. Surrogates always use `\uhhhh`.
fn py_repr_code_points(points: impl Iterator<Item = u32> + Clone) -> String {
    let quote = if points.clone().any(|point| point == u32::from('\''))
        && !points.clone().any(|point| point == u32::from('"'))
    {
        '"'
    } else {
        '\''
    };
    let mut repr = String::with_capacity(points.size_hint().0 + 2);
    repr.push(quote);
    for point in points {
        match char::from_u32(point) {
            Some('\\') => repr.push_str(r"\\"),
            Some('\t') => repr.push_str(r"\t"),
            Some('\n') => repr.push_str(r"\n"),
            Some('\r') => repr.push_str(r"\r"),
            Some(c) if c == quote => {
                repr.push('\\');
                repr.push(c);
            }
            Some(c) if unicode::PRINTABLE.contains(c) => repr.push(c),
            _ if point <= 0xFF => {
                let _ = write!(repr, r"\x{point:02x}");
            }
            _ if point <= 0xFFFF => {
                let _ = write!(repr, r"\u{point:04x}");
            }
            _ => {
                let _ = write!(repr, r"\U{point:08x}");
            }
        }
    }
    repr.push(quote);
    repr
}
