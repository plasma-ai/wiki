//! Python-compatible JSON values, readers and writer.
//!
//! [`strict_loads`] validates settings. [`loads`] accepts Python's extensions
//! for external files. Both report syntax errors at the same code point as
//! CPython's scanner. [`dumps`] writes either kind of value.

use std::cmp::Ordering;
use std::fmt;
use std::sync::LazyLock;

use crate::float;
use crate::re::Flags;
use crate::re::Pattern;
use crate::repr;
use crate::text;

mod read;
mod string;
mod write;

pub use crate::json::write::DumpOptions;
pub use crate::json::write::dumps;

/// The first forbidden nesting depth for [`strict_loads`]. This keeps settings
/// within the default nesting limit of readers such as `serde_json`.
pub const NESTING_LIMIT: u8 = 128;

/// Python's default decimal digit limit (`sys.int_info.default_max_str_digits`).
pub const INT_MAX_STR_DIGITS: usize = 4_300;

/// The maximum nesting depth for [`loads`]. Reading, writing, formatting
/// and dropping a value this deep must fit on a 2 MiB worker stack.
pub const LOADS_DEPTH_LIMIT: usize = 512;

/// A bracket or a whole string, including an unterminated one. The nesting
/// check ignores brackets inside strings even in malformed input.
pub static NESTING_TOKEN: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r#""[^"\\]*(?:\\.[^"\\]*)*"?|[\[\]{}]"#,
        Flags {
            dot_all: true,
            ..Flags::default()
        },
    )
    .expect("the JSON nesting token should compile")
});

/// A JSON value as represented by Python.
///
/// Objects keep their keys in input order. Numbers with a decimal point or
/// exponent become [`Value::Float`]. Other numbers become [`Value::Int`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `null`, Python's `None`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An integer, Python's `int`.
    Int(Int),
    /// A Python `float`, including nonfinite constants accepted by [`loads`].
    Float(f64),
    /// A string, Python's `str`.
    Str(String),
    /// An array, Python's `list`.
    List(Vec<Value>),
    /// An object, Python's `dict`, with each key present once.
    Dict(Vec<(String, Value)>),
}

impl Value {
    /// Returns the Python `repr` of this value, e.g. `{'a': [1, 2.5, None]}`.
    ///
    /// Strings use [`repr::py_repr`] and floats use [`float::py_float_repr`].
    pub fn py_repr(&self) -> String {
        let mut repr = String::new();
        self.write_repr(&mut repr);
        repr
    }

    fn write_repr(&self, repr: &mut String) {
        match self {
            Self::Null => repr.push_str("None"),
            Self::Bool(true) => repr.push_str("True"),
            Self::Bool(false) => repr.push_str("False"),
            Self::Int(int) => repr.push_str(int.as_str()),
            Self::Float(value) => repr.push_str(&float::py_float_repr(*value)),
            Self::Str(text) => repr.push_str(&repr::py_repr(text)),
            Self::List(items) => {
                repr.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        repr.push_str(", ");
                    }
                    item.write_repr(repr);
                }
                repr.push(']');
            }
            Self::Dict(pairs) => {
                repr.push('{');
                for (index, (key, item)) in pairs.iter().enumerate() {
                    if index > 0 {
                        repr.push_str(", ");
                    }
                    repr.push_str(&repr::py_repr(key));
                    repr.push_str(": ");
                    item.write_repr(repr);
                }
                repr.push('}');
            }
        }
    }
}

/// Python's `int` conversion error applies to both JSON and regex literals.
pub(crate) fn digit_limit_message(digits: usize) -> String {
    format!(
        "Exceeds the limit ({INT_MAX_STR_DIGITS} digits) for integer string conversion: \
         value has {digits} digits; use sys.set_int_max_str_digits() to increase the limit"
    )
}

/// An arbitrary-precision integer in decimal form without leading zeros or `-0`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Int {
    decimal: String,
}

impl Int {
    /// Returns the decimal text of the integer, as Python's `str` writes it.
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

/// Integers compare by their values, as Python's do.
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

/// A settings validation error, corresponding to Python's `ValueError`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StrictLoadError {
    /// A syntax error from the JSON scanner.
    #[error(transparent)]
    Syntax(#[from] JSONDecodeError),
    /// The number of open arrays and objects reaches [`NESTING_LIMIT`].
    #[error("nested more than {} levels deep", NESTING_LIMIT - 1)]
    Nesting,
    /// A nonfinite constant outside the JSON grammar.
    #[error("{0} is not a JSON number")]
    Constant(Constant),
    /// A numeric literal overflows a double.
    #[error("number too large to represent")]
    TooLarge,
    /// The Python `repr` of a repeated object key.
    #[error("duplicate key {0}")]
    DuplicateKey(String),
    /// The first unpaired surrogate in the document.
    #[error("lone surrogate {} in a string", repr::py_repr_code_points([u32::from(*.0)].into_iter()))]
    LoneSurrogate(u16),
}

/// A Python decoding error or a representation limit of [`loads`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    /// A syntax error from the JSON scanner.
    #[error(transparent)]
    Syntax(#[from] JSONDecodeError),
    /// The digit count of an integer exceeding [`INT_MAX_STR_DIGITS`].
    #[error("{}", digit_limit_message(*.0))]
    Digits(usize),
    /// The first unpaired surrogate in the decoded value. A Rust string
    /// cannot hold one.
    #[error(
        "lone surrogate {} in a string, which the engine does not hold",
        repr::py_repr_code_points([u32::from(*.0)].into_iter())
    )]
    UnheldSurrogate(u16),
    /// The number of open arrays and objects exceeds [`LOADS_DEPTH_LIMIT`].
    #[error("nested more than {LOADS_DEPTH_LIMIT} levels deep, past the engine's limit")]
    TooDeep,
}

