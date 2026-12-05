//! Python's `json` for JSON text: a value as `json.loads` reads it, v1's
//! strict reader, and the text `json.dumps` writes.
//!
//! [`strict_loads`] is v1's `wiki.util.json.strict_loads`, the reader of a
//! settings file: it refuses what the JSON grammar does not hold, each with
//! v1's words and in v1's order. [`loads`] is `json.loads` itself, which v1
//! calls on the files it does not own. Both read as the C scanner of the
//! oracle's interpreter reads, so a syntax error names the place Python
//! names, in Python's words. [`dumps`] writes a value as `json.dumps` does
//! under the options v1 passes it.

use std::cmp::Ordering;
use std::fmt;
use std::sync::LazyLock;

use crate::float;
use crate::re::Flags;
use crate::re::Pattern;
use crate::repr;

mod read;
mod write;

pub use crate::json::write::DumpOptions;
pub use crate::json::write::dumps;

/// How many arrays and objects [`strict_loads`] refuses to find open at
/// once: one more than the 127 a strict reader such as serde_json accepts,
/// so a text v1 accepts is one such a reader accepts too.
pub const NESTING_LIMIT: u8 = 128;

/// The most digits Python's `int` reads from a text by default
/// (`sys.int_info.default_max_str_digits`).
pub const INT_MAX_STR_DIGITS: usize = 4_300;

/// How many arrays and objects [`loads`] reads open at once: as many as a
/// thread of 2 MiB holds for the read, the writer, the `repr` and the drop
/// of the value, with room to spare. Python's reader reads as deep as the
/// interpreter's stack allows, which is far deeper, and then raises a
/// `RecursionError`.
pub const LOADS_DEPTH_LIMIT: usize = 512;

/// What the nesting count of [`strict_loads`] steps over: a string, closed
/// or running to the end of the text, whose brackets open nothing, or one
/// bracket.
pub static NESTING_TOKEN: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r#""[^"\\]*(?:\\.[^"\\]*)*"?|[\[\]{}]"#,
        Flags {
            dot_all: true,
            ..Flags::default()
        },
    )
    .expect("the gateway should compile the nesting token")
});

/// A value of JSON text, as Python holds it once read.
///
/// An object keeps its keys in the order of the text. A number literal with
/// a point or an exponent is a [`Value::Float`], and any other is a
/// [`Value::Int`] of any size, as Python's reader tells them apart.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `null`, Python's `None`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An integer, Python's `int`.
    Int(Int),
    /// A double, Python's `float`: from a literal with a point or an
    /// exponent, or from a constant [`loads`] reads.
    Float(f64),
    /// A string, Python's `str`.
    Str(String),
    /// An array, Python's `list`.
    List(Vec<Value>),
    /// An object, Python's `dict`: its keys and their values, in order, each
    /// key once.
    Dict(Vec<(String, Value)>),
}

impl Value {
    /// Returns the text Python's `repr` writes for the value: a `dict` as
    /// `{'a': 1}`, a `list` as `[1, 2.5]`, a string as
    /// [`repr::py_repr`] writes it, a float as [`float::py_float_repr`]
    /// does, and `True`, `False` and `None`.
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

/// An integer of any size, as Python's `int` holds one: its decimal text,
/// with a `-` before a negative one and no zero before its first digit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Int {
    decimal: String,
}

impl Int {
    /// Returns the decimal text of the integer, as Python's `str` writes it.
    pub fn as_str(&self) -> &str {
        &self.decimal
    }

    /// Returns the integer a JSON integer literal spells: `-0` is 0.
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
        // NOTE: The text holds no zero before its first digit and no `-0`,
        // so of two integers of one sign the one of more digits is the one
        // further from zero, and of as many digits the text tells them apart.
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

/// Why [`strict_loads`] refuses a text: a `ValueError`, with v1's text, or
/// the `json.JSONDecodeError` of Python's scanner, which is one too.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StrictLoadError {
    /// The text breaks the grammar of JSON, as Python's scanner reads it.
    #[error(transparent)]
    Syntax(#[from] JSONDecodeError),
    /// The text holds [`NESTING_LIMIT`] arrays and objects open at once.
    #[error("nested more than {} levels deep", NESTING_LIMIT - 1)]
    Nesting,
    /// The text holds a constant that no JSON number is.
    #[error("{0} is not a JSON number")]
    Constant(Constant),
    /// A number literal reads past the range of a double.
    #[error("number too large to represent")]
    TooLarge,
    /// An object names a key twice: the key, as Python's `repr` writes it.
    #[error("duplicate key {0}")]
    DuplicateKey(String),
    /// A string holds a surrogate that no escape pairs: the first one of the
    /// text.
    #[error("lone surrogate {} in a string", repr::py_repr_code_points([u32::from(*.0)].into_iter()))]
    LoneSurrogate(u16),
}

/// Why [`loads`] does not read a text: an error Python raises, or a limit
/// of the engine where Python reads the text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    /// The text breaks the grammar of JSON: the `json.JSONDecodeError` of
    /// Python's scanner.
    #[error(transparent)]
    Syntax(#[from] JSONDecodeError),
    /// An integer literal holds more digits than Python's `int` reads from a
    /// text by default, the `ValueError` Python raises: how many it holds.
    #[error(
        "Exceeds the limit ({INT_MAX_STR_DIGITS} digits) for integer string conversion: value has {0} digits; use sys.set_int_max_str_digits() to increase the limit"
    )]
    Digits(usize),
    /// A string holds a surrogate that no escape pairs, which Python reads
    /// and a Rust string cannot hold: the first one of the text.
    #[error(
        "lone surrogate {} in a string, which the engine does not hold",
        repr::py_repr_code_points([u32::from(*.0)].into_iter())
    )]
    UnheldSurrogate(u16),
    /// The text holds more than [`LOADS_DEPTH_LIMIT`] arrays and objects
    /// open at once, which Python reads as deep as its stack allows.
    #[error("nested more than {LOADS_DEPTH_LIMIT} levels deep, past the engine's limit")]
    TooDeep,
}

