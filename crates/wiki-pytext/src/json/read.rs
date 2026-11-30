//! The reader of JSON text: a port of the scanner of CPython's `_json`
//! module, which `json.loads` runs, with the hooks of v1's strict reader.
//!
//! Each function keeps the steps of its C counterpart (`scan_once_unicode`,
//! `_parse_object_unicode`, `_parse_array_unicode`, `_match_number_unicode`
//! and `scanstring_unicode`), so a syntax error names the place Python
//! names. A position is a byte offset; the characters the scanner tests are
//! ASCII, so a byte stands for a code point wherever it tests one, and
//! [`JSONDecodeError`] counts code points where it names a place.

use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::hash_map::Entry;
use std::marker::PhantomData;

use crate::json::Constant;
use crate::json::INT_MAX_STR_DIGITS;
use crate::json::Int;
use crate::json::JSONDecodeError;
use crate::json::LOADS_DEPTH_LIMIT;
use crate::json::LoadError;
use crate::json::StrictLoadError;
use crate::json::SyntaxProblem;
use crate::json::Value;
use crate::repr;

/// Reads `text` as v1's `strict_loads` reads it once its nesting is
/// counted: `json.loads` with the hooks that refuse a constant, a number past
/// the range of a double and a key named twice.
pub(super) fn strict(text: &str) -> Result<Value, StrictLoadError> {
    read::<Strict>(text)
}

/// Reads `text` as `json.loads` alone reads it.
pub(super) fn plain(text: &str) -> Result<Value, LoadError> {
    read::<Plain>(text)
}

/// What a reader does where `json.loads` takes a hook, and the error it
/// refuses a text with.
trait Hooks {
    /// Why the reader refuses a text.
    type Error: From<JSONDecodeError>;

    /// Opens an array or an object, with `depth` of them open already.
    fn enter(depth: usize) -> Result<(), Self::Error>;

    /// Returns the value of a constant: `parse_constant`.
    fn constant(constant: Constant) -> Result<Value, Self::Error>;

    /// Returns the value of a number literal, with a point or an exponent
    /// where `is_float`: `parse_float` and `parse_int`.
    fn number(literal: &str, is_float: bool) -> Result<Value, Self::Error>;

    /// Returns the pairs of an object as its `dict` keeps them:
    /// `object_pairs_hook`.
    fn object(pairs: Vec<(PyText, Scanned)>) -> Result<Vec<(PyText, Scanned)>, Self::Error>;

    /// Returns the refusal of a value that holds `surrogate` unpaired.
    fn lone_surrogate(surrogate: u16) -> Self::Error;
}

/// v1's `strict_loads`: `json.loads` with v1's hooks.
enum Strict {}

impl Hooks for Strict {
    type Error = StrictLoadError;

    fn enter(_depth: usize) -> Result<(), Self::Error> {
        // `strict_loads` counts the nesting on the text before the read, and
        // the read stops at the first close without its open, so it never
        // holds more than 127 open.
        Ok(())
    }

    fn constant(constant: Constant) -> Result<Value, Self::Error> {
        Err(StrictLoadError::Constant(constant))
    }

    fn number(literal: &str, is_float: bool) -> Result<Value, Self::Error> {
        // v1 checks an integer's range first: past the interpreter's digit
        // limit `int` raises an error of its own.
        let double = double(literal);
        if double.is_infinite() {
            Err(StrictLoadError::TooLarge)
        } else if is_float {
            Ok(Value::Float(double))
        } else {
            Ok(Value::Int(Int::from_literal(literal)))
        }
    }

    fn object(pairs: Vec<(PyText, Scanned)>) -> Result<Vec<(PyText, Scanned)>, Self::Error> {
        let mut seen = HashSet::with_capacity(pairs.len());
        if let Some((key, _)) = pairs.iter().find(|(key, _)| !seen.insert(&key.0)) {
            return Err(StrictLoadError::DuplicateKey(repr::py_repr_code_points(
                key.code_points(),
            )));
        }
        Ok(pairs)
    }

    fn lone_surrogate(surrogate: u16) -> Self::Error {
        StrictLoadError::LoneSurrogate(surrogate)
    }
}

/// `json.loads` alone, with the engine's limits where Python reads on.
enum Plain {}

impl Hooks for Plain {
    type Error = LoadError;

