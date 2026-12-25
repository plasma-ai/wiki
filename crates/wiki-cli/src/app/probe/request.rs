//! Decoding and validating one JSON request.

use std::io;
use std::path::Path;

use serde_json::Map;
use serde_json::Value;
use wiki_core::Context;
use wiki_core::RelativePath;

use crate::app::probe::MAP;
use crate::app::probe::TAG;
use crate::app::probe::TUPLE;
use crate::config::Config;

/// A request must contain exactly `name` and `args`.
pub(super) struct Request {
    pub(super) name: String,
    arguments: Map<String, Value>,
}

impl Request {
    pub(super) fn parse(line: &[u8]) -> Result<Self, InvalidRequestError> {
        let Value::Object(mut request) =
            serde_json::from_slice(line).map_err(InvalidRequestError::NotJson)?
        else {
            return Err(InvalidRequestError::NotARequest);
        };
        let (Some(Value::String(name)), Some(Value::Object(arguments)), true) = (
            request.remove("name"),
            request.remove("args"),
            request.is_empty(),
        ) else {
            return Err(InvalidRequestError::NotARequest);
        };
        Ok(Self { name, arguments })
    }

    pub(super) fn arguments<'a>(
        &'a self,
        config: &'a Config,
        context: Context<'a>,
    ) -> Arguments<'a> {
        Arguments {
            given: &self.arguments,
            read: 0,
            config,
            context,
        }
    }
}

/// A probe reads each parameter once. The final count detects extra arguments.
pub(super) struct Arguments<'a> {
    given: &'a Map<String, Value>,
    read: usize,
    pub(super) config: &'a Config,
    pub(super) context: Context<'a>,
}

impl<'a> Arguments<'a> {
    pub(super) fn text(&mut self, name: &'static str) -> Result<&'a str, InvalidRequestError> {
        self.decode(name, "a string", Value::as_str)
    }

    pub(super) fn relative_path(
        &mut self,
        name: &'static str,
    ) -> Result<RelativePath, InvalidRequestError> {
        RelativePath::new(self.text(name)?)
            .ok()
            .ok_or(InvalidRequestError::WrongType {
                name,
                expected: "a path below a wiki's root",
            })
    }

    pub(super) fn optional_text(
        &mut self,
        name: &'static str,
    ) -> Result<Option<&'a str>, InvalidRequestError> {
        self.decode(name, "a string or null", |value| match value {
            Value::Null => Some(None),
            _ => value.as_str().map(Some),
        })
    }

    pub(super) fn boolean(&mut self, name: &'static str) -> Result<bool, InvalidRequestError> {
        self.decode(name, "a boolean", Value::as_bool)
    }

    pub(super) fn bytes(&mut self, name: &'static str) -> Result<Vec<u8>, InvalidRequestError> {
        self.decode(name, "a list of bytes", |value| {
            value
                .as_array()?
                .iter()
                .map(|item| u8::try_from(item.as_u64()?).ok())
                .collect()
        })
    }

    pub(super) fn integer(&mut self, name: &'static str) -> Result<i32, InvalidRequestError> {
        self.decode(name, "an integer of 32 bits", |value| {
            i32::try_from(value.as_i64()?).ok()
        })
    }

    pub(super) fn wide_integer(&mut self, name: &'static str) -> Result<i64, InvalidRequestError> {
        self.decode(name, "an integer of 64 bits", Value::as_i64)
    }

    pub(super) fn count(&mut self, name: &'static str) -> Result<usize, InvalidRequestError> {
        self.decode(name, "a count", count)
    }

    pub(super) fn optional_count(
        &mut self,
        name: &'static str,
    ) -> Result<Option<usize>, InvalidRequestError> {
        self.decode(name, "a count or null", |value| match value {
            Value::Null => Some(None),
            _ => count(value).map(Some),
        })
    }

    /// Python's `float.hex` preserves negative zero and represents infinities and NaN.
    pub(super) fn double(&mut self, name: &'static str) -> Result<f64, InvalidRequestError> {
        self.decode(name, "a double as float.hex writes it", |value| {
            from_hex(value.as_str()?)
        })
    }

    pub(super) fn texts(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<&'a str>, InvalidRequestError> {
        self.decode(name, "a list of strings", texts)
    }

    pub(super) fn text_tuple(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<&'a str>, InvalidRequestError> {
        self.decode(name, "a tuple of strings", text_tuple)
    }

    pub(super) fn text_tuples(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<Vec<&'a str>>, InvalidRequestError> {
        self.decode(name, "a list of tuples of strings", |value| {
            value.as_array()?.iter().map(text_tuple).collect()
        })
    }

    pub(super) fn text_lists(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<Vec<&'a str>>, InvalidRequestError> {
        self.decode(name, "a list of lists of strings", |value| {
            value.as_array()?.iter().map(texts).collect()
        })
    }

