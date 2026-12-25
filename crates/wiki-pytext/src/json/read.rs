//! CPython's `_json` grammar with separate policies for settings and plain files.
//!
//! The cursor counts bytes. All delimiters are ASCII. Only [`JSONDecodeError`]
//! converts byte offsets to Python's code point positions.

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
use crate::json::string;
use crate::json::string::PyText;

/// The strict caller has already checked nesting across the whole input.
pub(super) fn strict(text: &str) -> Result<Value, StrictLoadError> {
    read::<Strict>(text)
}

pub(super) fn plain(text: &str) -> Result<Value, LoadError> {
    read::<Plain>(text)
}

/// The two readers share a grammar but differ at Python's `json.loads` hooks.
trait Hooks {
    type Error: From<JSONDecodeError>;

    /// Opens an array or an object, with `depth` of them open already.
    fn enter(depth: usize) -> Result<(), Self::Error>;

    fn constant(constant: Constant) -> Result<Value, Self::Error>;

    fn number(literal: &str, is_float: bool) -> Result<Value, Self::Error>;

    /// Runs at object close, after all members have parsed successfully.
    fn object(pairs: Vec<(PyText, Scanned)>) -> Result<Vec<(PyText, Scanned)>, Self::Error>;

    /// Runs only after parsing the entire document.
    fn lone_surrogate(surrogate: u16) -> Self::Error;
}

enum Strict {}

impl Hooks for Strict {
    type Error = StrictLoadError;

    fn enter(_depth: usize) -> Result<(), Self::Error> {
        // A stray closing bracket can lower the preliminary nesting count,
        // but the parser always stops at that bracket.
        Ok(())
    }

    fn constant(constant: Constant) -> Result<Value, Self::Error> {
        Err(StrictLoadError::Constant(constant))
    }

    fn number(literal: &str, is_float: bool) -> Result<Value, Self::Error> {
        // The finite-double check takes precedence over Python's digit limit,
        // even for integer literals.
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
        if let Some((key, _)) = pairs.iter().find(|(key, _)| !seen.insert(key)) {
            return Err(StrictLoadError::DuplicateKey(key.py_repr()));
        }
        Ok(pairs)
    }