    fn enter(depth: usize) -> Result<(), Self::Error> {
        if depth >= LOADS_DEPTH_LIMIT {
            return Err(LoadError::TooDeep);
        }
        Ok(())
    }

    fn constant(constant: Constant) -> Result<Value, Self::Error> {
        Ok(Value::Float(constant.value()))
    }

    fn number(literal: &str, is_float: bool) -> Result<Value, Self::Error> {
        if is_float {
            return Ok(Value::Float(double(literal)));
        }
        let digits = literal.strip_prefix('-').unwrap_or(literal).len();
        if digits > INT_MAX_STR_DIGITS {
            return Err(LoadError::Digits(digits));
        }
        Ok(Value::Int(Int::from_literal(literal)))
    }

    fn object(pairs: Vec<(PyText, Scanned)>) -> Result<Vec<(PyText, Scanned)>, Self::Error> {
        // A key named again takes the later value at its first place, as
        // Python's `dict` keeps it.
        let mut places: HashMap<Vec<u8>, usize> = HashMap::with_capacity(pairs.len());
        let mut kept: Vec<(PyText, Scanned)> = Vec::with_capacity(pairs.len());
        for (key, value) in pairs {
            match places.entry(key.0.clone()) {
                Entry::Occupied(place) => kept[*place.get()].1 = value,
                Entry::Vacant(place) => {
                    place.insert(kept.len());
                    kept.push((key, value));
                }
            }
        }
        Ok(kept)
    }

    fn lone_surrogate(surrogate: u16) -> Self::Error {
        LoadError::UnheldSurrogate(surrogate)
    }
}

/// Why the scanner stopped.
enum Stop<E> {
    /// It found no value at the byte offset, as the C scanner raises
    /// `StopIteration` there; the caller words it as a syntax error.
    NoValue(usize),
    /// It raised.
    Raised(E),
}

/// Reads `text` under the hooks `H`, as `json.loads` decodes a text: the
/// value after any white space, and then nothing but white space.
fn read<H: Hooks>(text: &str) -> Result<Value, H::Error> {
    if text.starts_with('\u{FEFF}') {
        return Err(syntax(SyntaxProblem::ByteOrderMark, text, 0).into());
    }
    let mut reader = Reader::<H> {
        text,
        bytes: text.as_bytes(),
        depth: 0,
        hooks: PhantomData,
    };
    let start = reader.skip_whitespace(0);
    let scanned = match reader.scan_once(start) {
        Ok(scanned) => scanned,
        Err(Stop::NoValue(at)) => {
            return Err(syntax(SyntaxProblem::ExpectingValue, text, at).into());
        }
        Err(Stop::Raised(error)) => return Err(error),
    };
    let end = reader.skip_whitespace(scanned.end);
    if end != text.len() {
        return Err(syntax(SyntaxProblem::ExtraData, text, end).into());
    }
    match scanned.lone {
        Some(surrogate) => Err(H::lone_surrogate(surrogate)),
        None => Ok(scanned.value),
    }
}

/// A value the scanner read, with the byte offset past it.
struct Scanned {
    value: Value,
    end: usize,
    /// The first surrogate a string of the value holds unpaired, in the
    /// order of the text, which is the order v1's check meets the strings
    /// in. A string the value holds as a Rust string has U+FFFD in its
    /// place.
    lone: Option<u16>,
}

impl Scanned {
    /// Returns a value with no string in it.
    fn bare(value: Value, end: usize) -> Self {
        Self {
            value,
            end,
            lone: None,
        }
    }
}

/// The state of one read under the hooks `H`.
struct Reader<'t, H> {
    text: &'t str,
    bytes: &'t [u8],
    /// How many arrays and objects are open.
    depth: usize,
    hooks: PhantomData<H>,
}

