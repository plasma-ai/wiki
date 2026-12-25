//! JSON string scanning, including escapes that Rust strings cannot represent.

use std::iter;

use crate::json::JSONDecodeError;
use crate::json::SyntaxProblem;
use crate::repr;

/// A Python string may contain unpaired UTF-16 surrogates. Record their
/// byte positions so keys remain distinct from each other and from a
/// literal replacement character until the reader checks the whole document.
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub(super) struct PyText {
    text: String,
    surrogates: Vec<(usize, u16)>,
}

impl PyText {
    pub(super) fn into_string(self) -> String {
        self.text
    }

    pub(super) fn first_surrogate(&self) -> Option<u16> {
        self.surrogates.first().map(|&(_, unit)| unit)
    }

    pub(super) fn py_repr(&self) -> String {
        let mut surrogates = self.surrogates.iter().copied().peekable();
        repr::py_repr_code_points(self.text.char_indices().map(move |(index, c)| {
            match surrogates.next_if(|&(at, _)| at == index) {
                Some((_, unit)) => u32::from(unit),
                None => u32::from(c),
            }
        }))
    }

    /// Decodes one run of adjacent `\uXXXX` escapes so only adjacent high
    /// and low surrogates pair. A malformed escape stops the run and is
    /// reported when the scanner reaches it.
    fn unicode_escapes(&mut self, text: &str, start: usize) -> Result<usize, JSONDecodeError> {
        let mut end = start;
        let units = iter::from_fn(|| {
            let rest = text[end..].strip_prefix(r"\u")?;
            // CPython requires a character after the four hex digits,
            // even at EOF. A sign is never part of a Unicode escape.
            let digits = rest.get(..4)?;
            if rest.len() == digits.len() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let unit = u16::from_str_radix(digits, 16).ok()?;
            end += r"\u".len() + digits.len();
            Some(unit)
        });
        for point in char::decode_utf16(units) {
            match point {
                Ok(c) => self.text.push(c),
                Err(error) => {
                    self.surrogates
                        .push((self.text.len(), error.unpaired_surrogate()));
                    self.text.push(char::REPLACEMENT_CHARACTER);
                }
            }
        }
        if end == start {
            return Err(JSONDecodeError::new(
                SyntaxProblem::InvalidUnicodeEscape,
                text,
                start + 1,
            ));
        }
        Ok(end)
    }
}

/// Moves the cursor from the opening quote to just past the closing quote.
pub(super) fn scan(text: &str, at: &mut usize) -> Result<PyText, JSONDecodeError> {
    let bytes = text.as_bytes();
    let start = *at;
    let unterminated = || JSONDecodeError::new(SyntaxProblem::UnterminatedString, text, start);
    let mut string = PyText::default();
    let mut end = start + 1;
    loop {
        let begin = end;
        while let Some(&byte) = bytes.get(end) {
            if matches!(byte, b'"' | b'\\') {
                break;
            }
            if byte < b' ' {
                return Err(JSONDecodeError::new(
                    SyntaxProblem::InvalidControlCharacter,
                    text,
                    end,
                ));
            }
            end += 1;
        }
        let delimiter = bytes.get(end).ok_or_else(unterminated)?;
        string.text.push_str(&text[begin..end]);
        if *delimiter == b'"' {
            *at = end + 1;
            return Ok(string);
        }
        let escape = bytes.get(end + 1).ok_or_else(unterminated)?;
        let c = match escape {
            b'u' => {
                end = string.unicode_escapes(text, end)?;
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
                return Err(JSONDecodeError::new(
                    SyntaxProblem::InvalidEscape,
                    text,
                    end,
                ));
            }
        };
        string.text.push(c);
        end += 2;
    }
}
