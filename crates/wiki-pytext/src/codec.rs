//! UTF-8 decoding and line endings.

use std::borrow::Cow;
use std::str;
use std::str::Utf8Error;

use crate::text;

/// Decodes UTF-8 and converts `\r\n` and bare `\r` to `\n`.
///
/// # Errors
///
/// Returns [`Utf8Error`] for the first bytes that do not decode.
pub fn read_text(bytes: &[u8]) -> Result<Cow<'_, str>, Utf8Error> {
    str::from_utf8(bytes).map(text::universal_newlines)
}

/// Reads UTF-8 text and reports whether any carriage returns were normalized.
///
/// Reuses the input allocation if the line endings are already normalized.
///
/// # Errors
///
/// Returns [`Utf8Error`] for the first bytes that do not decode.
pub fn read_text_with_crlf(bytes: Vec<u8>) -> Result<(String, bool), Utf8Error> {
    let text = String::from_utf8(bytes).map_err(|error| error.utf8_error())?;
    Ok(match text::universal_newlines(&text) {
        Cow::Borrowed(_) => (text, false),
        Cow::Owned(normalized) => (normalized, true),
    })
}

/// Reads owned bytes like [`read_text`], reusing the input allocation for LF-only text.
///
/// # Errors
///
/// Returns [`Utf8Error`] for the first bytes that do not decode.
pub fn read_text_owned(bytes: Vec<u8>) -> Result<String, Utf8Error> {
    read_text_with_crlf(bytes).map(|(text, _)| text)
}

/// Decodes paths and environment values with Python's `surrogateescape`.
///
/// Each invalid byte maps to the surrogate U+DC00 plus the byte.
pub fn decode_surrogateescape(bytes: &[u8]) -> impl Iterator<Item = u32> + Clone {
    bytes.utf8_chunks().flat_map(|chunk| {
        let valid = chunk.valid().chars().map(u32::from);
        let invalid = chunk.invalid().iter().map(|&byte| 0xDC00 + u32::from(byte));
        valid.chain(invalid)
    })
}