    /// Preserves the order of the mapping's key-value pairs.
    pub(super) fn mapping(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<(&'a str, &'a Value)>, InvalidRequestError> {
        self.decode(name, "a mapping of strings", |value| {
            tagged_items(value, MAP)?
                .iter()
                .map(|item| match item.as_array()?.as_slice() {
                    [Value::String(key), value] => Some((key.as_str(), value)),
                    _ => None,
                })
                .collect()
        })
    }

    /// Surrogates are valid code points even though they are not Rust `char`s.
    pub(super) fn code_point(&mut self, name: &'static str) -> Result<u32, InvalidRequestError> {
        self.decode(name, "a code point", |value| {
            let point = u32::try_from(value.as_u64()?).ok()?;
            (point <= u32::from(char::MAX)).then_some(point)
        })
    }

    pub(super) fn cwd(&self) -> Result<&'a Path, InvalidRequestError> {
        self.config.cwd.as_deref().ok().ok_or_else(|| {
            InvalidRequestError::Unbuilt(io::Error::other("the working folder cannot be read"))
        })
    }

    /// Rejects extra arguments after the handler has read its parameters.
    pub(super) fn finish(self) -> Result<(), InvalidRequestError> {
        if self.read == self.given.len() {
            Ok(())
        } else {
            Err(InvalidRequestError::UnreadArguments {
                given: self.given.len(),
                read: self.read,
            })
        }
    }

    fn decode<T>(
        &mut self,
        name: &'static str,
        expected: &'static str,
        parse: impl FnOnce(&'a Value) -> Option<T>,
    ) -> Result<T, InvalidRequestError> {
        let value = self
            .given
            .get(name)
            .ok_or(InvalidRequestError::MissingArgument(name))?;
        self.read += 1;
        parse(value).ok_or(InvalidRequestError::WrongType { name, expected })
    }
}

/// Protocol errors returned under `invalid`, with their original cause.
#[derive(Debug, thiserror::Error)]
pub(super) enum InvalidRequestError {
    #[error("the line is no JSON text")]
    NotJson(#[source] serde_json::Error),
    #[error("the line is no object of a `name` and its `args`")]
    NotARequest,
    #[error("the probe answers for no function named {0:?}")]
    UnknownName(String),
    #[error("the request gives no argument for `{0}`")]
    MissingArgument(&'static str),
    #[error("the argument for `{name}` is not {expected}")]
    WrongType {
        name: &'static str,
        expected: &'static str,
    },
    #[error("the tree of the request cannot be built")]
    Unbuilt(#[source] io::Error),
    #[error("the request gives {given} arguments, and the function takes {read}")]
    UnreadArguments { given: usize, read: usize },
}

fn count(value: &Value) -> Option<usize> {
    usize::try_from(value.as_u64()?).ok()
}

fn texts(value: &Value) -> Option<Vec<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}

fn text_tuple(value: &Value) -> Option<Vec<&str>> {
    tagged_items(value, TUPLE)?
        .iter()
        .map(Value::as_str)
        .collect()
}

/// Only the tag and the items are allowed in a tagged container.
fn tagged_items<'a>(value: &'a Value, tag: &str) -> Option<&'a [Value]> {
    let object = value.as_object()?;
    if object.len() != 2 || object.get(TAG)?.as_str()? != tag {
        return None;
    }
    object.get("items")?.as_array().map(Vec::as_slice)
}

/// Decodes Python's `float.hex` representation without rounding.
fn from_hex(text: &str) -> Option<f64> {
    // The leading bit is implicit in a normal double. Each hex digit
    // carries four of the remaining bits.
    const FRACTION_BITS: u32 = f64::MANTISSA_DIGITS - 1;
    const EXPONENT_BIAS: i32 = f64::MAX_EXP - 1;
    const MIN_EXPONENT: i32 = 1 - EXPONENT_BIAS;

    match text {
        "nan" => return Some(f64::NAN),
        "inf" => return Some(f64::INFINITY),
        "-inf" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (significand, exponent) = text.strip_prefix("0x")?.split_once('p')?;
    let exponent: i32 = exponent.parse().ok()?;
    let (lead, fraction) = significand.split_once('.')?;
    let fraction = if fraction == "0" {
        0
    } else if u32::try_from(fraction.len()).ok()? == FRACTION_BITS / 4 {
        u64::from_str_radix(fraction, 16).ok()?
    } else {
        return None;
    };
    // Subnormal numbers use the smallest normal exponent with a zero
    // leading bit. Zero itself is spelled `0x0.0p+0`.
    let biased = match (lead, exponent) {
        ("1", MIN_EXPONENT..=EXPONENT_BIAS) => u64::try_from(exponent + EXPONENT_BIAS).ok()?,
        ("0", MIN_EXPONENT) => 0,
        ("0", 0) if fraction == 0 => 0,
        _ => return None,
    };
    let sign = u64::from(negative) << (u64::BITS - 1);
    Some(f64::from_bits(sign | (biased << FRACTION_BITS) | fraction))
}