impl<H: Hooks> Reader<'_, H> {
    /// Reads one value at the byte offset `at`: `scan_once_unicode`.
    fn scan_once(&mut self, at: usize) -> Result<Scanned, Stop<H::Error>> {
        let Some(&first) = self.bytes.get(at) else {
            return Err(Stop::NoValue(at));
        };
        match first {
            b'"' => {
                let (string, end) = self.scan_string(at + 1)?;
                let lone = string.first_surrogate();
                Ok(Scanned {
                    value: Value::Str(string.into_string()),
                    end,
                    lone,
                })
            }
            b'{' => {
                self.enter()?;
                let read = self.parse_object(at + 1);
                self.depth -= 1;
                read
            }
            b'[' => {
                self.enter()?;
                let read = self.parse_array(at + 1);
                self.depth -= 1;
                read
            }
            b'n' if self.spells(at, "null") => Ok(Scanned::bare(Value::Null, at + 4)),
            b't' if self.spells(at, "true") => Ok(Scanned::bare(Value::Bool(true), at + 4)),
            b'f' if self.spells(at, "false") => Ok(Scanned::bare(Value::Bool(false), at + 5)),
            b'N' if self.spells(at, "NaN") => self.parse_constant(Constant::NaN, at),
            b'I' if self.spells(at, "Infinity") => self.parse_constant(Constant::Infinity, at),
            b'-' if self.spells(at, "-Infinity") => {
                self.parse_constant(Constant::NegativeInfinity, at)
            }
            _ => self.match_number(at),
        }
    }

    /// Opens an array or an object, which `json.loads` does as deep as the
    /// interpreter's stack allows.
    fn enter(&mut self) -> Result<(), Stop<H::Error>> {
        H::enter(self.depth).map_err(Stop::Raised)?;
        self.depth += 1;
        Ok(())
    }

    /// Reads the members of an object from the byte offset `at`, just past
    /// its `{`: `_parse_object_unicode`, with v1's hook at its close.
    fn parse_object(&mut self, at: usize) -> Result<Scanned, Stop<H::Error>> {
        let mut pairs: Vec<(PyText, Scanned)> = Vec::new();
        let mut at = self.skip_whitespace(at);
        if self.bytes.get(at) != Some(&b'}') {
            loop {
                if self.bytes.get(at) != Some(&b'"') {
                    return Err(self.error(SyntaxProblem::ExpectingPropertyName, at));
                }
                let (key, end) = self.scan_string(at + 1)?;
                at = self.skip_whitespace(end);
                if self.bytes.get(at) != Some(&b':') {
                    return Err(self.error(SyntaxProblem::ExpectingColon, at));
                }
                at = self.skip_whitespace(at + 1);
                let value = self.scan_once(at)?;
                at = self.skip_whitespace(value.end);
                pairs.push((key, value));
                if self.bytes.get(at) == Some(&b'}') {
                    break;
                }
                if self.bytes.get(at) != Some(&b',') {
                    return Err(self.error(SyntaxProblem::ExpectingComma, at));
                }
                let comma = at;
                at = self.skip_whitespace(at + 1);
                if self.bytes.get(at) == Some(&b'}') {
                    return Err(self.error(SyntaxProblem::TrailingCommaInObject, comma));
                }
            }
        }
        self.build_object(pairs, at + 1)
    }

    /// Builds an object from its pairs under the hook, ending before the
    /// byte offset `end`.
    fn build_object(
        &self,
        pairs: Vec<(PyText, Scanned)>,
        end: usize,
    ) -> Result<Scanned, Stop<H::Error>> {
        let kept = H::object(pairs).map_err(Stop::Raised)?;
        let lone = kept
            .iter()
            .find_map(|(key, value)| key.first_surrogate().or(value.lone));
        let object = kept
            .into_iter()
            .map(|(key, value)| (key.into_string(), value.value))
            .collect();
        Ok(Scanned {
            value: Value::Dict(object),
            end,
            lone,
        })
    }

    /// Reads the items of an array from the byte offset `at`, just past its
    /// `[`: `_parse_array_unicode`.
    fn parse_array(&mut self, at: usize) -> Result<Scanned, Stop<H::Error>> {
        let mut items = Vec::new();
        let mut lone = None;
        let mut at = self.skip_whitespace(at);
        if self.bytes.get(at) != Some(&b']') {
            loop {
                let item = self.scan_once(at)?;
                at = self.skip_whitespace(item.end);
                lone = lone.or(item.lone);
                items.push(item.value);
                if self.bytes.get(at) == Some(&b']') {
                    break;
                }
                if self.bytes.get(at) != Some(&b',') {
                    return Err(self.error(SyntaxProblem::ExpectingComma, at));
                }
                let comma = at;
                at = self.skip_whitespace(at + 1);
                if self.bytes.get(at) == Some(&b']') {
                    return Err(self.error(SyntaxProblem::TrailingCommaInArray, comma));
                }
            }
        }
        Ok(Scanned {
            value: Value::List(items),
            end: at + 1,
            lone,
        })
    }

    /// Reads a constant at the byte offset `at`: `_parse_constant`, with
    /// the hook.
    fn parse_constant(&self, constant: Constant, at: usize) -> Result<Scanned, Stop<H::Error>> {
        let value = H::constant(constant).map_err(Stop::Raised)?;
        Ok(Scanned::bare(value, at + constant.as_str().len()))
    }

    /// Reads a number at the byte offset `start`: `_match_number_unicode`,
    /// with the hooks.
    fn match_number(&self, start: usize) -> Result<Scanned, Stop<H::Error>> {
        let bytes = self.bytes;
        let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
        let mut at = start;
        // A sign, which a digit must follow.
        if bytes[at] == b'-' {
            at += 1;
            if at >= bytes.len() {
                return Err(Stop::NoValue(start));
            }
        }
        // The integer digits: one 0, or digits that do not start with one.
        match bytes[at] {
            b'1'..=b'9' => {
                at += 1;
                while digit(at) {
                    at += 1;
                }
            }
            b'0' => at += 1,
            _ => return Err(Stop::NoValue(start)),
        }
        let mut is_float = false;
        // A fraction: a point and a digit.
        if at + 1 < bytes.len() && bytes[at] == b'.' && digit(at + 1) {
            is_float = true;
            at += 2;
            while digit(at) {
                at += 1;
            }
        }
        // An exponent, given back where no digit follows its sign.
        if at + 1 < bytes.len() && matches!(bytes[at], b'e' | b'E') {
            let exponent = at;
            at += 1;
            if at + 1 < bytes.len() && matches!(bytes[at], b'-' | b'+') {
                at += 1;
            }
            while digit(at) {
                at += 1;
            }
            if digit(at - 1) {
                is_float = true;
            } else {
                at = exponent;
            }
        }
        let literal = &self.text[start..at];
        let value = H::number(literal, is_float).map_err(Stop::Raised)?;
        Ok(Scanned::bare(value, at))
    }

    /// Reads a string from the byte offset `end`, just past its opening
    /// quote, and returns it with the byte offset past its closing quote:
    /// `scanstring_unicode`, which is strict about control characters.
    fn scan_string(&self, mut end: usize) -> Result<(PyText, usize), Stop<H::Error>> {
        let bytes = self.bytes;
        let begin = end - 1;
        let mut string = PyText::default();
        loop {
            // The end of the string or the next escape.
            let mut next = end;
            while let Some(&c) = bytes.get(next) {
                if c == b'"' || c == b'\\' {
                    break;
                }
                if c <= 0x1F {
                    return Err(self.error(SyntaxProblem::InvalidControlCharacter, next));
                }
                next += 1;
            }
            let Some(&found) = bytes.get(next) else {
                return Err(self.error(SyntaxProblem::UnterminatedString, begin));
            };
            string.push_str(&self.text[end..next]);
            next += 1;
            if found == b'"' {
                end = next;
                break;
            }
            let Some(&escape) = bytes.get(next) else {
                return Err(self.error(SyntaxProblem::UnterminatedString, begin));
            };
            if escape != b'u' {
                end = next + 1;
                let unescaped = match escape {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'b' => '\u{8}',
                    b'f' => '\u{C}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    _ => return Err(self.error(SyntaxProblem::InvalidEscape, end - 2)),
                };
                string.push_point(u32::from(unescaped));
                continue;
            }
            // Four hex digits, which a fifth character must follow.
            next += 1;
            if !self.holds_code_points(next, 5) {
                return Err(self.error(SyntaxProblem::InvalidUnicodeEscape, next - 1));
            }
            let Some(mut point) = hex4(&bytes[next..next + 4]) else {
                return Err(self.error(SyntaxProblem::InvalidUnicodeEscape, next - 1));
            };
            end = next + 4;
            // A low surrogate's escape after a high one's, which pairs them.
            if (0xD800..=0xDBFF).contains(&point)
                && self.holds_code_points(end, 7)
                && bytes[end] == b'\\'
                && bytes[end + 1] == b'u'
            {
                let Some(low) = hex4(&bytes[end + 2..end + 6]) else {
                    return Err(self.error(SyntaxProblem::InvalidUnicodeEscape, end + 1));
                };
                if (0xDC00..=0xDFFF).contains(&low) {
                    point = 0x10000 + (((point - 0xD800) << 10) | (low - 0xDC00));
                    end += 6;
                }
            }
            string.push_point(point);
        }
        Ok((string, end))
    }

    /// Returns whether the text holds at least `count` code points from the
    /// byte offset `at`, as the C scanner tests an index against the length.
    fn holds_code_points(&self, at: usize, count: usize) -> bool {
        self.text
            .get(at..)
            .is_some_and(|rest| rest.chars().nth(count - 1).is_some())
    }

    /// Returns whether the text spells `word` at the byte offset `at`.
    fn spells(&self, at: usize, word: &str) -> bool {
        self.bytes[at..].starts_with(word.as_bytes())
    }

    /// Returns the byte offset of the first character from `at` that is not
    /// JSON's white space.
    fn skip_whitespace(&self, mut at: usize) -> usize {
        while matches!(self.bytes.get(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            at += 1;
        }
        at
    }

    /// Returns the syntax error of `problem` at the byte offset `at`.
    fn error(&self, problem: SyntaxProblem, at: usize) -> Stop<H::Error> {
        Stop::Raised(syntax(problem, self.text, at).into())
    }
}

