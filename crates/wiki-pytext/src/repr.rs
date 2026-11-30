//! Python's `repr` of a `str`, which v1 writes into its messages wherever it
//! names a value with `!r` or `%r`.

use crate::unicode;

/// Returns the text Python's `repr` writes for `text`.
///
/// The text is quoted with `'`, or with `"` where it holds a `'` and no `"`.
/// A backslash and the quote are escaped, a tab, a newline and a carriage
/// return are written as `\t`, `\n` and `\r`, a character of
/// [`unicode::PRINTABLE`] is written as it is, and any other is written as
/// `\xhh`, `\uhhhh` or `\Uhhhhhhhh`, the shortest that holds its code point.
pub fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut repr = String::with_capacity(text.len() + 2);
    repr.push(quote);
    for c in text.chars() {
        match c {
            '\\' => repr.push_str(r"\\"),
            '\t' => repr.push_str(r"\t"),
            '\n' => repr.push_str(r"\n"),
            '\r' => repr.push_str(r"\r"),
            _ if c == quote => {
                repr.push('\\');
                repr.push(c);
            }
            _ if unicode::PRINTABLE.contains(c) => repr.push(c),
            _ => {
                let point = u32::from(c);
                let escape = if point <= 0xFF {
                    format!(r"\x{point:02x}")
                } else if point <= 0xFFFF {
                    format!(r"\u{point:04x}")
                } else {
                    format!(r"\U{point:08x}")
                };
                repr.push_str(&escape);
            }
        }
    }
    repr.push(quote);
    repr
}