/// A constant Python's reader takes as a number and JSON does not hold.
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

    /// Returns the double Python's reader takes the constant for.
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

/// Python's `json.JSONDecodeError`: what the scanner expected or found, and
/// where, as a position in code points and the line and column of it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{problem}: line {lineno} column {colno} (char {pos})")]
pub struct JSONDecodeError {
    problem: SyntaxProblem,
    pos: usize,
    lineno: usize,
    colno: usize,
}

impl JSONDecodeError {
    /// Returns the error of `problem` at the byte offset `at` of `text`,
    /// placed as Python places it: the code points before it, the line from
    /// 1 and the column from 1.
    fn new(problem: SyntaxProblem, text: &str, at: usize) -> Self {
        let before = &text[..at];
        let pos = crate::text::len(before);
        let lineno = before.matches('\n').count() + 1;
        let colno = match before.rfind('\n') {
            Some(newline) => crate::text::len(&before[newline + 1..]) + 1,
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

/// What Python's scanner expected or found where it stopped, in its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyntaxProblem {
    /// A value was expected.
    ExpectingValue,
    /// A key was expected.
    ExpectingPropertyName,
    /// The `:` after a key was expected.
    ExpectingColon,
    /// A `,` or the end of the array or object was expected.
    ExpectingComma,
    /// A `,` ends an object.
    TrailingCommaInObject,
    /// A `,` ends an array.
    TrailingCommaInArray,
    /// A string runs to the end of the text.
    UnterminatedString,
    /// A string holds a control character.
    InvalidControlCharacter,
    /// A backslash escapes no character an escape names.
    InvalidEscape,
    /// A `\u` escape holds no four hex digits.
    InvalidUnicodeEscape,
    /// Text follows the value.
    ExtraData,
    /// The text opens with a byte-order mark.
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

/// Reads `text` as v1's `strict_loads` does: as JSON, refusing what the
/// JSON grammar does not hold.
///
/// The refusals come in v1's order. The nesting is counted on the text
/// first, so a text that opens [`NESTING_LIMIT`] arrays and objects at once
/// is refused whatever else it holds. The text is then read, and each
/// constant, number past the range of a double and key named twice is
/// refused where the reader meets it (a key at the close of its object),
/// after any syntax error before it. A lone surrogate is refused once the
/// whole text is read.
///
/// # Errors
///
/// Returns [`StrictLoadError::Nesting`] for a text nested to
/// [`NESTING_LIMIT`], [`StrictLoadError::Syntax`] for a syntax error,
/// [`StrictLoadError::Constant`] for `NaN`, `Infinity` or `-Infinity`,
/// [`StrictLoadError::TooLarge`] for a number past the range of a double,
/// [`StrictLoadError::DuplicateKey`] for an object that names a key twice,
/// and [`StrictLoadError::LoneSurrogate`] for a string with a lone
/// surrogate.
pub fn strict_loads(text: &str) -> Result<Value, StrictLoadError> {
    // A close before its open counts below zero, as v1's count does, so the
    // opens after it have that much more room.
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
/// It reads what [`strict_loads`] refuses: the constants as floats, a
/// number past the range of a double as an infinity or as an integer of its
/// digits, and a key named twice as its last value at its first place.
///
/// # Errors
///
/// Returns [`LoadError::Syntax`] for a syntax error,
/// [`LoadError::Digits`] for an integer literal of more digits than Python
/// reads, [`LoadError::TooDeep`] for a text nested past
/// [`LOADS_DEPTH_LIMIT`], and [`LoadError::UnheldSurrogate`] for a string
/// with a lone surrogate, which Python reads and a Rust string cannot hold.
pub fn loads(text: &str) -> Result<Value, LoadError> {
    read::plain(text)
}
