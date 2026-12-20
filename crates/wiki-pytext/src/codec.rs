//! What Python makes of bytes it reads and says of a failed call into the
//! operating system: a read in text mode, the message of its UTF-8 decoder,
//! a decode with `surrogateescape`, and the text of an `OSError`.

use std::borrow::Cow;
use std::fmt;
use std::io;
use std::str;

use crate::repr;
use crate::text;

/// Python's `UnicodeDecodeError` from its UTF-8 codec: the first bytes of a
/// text that do not decode, and why.
///
/// Its message is the codec's: `'utf-8' codec can't decode byte 0xff in
/// position 3: invalid start byte` for one byte, and `'utf-8' codec can't
/// decode bytes in position 3-4: invalid continuation byte` for more.
///
/// Only [`decode_utf8`] makes one, so the bytes it names are never empty and
/// its byte is the first of them.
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
    /// A byte that starts no character: a continuation byte, a byte that
    /// could start only an overlong form, or a byte past the last that UTF-8
    /// uses.
    InvalidStartByte,
    /// A byte that does not continue the character the bytes before it
    /// start, or that continues it into an overlong form, a surrogate or a
    /// code point past U+10FFFF. The bytes are those up to it.
    InvalidContinuationByte,
    /// The text ends inside a character. The bytes are those to the end.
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

/// Python's `OSError` of a call that names one file: the error number the
/// operating system gave, and the file.
///
/// Its text is Python's: `[Errno 13] Permission denied: 'page.md'`, where
/// the message is the platform's own text for the number, as [`strerror`]
/// gives it, and the file is written as its `repr`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("[Errno {errno}] {}: {}", strerror(*.errno), repr::py_repr(.filename))]
pub struct OSError {
    /// The error number.
    pub errno: i32,
    /// The file the call named, as the caller named it.
    pub filename: String,
}

/// Returns `bytes` as a text, or the error of Python's UTF-8 codec for the
/// first bytes that do not decode.
///
/// Python's codec and the standard library's read the same bytes as one bad
/// sequence: a byte that starts none, or the start of a sequence up to the
/// first byte that does not continue it, or that the text ends before.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn decode_utf8(bytes: &[u8]) -> Result<&str, UnicodeDecodeError> {
    str::from_utf8(bytes).map_err(|error| utf8_decode_error(bytes, error))
}

/// Returns the text a read of `bytes` in text mode returns, as v1 reads a
/// page or a settings file with `read_text(encoding='utf-8')`: decoded as
/// UTF-8, with each `\r\n` and each other `\r` written as `\n`.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn read_text(bytes: &[u8]) -> Result<Cow<'_, str>, UnicodeDecodeError> {
    decode_utf8(bytes).map(text::universal_newlines)
}

/// Consumes `bytes`, validates UTF-8, normalizes `\r\n` and `\r` to `\n`, and
/// returns the decoded [`String`] alongside whether `bytes` contained any
/// carriage return. Reuses `bytes`'s allocation without copying when `bytes`
/// is already valid LF-only UTF-8.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn read_text_with_crlf(bytes: Vec<u8>) -> Result<(String, bool), UnicodeDecodeError> {
    let crlf = bytes.contains(&b'\r');
    let text = String::from_utf8(bytes)
        .map_err(|error| utf8_decode_error(error.as_bytes(), error.utf8_error()))?;
    if !crlf {
        return Ok((text, false));
    }
    Ok((text::universal_newlines(&text).into_owned(), true))
}

/// Consumes `bytes` and returns decoded text with universal newlines, reusing
/// `bytes`'s allocation without copying for LF-only UTF-8.
///
/// # Errors
///
/// Returns [`UnicodeDecodeError`] for the first bytes that do not decode.
pub fn read_text_owned(bytes: Vec<u8>) -> Result<String, UnicodeDecodeError> {
    read_text_with_crlf(bytes).map(|(text, _)| text)
}

/// Builds a Python-compatible [`UnicodeDecodeError`] from a [`str::Utf8Error`].
fn utf8_decode_error(bytes: &[u8], error: str::Utf8Error) -> UnicodeDecodeError {
    let start = error.valid_up_to();
    let byte = bytes[start];
    let (end, reason) = match error.error_len() {
        None => (bytes.len(), DecodeReason::UnexpectedEndOfData),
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

/// Returns the code points of the `str` Python decodes `bytes` to with the
/// `surrogateescape` handler, as it decodes a path or a value of the
/// environment: UTF-8, with each byte that does not decode read as the
/// surrogate 0xDC00 plus the byte.
pub fn decode_surrogateescape(bytes: &[u8]) -> impl Iterator<Item = u32> + Clone {
    bytes.utf8_chunks().flat_map(|chunk| {
        let valid = chunk.valid().chars().map(u32::from);
        let invalid = chunk.invalid().iter().map(|&byte| 0xDC00 + u32::from(byte));
        valid.chain(invalid)
    })
}

/// Returns the message the platform gives for the error number `errno`, as
/// Python's `os.strerror` does.
pub fn strerror(errno: i32) -> String {
    // NOTE: The standard library writes the message of the platform's C
    // library and then this suffix, so the message is read from it rather
    // than from a call into the C library of this crate's own.
    let text = io::Error::from_raw_os_error(errno).to_string();
    let suffix = format!(" (os error {errno})");
    match text.strip_suffix(&suffix) {
        Some(message) => message.to_owned(),
        None => text,
    }
}

/// Returns the text Python gives the `OSError` of `error`, without a file:
/// `[Errno 13] Permission denied`, or the error's own text where it has no
/// number.
pub fn os_error_text(error: &io::Error) -> String {
    error.raw_os_error().map_or_else(
        || error.to_string(),
        |errno| format!("[Errno {errno}] {}", strerror(errno)),
    )
}

/// Returns where the codec's message places the bytes from `start` to `end`:
/// the one byte, `byte`, with its offset, or the offsets of the first and
/// the last.
fn place(start: usize, end: usize, byte: u8) -> String {
    if end == start + 1 {
        format!("byte {byte:#04x} in position {start}")
    } else {
        let last = end - 1;
        format!("bytes in position {start}-{last}")
    }
}