/// Returns the syntax error of `problem` at the byte offset `at` of `text`.
fn syntax(problem: SyntaxProblem, text: &str, at: usize) -> JSONDecodeError {
    JSONDecodeError::new(problem, text, at)
}

/// Returns the double a number literal of the JSON grammar reads as, an
/// infinity past the range of a double, as Python's `float` reads it.
fn double(literal: &str) -> f64 {
    literal
        .parse()
        .expect("a literal of the JSON grammar should read as a double")
}

/// Returns the code point four hex digits spell, in either case.
fn hex4(digits: &[u8]) -> Option<u32> {
    digits.iter().try_fold(0, |point, &digit| {
        char::from(digit)
            .to_digit(16)
            .map(|value| (point << 4) | value)
    })
}

/// A text as Python's `str` holds it, which may hold a surrogate: its code
/// points in UTF-8, a surrogate in the three bytes UTF-8 would give it, so
/// two texts are equal where their bytes are.
#[derive(Default)]
struct PyText(Vec<u8>);

impl PyText {
    fn push_str(&mut self, text: &str) {
        self.0.extend_from_slice(text.as_bytes());
    }

    /// Appends one code point of the Basic Multilingual Plane or past it, a
    /// surrogate among them.
    fn push_point(&mut self, point: u32) {
        match char::from_u32(point) {
            Some(c) => self.push_str(c.encode_utf8(&mut [0; 4])),
            None => {
                // A surrogate is 0xD800 to 0xDFFF: its three bytes are 0xED
                // and its last 11 bits, 5 and 6.
                let [_, _, high, low] = point.to_be_bytes();
                self.0.extend([
                    0xED,
                    0x80 | ((high << 2) & 0x3F) | (low >> 6),
                    0x80 | (low & 0x3F),
                ]);
            }
        }
    }

    /// Returns the code points of the text.
    fn code_points(&self) -> impl Iterator<Item = u32> + Clone {
        let bytes = &self.0;
        let mut at = 0;
        std::iter::from_fn(move || {
            let lead = *bytes.get(at)?;
            let (width, mut point) = match lead {
                0x00..=0x7F => (1, u32::from(lead)),
                0xC0..=0xDF => (2, u32::from(lead & 0x1F)),
                0xE0..=0xEF => (3, u32::from(lead & 0x0F)),
                _ => (4, u32::from(lead & 0x07)),
            };
            for &byte in &bytes[at + 1..at + width] {
                point = (point << 6) | u32::from(byte & 0x3F);
            }
            at += width;
            Some(point)
        })
    }

    /// Returns the first surrogate of the text.
    fn first_surrogate(&self) -> Option<u16> {
        self.code_points().find_map(|point| {
            u16::try_from(point)
                .ok()
                .filter(|unit| (0xD800..=0xDFFF).contains(unit))
        })
    }

    /// Returns the text as a Rust string, with U+FFFD for each surrogate,
    /// which the read refuses once the whole text is read.
    fn into_string(self) -> String {
        match String::from_utf8(self.0) {
            Ok(text) => text,
            Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
        }
    }
}
