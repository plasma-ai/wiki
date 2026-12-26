//! Ordered JSON values for settings, staged files and command output.

use std::cmp::Ordering;
use std::fmt;

use serde::Serialize;
use serde::Serializer;
use serde_json::value::RawValue;

use crate::text;

mod read;
mod string;

pub use crate::json::read::parse;

/// Reject containers at this depth to keep settings readable by clients
/// with the default serde_json recursion limit.
const NESTING_LIMIT: u8 = 128;

/// A JSON value.
///
/// Objects keep their keys in input order. Numbers with a decimal point or
/// exponent become [`Value::Float`]. Other numbers become [`Value::Int`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An integer with its full decimal precision.
    Int(Int),
    /// A number with a decimal point or exponent.
    Float(f64),
    /// A string.
    Str(String),
    /// An array.
    List(Vec<Value>),
    /// An object with each key present once.
    Dict(Vec<(String, Value)>),
}

impl Value {
    /// Sorts object keys recursively for comparisons that ignore field order.
    /// Arrays always keep their element order.
    #[must_use = "sorting returns the ordered value"]
    pub fn sorted(mut self) -> Self {
        self.sort_keys();
        self
    }

    fn sort_keys(&mut self) {
        match self {
            Self::Dict(fields) => {
                fields.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                for (_, value) in fields {
                    value.sort_keys();
                }
            }
            Self::List(items) => {
                for item in items {
                    item.sort_keys();
                }
            }
            _ => {}
        }
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Int(number) => {
                // Keep unbounded integers numeric without narrowing through a float.
                let literal: &RawValue =
                    serde_json::from_str(number.as_str()).map_err(serde::ser::Error::custom)?;
                literal.serialize(serializer)
            }
            Self::Float(number) => serializer.serialize_f64(*number),
            Self::Str(value) => serializer.serialize_str(value),
            Self::List(items) => items.serialize(serializer),
            Self::Dict(fields) => serializer.collect_map(fields.iter().map(|(k, v)| (k, v))),
        }
    }
}

/// Writes UTF-8 with two-space indentation and the original object order.
pub fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).expect("JSON values have string keys and valid numbers")
}

/// An arbitrary-precision integer in decimal form without leading zeros or `-0`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Int {
    decimal: String,
}

impl Int {
    /// Returns the decimal text of the integer.
    pub fn as_str(&self) -> &str {
        &self.decimal
    }

    /// The scanner has already rejected leading zeros.
    fn from_literal(literal: &str) -> Self {
        let decimal = if literal == "-0" { "0" } else { literal };
        Self {
            decimal: decimal.to_owned(),
        }
    }
}

impl From<usize> for Int {
    fn from(value: usize) -> Self {
        Self {
            decimal: value.to_string(),
        }
    }
}

impl From<u64> for Int {
    fn from(value: u64) -> Self {
        Self {
            decimal: value.to_string(),
        }
    }
}

impl From<i64> for Int {
    fn from(value: i64) -> Self {
        Self {
            decimal: value.to_string(),
        }
    }
}

/// Compare integers by sign and magnitude without narrowing them.
impl Ord for Int {
    fn cmp(&self, other: &Self) -> Ordering {
        // Without leading zeros, more digits mean a greater magnitude.
        // Equal-length magnitudes compare lexicographically.
        let magnitude =
            |left: &str, right: &str| left.len().cmp(&right.len()).then_with(|| left.cmp(right));
        match (
            self.decimal.strip_prefix('-'),
            other.decimal.strip_prefix('-'),
        ) {
            (None, None) => magnitude(&self.decimal, &other.decimal),
            (Some(ours), Some(theirs)) => magnitude(theirs, ours),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
        }
    }
}

impl PartialOrd for Int {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Int {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.decimal)
    }
}

/// Invalid JSON or a value the settings format cannot represent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// Invalid syntax at a position in the original document.
    #[error("{message} at line {line} column {column}")]
    Syntax {
        /// The problem with this token.
        message: &'static str,
        /// One-based line number.
        line: usize,
        /// One-based character position within the line.
        column: usize,
    },
    /// The document has too many open arrays and objects.
    #[error("nested more than {} levels deep", NESTING_LIMIT - 1)]
    Nesting,
    /// A nonfinite constant outside the JSON grammar.
    #[error("{0} is not a JSON number")]
    Constant(&'static str),
    /// A numeric literal overflows a double.
    #[error("number too large to represent")]
    TooLarge,
    /// The repeated key, quoted for display.
    #[error("duplicate key {0}")]
    DuplicateKey(String),
    /// The first unpaired surrogate in the document.
    #[error("lone surrogate escape \\u{0:04x} in a string")]
    LoneSurrogate(u16),
}

impl ParseError {
    /// Count characters only on failure so a multibyte character takes one column.
    fn syntax(text: &str, at: usize, message: &'static str) -> Self {
        let before = &text[..at];
        let line = before.matches('\n').count() + 1;
        let start = before.rfind('\n').map_or(0, |end| end + 1);
        let column = text::len(&before[start..]) + 1;
        Self::Syntax {
            message,
            line,
            column,
        }
    }
}