/// A nonfinite number accepted by Python's JSON reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Constant {
    /// `NaN`.
    NaN,
    /// `Infinity`.
    Infinity,
    /// `-Infinity`.
    NegativeInfinity,
}

impl Constant {
    /// Returns the constant as the text spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NaN => "NaN",
            Self::Infinity => "Infinity",
            Self::NegativeInfinity => "-Infinity",
        }
    }

    fn value(self) -> f64 {
        match self {
            Self::NaN => f64::NAN,
            Self::Infinity => f64::INFINITY,
            Self::NegativeInfinity => f64::NEG_INFINITY,
        }
    }
}

impl fmt::Display for Constant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Python's `json.JSONDecodeError` with a code point position, line and column.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{problem}: line {lineno} column {colno} (char {pos})")]
pub struct JSONDecodeError {
    problem: SyntaxProblem,
    pos: usize,
    lineno: usize,
    colno: usize,
}

impl JSONDecodeError {
    /// Python counts code points from zero and lines and columns from one.
    fn new(problem: SyntaxProblem, text: &str, at: usize) -> Self {
        let before = &text[..at];
        let pos = text::len(before);
        let lineno = before.matches('\n').count() + 1;
        let colno = match before.rfind('\n') {
            Some(newline) => text::len(&before[newline + 1..]) + 1,
            None => pos + 1,
        };
        Self {
            problem,
            pos,
            lineno,
            colno,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyntaxProblem {
    ExpectingValue,
    ExpectingPropertyName,
    ExpectingColon,
    ExpectingComma,
    TrailingCommaInObject,
    TrailingCommaInArray,
    UnterminatedString,
    InvalidControlCharacter,
    InvalidEscape,
    InvalidUnicodeEscape,
    ExtraData,
    ByteOrderMark,
}

impl fmt::Display for SyntaxProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ExpectingValue => "Expecting value",
            Self::ExpectingPropertyName => "Expecting property name enclosed in double quotes",
            Self::ExpectingColon => "Expecting ':' delimiter",
            Self::ExpectingComma => "Expecting ',' delimiter",
            Self::TrailingCommaInObject => "Illegal trailing comma before end of object",
            Self::TrailingCommaInArray => "Illegal trailing comma before end of array",
            Self::UnterminatedString => "Unterminated string starting at",
            Self::InvalidControlCharacter => "Invalid control character at",
            Self::InvalidEscape => r"Invalid \escape",
            Self::InvalidUnicodeEscape => r"Invalid \uXXXX escape",
            Self::ExtraData => "Extra data",
            Self::ByteOrderMark => "Unexpected UTF-8 BOM (decode using utf-8-sig)",
        })
    }
}

/// Parses strict JSON for settings.
///
/// The nesting check precedes all syntax checks. The scanner rejects
/// constants and overflow as it reaches each number, checks duplicate keys
/// when an object closes, and checks for unpaired surrogates only after
/// parsing the entire document.
///
/// # Errors
///
/// Returns [`StrictLoadError::Nesting`] at [`NESTING_LIMIT`],
/// [`StrictLoadError::Syntax`] for malformed JSON, [`StrictLoadError::Constant`]
/// for `NaN` or either infinity, [`StrictLoadError::TooLarge`] for overflow,
/// [`StrictLoadError::DuplicateKey`] for repeated object keys and
/// [`StrictLoadError::LoneSurrogate`] for an unpaired surrogate.
pub fn strict_loads(text: &str) -> Result<Value, StrictLoadError> {
    // An unmatched closing bracket takes the count below zero. Clamping
    // would change whether nesting or syntax is reported first.
    let mut depth = 0_i64;
    for token in NESTING_TOKEN.finditer(text) {
        match token.as_str() {
            "[" | "{" => {
                depth += 1;
                if depth >= i64::from(NESTING_LIMIT) {
                    return Err(StrictLoadError::Nesting);
                }
            }
            "]" | "}" => depth -= 1,
            _ => {}
        }
    }
    read::strict(text)
}

/// Reads `text` as Python's `json.loads` does.
///
/// Accepts nonfinite constants, floating-point overflow to infinity and
/// arbitrary-precision integers within Python's digit limit. A repeated
/// key keeps its first position and its last value.
///
/// # Errors
///
/// Returns [`LoadError::Syntax`] for malformed JSON, [`LoadError::Digits`]
/// for integers exceeding [`INT_MAX_STR_DIGITS`], [`LoadError::TooDeep`]
/// beyond [`LOADS_DEPTH_LIMIT`] and [`LoadError::UnheldSurrogate`] for an
/// unpaired surrogate in the decoded value.
pub fn loads(text: &str) -> Result<Value, LoadError> {
    read::plain(text)
}