    fn lone_surrogate(surrogate: u16) -> Self::Error {
        StrictLoadError::LoneSurrogate(surrogate)
    }
}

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
        // Python keeps the first position and the last value of each key.
        let mut places: HashMap<PyText, usize> = HashMap::with_capacity(pairs.len());
        let mut kept: Vec<(PyText, Scanned)> = Vec::with_capacity(pairs.len());
        for (key, value) in pairs {
            match places.entry(key.clone()) {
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

fn read<H: Hooks>(text: &str) -> Result<Value, H::Error> {
    let mut reader = Reader::<H> {
        text,
        at: 0,
        hooks: PhantomData,
    };
    if text.starts_with('\u{FEFF}') {
        return Err(reader.error(SyntaxProblem::ByteOrderMark));
    }
    reader.skip_whitespace();
    let scanned = reader.value(0)?;
    reader.skip_whitespace();
    if reader.at != text.len() {
        return Err(reader.error(SyntaxProblem::ExtraData));
    }
    match scanned.lone {
        Some(surrogate) => Err(H::lone_surrogate(surrogate)),
        None => Ok(scanned.value),
    }
}

/// A surrogate error belongs to its value. A later duplicate key can
/// discard that value before the plain reader checks for surrogates.
struct Scanned {
    value: Value,
    lone: Option<u16>,
}

impl Scanned {
    fn bare(value: Value) -> Self {
        Self { value, lone: None }
    }

    fn object(pairs: Vec<(PyText, Scanned)>) -> Self {
        let lone = pairs
            .iter()
            .find_map(|(key, value)| key.first_surrogate().or(value.lone));
        let object = pairs
            .into_iter()
            .map(|(key, value)| (key.into_string(), value.value))
            .collect();
        Self {
            value: Value::Dict(object),
            lone,
        }
    }
}

struct Reader<'t, H> {
    text: &'t str,
    at: usize,
    hooks: PhantomData<H>,
}

impl<H: Hooks> Reader<'_, H> {
    fn value(&mut self, depth: usize) -> Result<Scanned, H::Error> {
        match self.peek() {
            Some(b'"') => {
                let string = string::scan(self.text, &mut self.at)?;
                Ok(Scanned {
                    lone: string.first_surrogate(),
                    value: Value::Str(string.into_string()),
                })
            }
            Some(b'{') => {
                H::enter(depth)?;
                self.object(depth + 1)
            }
            Some(b'[') => {
                H::enter(depth)?;
                self.array(depth + 1)
            }
            Some(b'n') if self.eat("null") => Ok(Scanned::bare(Value::Null)),
            Some(b't') if self.eat("true") => Ok(Scanned::bare(Value::Bool(true))),
            Some(b'f') if self.eat("false") => Ok(Scanned::bare(Value::Bool(false))),
            Some(b'N') => self.constant(Constant::NaN),
            Some(b'I') => self.constant(Constant::Infinity),
            Some(b'-') if self.eat(Constant::NegativeInfinity.as_str()) => {
                H::constant(Constant::NegativeInfinity).map(Scanned::bare)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.error(SyntaxProblem::ExpectingValue)),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Scanned, H::Error> {
        self.at += 1;
        self.skip_whitespace();
        let mut pairs = Vec::new();
        if !self.eat("}") {
            loop {
                if self.peek() != Some(b'"') {
                    return Err(self.error(SyntaxProblem::ExpectingPropertyName));
                }
                let key = string::scan(self.text, &mut self.at)?;
                self.skip_whitespace();
                if !self.eat(":") {
                    return Err(self.error(SyntaxProblem::ExpectingColon));
                }
                self.skip_whitespace();
                pairs.push((key, self.value(depth)?));
                if !self.next_member("}", SyntaxProblem::TrailingCommaInObject)? {
                    break;
                }
            }
        }
        H::object(pairs).map(Scanned::object)
    }

    fn array(&mut self, depth: usize) -> Result<Scanned, H::Error> {
        self.at += 1;
        self.skip_whitespace();
        let mut items = Vec::new();
        let mut lone = None;
        if !self.eat("]") {
            loop {
                let item = self.value(depth)?;
                lone = lone.or(item.lone);
                items.push(item.value);
                if !self.next_member("]", SyntaxProblem::TrailingCommaInArray)? {
                    break;
                }
            }
        }
        Ok(Scanned {
            value: Value::List(items),
            lone,
        })
    }

    /// Consumes a closing delimiter or a comma before the next member.
    /// Python reports a trailing comma at the comma itself.
    fn next_member(&mut self, close: &str, trailing: SyntaxProblem) -> Result<bool, H::Error> {
        self.skip_whitespace();
        if self.eat(close) {
            return Ok(false);
        }
        let comma = self.at;
        if !self.eat(",") {
            return Err(self.error(SyntaxProblem::ExpectingComma));
        }
        self.skip_whitespace();
        if self.text[self.at..].starts_with(close) {
            return Err(JSONDecodeError::new(trailing, self.text, comma).into());
        }
        Ok(true)
    }

    fn constant(&mut self, constant: Constant) -> Result<Scanned, H::Error> {
        if !self.eat(constant.as_str()) {
            return Err(self.error(SyntaxProblem::ExpectingValue));
        }
        H::constant(constant).map(Scanned::bare)
    }

    fn number(&mut self) -> Result<Scanned, H::Error> {
        let start = self.at;
        self.eat("-");
        if !self.eat("0") && !self.skip_digits() {
            return Err(
                JSONDecodeError::new(SyntaxProblem::ExpectingValue, self.text, start).into(),
            );
        }

        // An incomplete fraction or exponent belongs to the following
        // input. The enclosing reader reports the error at its first byte.
        let integer_end = self.at;
        if self.eat(".") && !self.skip_digits() {
            self.at = integer_end;
        }
        let exponent = self.at;
        if self.eat("e") || self.eat("E") {
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if !self.skip_digits() {
                self.at = exponent;
            }
        }
        H::number(&self.text[start..self.at], self.at != integer_end).map(Scanned::bare)
    }

    fn skip_digits(&mut self) -> bool {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at > start
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn eat(&mut self, token: &str) -> bool {
        if self.text[self.at..].starts_with(token) {
            self.at += token.len();
            return true;
        }
        false
    }

    fn error(&self, problem: SyntaxProblem) -> H::Error {
        JSONDecodeError::new(problem, self.text, self.at).into()
    }
}

fn double(literal: &str) -> f64 {
    literal
        .parse()
        .expect("a JSON number should parse as a double")
}
