//! JSON parsing for user-provided settings.
//!
//! Delimiters are ASCII. The cursor counts bytes until an error needs a
//! character offset.

use std::collections::HashSet;

use crate::json::Int;
use crate::json::NESTING_LIMIT;
use crate::json::ParseError;
use crate::json::Value;
use crate::json::string;
use crate::repr;

/// Reads one JSON value, preserving object order and integer precision.
///
/// # Errors
///
/// Returns a [`ParseError`] for invalid syntax, duplicate keys, unpaired
/// surrogates, numbers outside the finite double range or excessive nesting.
pub fn parse(text: &str) -> Result<Value, ParseError> {
    let mut reader = Reader { text, at: 0 };
    if text.starts_with('\u{FEFF}') {
        return Err(reader.error("remove the UTF-8 byte order mark"));
    }
    reader.skip_whitespace();
    let value = reader.value(0)?;
    reader.skip_whitespace();
    if reader.at != text.len() {
        return Err(reader.error("unexpected text after the JSON value"));
    }
    Ok(value)
}

struct Reader<'t> {
    text: &'t str,
    at: usize,
}

impl Reader<'_> {
    fn value(&mut self, depth: u8) -> Result<Value, ParseError> {
        match self.peek() {
            Some(b'"') => string::scan(self.text, &mut self.at).map(Value::Str),
            Some(b'{' | b'[') if depth + 1 == NESTING_LIMIT => Err(ParseError::Nesting),
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'n') if self.eat("null") => Ok(Value::Null),
            Some(b't') if self.eat("true") => Ok(Value::Bool(true)),
            Some(b'f') if self.eat("false") => Ok(Value::Bool(false)),
            Some(b'N') if self.eat("NaN") => Err(ParseError::Constant("NaN")),
            Some(b'I') if self.eat("Infinity") => Err(ParseError::Constant("Infinity")),
            Some(b'-') if self.eat("-Infinity") => Err(ParseError::Constant("-Infinity")),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.error("expected a JSON value")),
        }
    }

    fn object(&mut self, depth: u8) -> Result<Value, ParseError> {
        self.at += 1;
        self.skip_whitespace();
        let mut pairs = Vec::new();
        if !self.eat("}") {
            loop {
                if self.peek() != Some(b'"') {
                    return Err(self.error("expected a double-quoted key"));
                }
                let key = string::scan(self.text, &mut self.at)?;
                self.skip_whitespace();
                if !self.eat(":") {
                    return Err(self.error("expected a colon after the key"));
                }
                self.skip_whitespace();
                pairs.push((key, self.value(depth)?));
                if !self.next_member("}")? {
                    break;
                }
            }
        }
        // Borrow the finished keys so duplicate detection needs no string copies.
        let mut seen = HashSet::with_capacity(pairs.len());
        for (key, _) in &pairs {
            if !seen.insert(key) {
                return Err(ParseError::DuplicateKey(repr::py_repr(key)));
            }
        }
        Ok(Value::Dict(pairs))
    }

    fn array(&mut self, depth: u8) -> Result<Value, ParseError> {
        self.at += 1;
        self.skip_whitespace();
        let mut items = Vec::new();
        if !self.eat("]") {
            loop {
                items.push(self.value(depth)?);
                if !self.next_member("]")? {
                    break;
                }
            }
        }
        Ok(Value::List(items))
    }

    /// Consumes a closing delimiter or a comma before the next member.
    fn next_member(&mut self, close: &str) -> Result<bool, ParseError> {
        self.skip_whitespace();
        if self.eat(close) {
            return Ok(false);
        }
        let comma = self.at;
        if !self.eat(",") {
            return Err(self.error("expected a comma between entries"));
        }
        self.skip_whitespace();
        if self.text[self.at..].starts_with(close) {
            return Err(ParseError::syntax(self.text, comma, "trailing comma"));
        }
        Ok(true)
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.at;
        self.eat("-");
        if !self.eat("0") && !self.skip_digits() {
            return Err(ParseError::syntax(self.text, start, "expected a number"));
        }

        let integer_end = self.at;
        if self.eat(".") && !self.skip_digits() {
            return Err(self.error("expected digits after the decimal point"));
        }
        if self.eat("e") || self.eat("E") {
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if !self.skip_digits() {
                return Err(self.error("expected digits in the exponent"));
            }
        }
        let literal = &self.text[start..self.at];
        let number: f64 = literal.parse().expect("the scanner accepted a JSON number");
        if !number.is_finite() {
            Err(ParseError::TooLarge)
        } else if self.at == integer_end {
            Ok(Value::Int(Int::from_literal(literal)))
        } else {
            Ok(Value::Float(number))
        }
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

    fn error(&self, message: &'static str) -> ParseError {
        ParseError::syntax(self.text, self.at, message)
    }
}
