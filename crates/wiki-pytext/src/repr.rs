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
    py_repr_code_points(text.chars().map(u32::from))
}

/// Returns the text Python's `repr` writes for a `str` of the code points
/// `points`, which may hold a surrogate, as a `str` of Python's does. A
/// surrogate is no character of [`unicode::PRINTABLE`], so it is written as
/// `\uhhhh`.
pub(crate) fn py_repr_code_points(points: impl Iterator<Item = u32> + Clone) -> String {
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
            _ => {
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
