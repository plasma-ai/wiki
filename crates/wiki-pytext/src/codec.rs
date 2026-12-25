//! Python-compatible text reads, UTF-8 decoding and operating system errors.

use std::borrow::Cow;
use std::fmt;
use std::io;
use std::str;

use crate::repr;
use crate::text;

/// The first invalid UTF-8 sequence and Python's reason for rejecting it.
///
/// The range is nonempty and refers to the input before newline conversion.
/// The message identifies one byte by value and offset, or several bytes by
/// their first and last offsets.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("'utf-8' codec can't decode {}: {reason}", place(*.start, *.end, *.byte))]
pub struct UnicodeDecodeError {
    start: usize,
    end: usize,
    byte: u8,
    reason: DecodeReason,
}

impl UnicodeDecodeError {
    /// Returns the byte offset of the first byte that does not decode.
    pub fn start(&self) -> usize {
        self.start
    }

    /// Returns the byte offset just past the bytes that do not decode.
    pub fn end(&self) -> usize {
        self.end
    }

    /// Returns the first byte that does not decode.
    pub fn byte(&self) -> u8 {
        self.byte
    }

    /// Returns why the bytes do not decode.
    pub fn reason(&self) -> DecodeReason {
        self.reason
    }
}

/// Why bytes do not decode as UTF-8, in the words of Python's codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeReason {
    /// The first byte cannot start a UTF-8 sequence.
    InvalidStartByte,
    /// A byte fails to continue the sequence or would encode an overlong
    /// form, a surrogate or a code point past U+10FFFF. The range excludes it.
    InvalidContinuationByte,
    /// The input ends inside a character.
    UnexpectedEndOfData,
}

impl fmt::Display for DecodeReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidStartByte => "invalid start byte",
            Self::InvalidContinuationByte => "invalid continuation byte",
            Self::UnexpectedEndOfData => "unexpected end of data",
        })
    }
}

/// Python's `OSError` for an operation on one file.
///
/// Pairs the platform message from [`strerror`] with the file's `repr`, as
/// in `[Errno 13] Permission denied: 'page.md'`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("[Errno {errno}] {}: {}", strerror(*.errno), repr::py_repr(.filename))]
pub struct OSError {
    /// The error number.
    pub errno: i32,
    /// The filename as supplied by the caller.
    pub filename: String,
}

/// Decodes UTF-8 without changing line endings.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn decode_utf8(bytes: &[u8]) -> Result<&str, UnicodeDecodeError> {
    str::from_utf8(bytes).map_err(|error| utf8_decode_error(bytes, error))
}

/// Decodes UTF-8 and converts `\r\n` and bare `\r` to `\n` as in Python text mode.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn read_text(bytes: &[u8]) -> Result<Cow<'_, str>, UnicodeDecodeError> {
    decode_utf8(bytes).map(text::universal_newlines)
}

/// Reads UTF-8 text and reports whether any carriage returns were normalized.
///
/// Reuses the input allocation if the line endings are already normalized.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn read_text_with_crlf(bytes: Vec<u8>) -> Result<(String, bool), UnicodeDecodeError> {
    let text = String::from_utf8(bytes)
        .map_err(|error| utf8_decode_error(error.as_bytes(), error.utf8_error()))?;
    Ok(match text::universal_newlines(&text) {
        Cow::Borrowed(_) => (text, false),
        Cow::Owned(normalized) => (normalized, true),
    })
}

/// Reads owned bytes like [`read_text`], reusing the input allocation for LF-only text.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn read_text_owned(bytes: Vec<u8>) -> Result<String, UnicodeDecodeError> {
    read_text_with_crlf(bytes).map(|(text, _)| text)
}

/// Rust and Python agree on the invalid byte range. Python distinguishes a
/// bad lead byte from a valid multibyte prefix followed by an invalid byte.
fn utf8_decode_error(bytes: &[u8], error: str::Utf8Error) -> UnicodeDecodeError {
    let start = error.valid_up_to();
    let byte = bytes[start];
    let (end, reason) = match error.error_len() {
        None => (bytes.len(), DecodeReason::UnexpectedEndOfData),
        // Valid multibyte lead bytes start at C2 to exclude overlong forms
        // and end at F4 because UTF-8 stops at U+10FFFF.
        Some(length) if matches!(byte, 0xC2..=0xF4) => {
            (start + length, DecodeReason::InvalidContinuationByte)
        }
        Some(length) => (start + length, DecodeReason::InvalidStartByte),
    };
    UnicodeDecodeError {
        start,
        end,
        byte,
        reason,
    }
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

/// Returns the platform message for `errno` like Python's `os.strerror`.
pub fn strerror(errno: i32) -> String {
    // Rust appends the error number to the platform's message.
    let text = io::Error::from_raw_os_error(errno).to_string();
    let suffix = format!(" (os error {errno})");
    match text.strip_suffix(&suffix) {
        Some(message) => message.to_owned(),
        None => text,
    }
}

/// Formats an OS error without a filename, e.g. `[Errno 13] Permission denied`.
/// Errors without a number keep their own text.
pub fn os_error_text(error: &io::Error) -> String {
    error.raw_os_error().map_or_else(
        || error.to_string(),
        |errno| format!("[Errno {errno}] {}", strerror(errno)),
    )
}

/// Python prints a single byte in hex or a range with an inclusive end.
fn place(start: usize, end: usize, byte: u8) -> String {
    if end == start + 1 {
        format!("byte {byte:#04x} in position {start}")
    } else {
        let last = end - 1;
        format!("bytes in position {start}-{last}")
    }
}
