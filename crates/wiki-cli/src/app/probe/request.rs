//! A request of the probe: the function it names and the arguments it gives.

use std::io;
use std::path::Path;
use std::path::PathBuf;

use serde_json::Map;
use serde_json::Value;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::git::Git;
use wiki_core::root::Places;

use crate::app::probe::MAP;
use crate::app::probe::TAG;
use crate::app::probe::TUPLE;

/// One request: a JSON object that holds `name`, the name of a function, and
/// `args`, an object that gives each argument under the name of its
/// parameter.
pub(super) struct Request {
    name: String,
    arguments: Map<String, Value>,
}

impl Request {
    /// Reads the request one line holds.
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

    /// Returns the name of the function the request asks for.
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Returns the arguments of the request, none of them read yet, with
    /// the search path `tzpath` that a function given a zone finds it on,
    /// the folder `temp` that a function given a tree builds it in, the
    /// working folder `cwd` a relative path is read from, where it can be
    /// read, and the user's homes `places` a function that judges a folder
    /// reads.
    pub(super) fn arguments<'a>(
        &'a self,
        tzpath: &'a [PathBuf],
        temp: &'a Path,
        cwd: Option<&'a Path>,
        places: Places<'a>,
        git: &'a Git,
        context: Context<'a>,
    ) -> Arguments<'a> {
        Arguments {
            given: &self.arguments,
            read: 0,
            tzpath,
            temp,
            cwd,
            places,
            git,
            context,
        }
    }
}

/// The arguments of one request, which a function reads by parameter.
pub(super) struct Arguments<'a> {
    given: &'a Map<String, Value>,
    /// How many parameters the function has read. A function reads each of
    /// its parameters once, so this is how many of the arguments it took.
    read: usize,
    /// The folders a zone's file is looked for in, which v1 reads from its
    /// environment and not from its arguments.
    tzpath: &'a [PathBuf],
    /// The folder a tree of files is built in, for a function of the file
    /// system.
    temp: &'a Path,
    /// The working folder, where it can be read, for a function of the file
    /// system.
    cwd: Option<&'a Path>,
    /// What the run reads of the user's homes, for a function that judges
    /// whether a folder is a wiki's root.
    places: Places<'a>,
    /// How the run runs git, for a function that asks it.
    git: &'a Git,
    /// Whether the run has been asked to stop, for a function that checks.
    context: Context<'a>,
}

impl<'a> Arguments<'a> {
    /// Returns the argument of the parameter `name`, a text.
    pub(super) fn text(&mut self, name: &'static str) -> Result<&'a str, InvalidRequestError> {
        match self.argument(name)? {
            Value::String(text) => Ok(text),
            _ => Err(InvalidRequestError::WrongType {
                name,
                expected: "a string",
            }),
        }
    }

    /// Returns the argument of the parameter `name`, a path below a wiki's
    /// root.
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

    /// Returns the argument of the parameter `name`, a text or `None`.
    pub(super) fn optional_text(
        &mut self,
        name: &'static str,
    ) -> Result<Option<&'a str>, InvalidRequestError> {
        match self.argument(name)? {
            Value::Null => Ok(None),
            Value::String(text) => Ok(Some(text)),
            _ => Err(InvalidRequestError::WrongType {
                name,
                expected: "a string or null",
            }),
        }
    }

    /// Returns the argument of the parameter `name`, a boolean.
    pub(super) fn boolean(&mut self, name: &'static str) -> Result<bool, InvalidRequestError> {
        self.argument(name)?
            .as_bool()
            .ok_or(InvalidRequestError::WrongType {
                name,
                expected: "a boolean",
            })
    }

    /// Returns the argument of the parameter `name`, bytes, which a request
    /// gives as a list of integers from 0 to 255.
    pub(super) fn bytes(&mut self, name: &'static str) -> Result<Vec<u8>, InvalidRequestError> {
        let bytes = match self.argument(name)? {
            Value::Array(items) => items
                .iter()
                .map(|item| item.as_u64().and_then(|byte| u8::try_from(byte).ok()))
                .collect(),
            _ => None,
        };
        bytes.ok_or(InvalidRequestError::WrongType {
            name,
            expected: "a list of bytes",
        })
    }

    /// Returns the argument of the parameter `name`, an integer that fits
    /// 32 bits.
    pub(super) fn integer(&mut self, name: &'static str) -> Result<i32, InvalidRequestError> {
        self.argument(name)?
            .as_i64()
            .and_then(|integer| i32::try_from(integer).ok())
            .ok_or(InvalidRequestError::WrongType {
                name,
                expected: "an integer of 32 bits",
            })
    }

    /// Returns the argument of the parameter `name`, an integer that fits
    /// 64 bits.
    pub(super) fn wide_integer(&mut self, name: &'static str) -> Result<i64, InvalidRequestError> {
        self.argument(name)?
            .as_i64()
            .ok_or(InvalidRequestError::WrongType {
                name,
                expected: "an integer of 64 bits",
            })
    }

    /// Returns the argument of the parameter `name`, a count: an integer
    /// that is not negative.
    pub(super) fn count(&mut self, name: &'static str) -> Result<usize, InvalidRequestError> {
        self.argument(name)?
            .as_u64()
            .and_then(|count| usize::try_from(count).ok())
            .ok_or(InvalidRequestError::WrongType {
                name,
                expected: "a count",
            })
    }

    /// Returns the argument of the parameter `name`, a count or `None`.
    pub(super) fn optional_count(
        &mut self,
        name: &'static str,
    ) -> Result<Option<usize>, InvalidRequestError> {
        match self.argument(name)? {
            Value::Null => Ok(None),
            value => value
                .as_u64()
                .and_then(|count| usize::try_from(count).ok())
                .map(Some)
                .ok_or(InvalidRequestError::WrongType {
                    name,
                    expected: "a count or null",
                }),
        }
    }

    /// Returns the argument of the parameter `name`, a double, which a
    /// request gives as the text Python's `float.hex` writes, so that every
    /// double travels exactly, its NaN, infinities and negative zero among
    /// them.
    pub(super) fn double(&mut self, name: &'static str) -> Result<f64, InvalidRequestError> {
        self.argument(name)?
            .as_str()
            .and_then(from_hex)
            .ok_or(InvalidRequestError::WrongType {
                name,
                expected: "a double as float.hex writes it",
            })
    }

    /// Returns the argument of the parameter `name`, a list of texts.
    pub(super) fn texts(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<&'a str>, InvalidRequestError> {
        let texts = match self.argument(name)? {
            Value::Array(items) => items.iter().map(Value::as_str).collect(),
            _ => None,
        };
        texts.ok_or(InvalidRequestError::WrongType {
            name,
            expected: "a list of strings",
        })
    }

    /// Returns the argument of the parameter `name`, a tuple of texts, which
    /// a request gives in the marked form of a tuple.
    pub(super) fn text_tuple(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<&'a str>, InvalidRequestError> {
        texts_of_tuple(self.argument(name)?).ok_or(InvalidRequestError::WrongType {
            name,
            expected: "a tuple of strings",
        })
    }

    /// Returns the argument of the parameter `name`, a list of tuples of
    /// texts, each of which a request gives in the marked form of a tuple.
    pub(super) fn text_tuples(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<Vec<&'a str>>, InvalidRequestError> {
        let tuples = match self.argument(name)? {
            Value::Array(items) => items.iter().map(texts_of_tuple).collect(),
            _ => None,
        };
        tuples.ok_or(InvalidRequestError::WrongType {
            name,
            expected: "a list of tuples of strings",
        })
    }

    /// Returns the argument of the parameter `name`, a list of lists of
    /// texts.
    pub(super) fn text_lists(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<Vec<&'a str>>, InvalidRequestError> {
        let lists = match self.argument(name)? {
            Value::Array(items) => items
                .iter()
                .map(|item| match item {
                    Value::Array(texts) => texts.iter().map(Value::as_str).collect(),
                    _ => None,
                })
                .collect(),
            _ => None,
        };
        lists.ok_or(InvalidRequestError::WrongType {
            name,
            expected: "a list of lists of strings",
        })
    }

    /// Returns the argument of the parameter `name`, a mapping of texts to
    /// values, which a request gives in the marked form of a mapping: its
    /// pairs, in their order.
    pub(super) fn mapping(
        &mut self,
        name: &'static str,
    ) -> Result<Vec<(&'a str, &'a Value)>, InvalidRequestError> {
        let pairs = match self.argument(name)? {
            Value::Object(mapping) if mapping.get(TAG).and_then(Value::as_str) == Some(MAP) => {
                match mapping.get("items") {
                    Some(Value::Array(items)) if mapping.len() == 2 => items
                        .iter()
                        .map(|item| match item.as_array()?.as_slice() {
                            [Value::String(key), value] => Some((key.as_str(), value)),
                            _ => None,
                        })
                        .collect(),
                    _ => None,
                }
            }
            _ => None,
        };
        pairs.ok_or(InvalidRequestError::WrongType {
            name,
            expected: "a mapping of strings",
        })
    }

    /// Returns the argument of the parameter `name`, a code point: a
    /// surrogate is one, though no character has it.
    pub(super) fn code_point(&mut self, name: &'static str) -> Result<u32, InvalidRequestError> {
        self.argument(name)?
            .as_u64()
            .and_then(|point| u32::try_from(point).ok())
            .filter(|point| *point <= u32::from(char::MAX))
            .ok_or(InvalidRequestError::WrongType {
                name,
                expected: "a code point",
            })
    }

    /// Returns the folders a zone's file is looked for in.
    pub(super) fn tzpath(&self) -> &'a [PathBuf] {
        self.tzpath
    }

    /// Returns the folder a tree of files is built in.
    pub(super) fn temp(&self) -> &'a Path {
        self.temp
    }

    /// Returns the working folder, where it can be read.
    pub(super) fn cwd(&self) -> Option<&'a Path> {
        self.cwd
    }

    /// Returns what the run reads of the user's homes.
    pub(super) fn places(&self) -> Places<'a> {
        self.places
    }

    /// Returns how the run runs git.
    pub(super) fn git(&self) -> &'a Git {
        self.git
    }

    /// Returns whether the run has been asked to stop.
    pub(super) fn context(&self) -> Context<'a> {
        self.context
    }

    /// Checks that the function read every argument the request gives.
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

    fn argument(&mut self, name: &'static str) -> Result<&'a Value, InvalidRequestError> {
        let value = self
            .given
            .get(name)
            .ok_or(InvalidRequestError::MissingArgument(name))?;
        self.read += 1;
        Ok(value)
    }
}

/// A request the probe does not take.
#[derive(Debug, thiserror::Error)]
pub(super) enum InvalidRequestError {
    /// The line is no JSON text.
    #[error("the line is no JSON text")]
    NotJson(#[source] serde_json::Error),
    /// The line is no object that holds a name, arguments and nothing else.
    #[error("the line is no object of a `name` and its `args`")]
    NotARequest,
    /// The probe answers for no function of the name.
    #[error("the probe answers for no function named {0:?}")]
    UnknownName(String),
    /// The request gives no argument for a parameter of the function.
    #[error("the request gives no argument for `{0}`")]
    MissingArgument(&'static str),
    /// An argument is not of the type its parameter takes.
    #[error("the argument for `{name}` is not {expected}")]
    WrongType {
        /// The parameter.
        name: &'static str,
        /// What the parameter takes.
        expected: &'static str,
    },
    /// The tree of files the request describes cannot be built.
    #[error("the tree of the request cannot be built")]
    Unbuilt(#[source] io::Error),
    /// The request gives arguments for parameters the function does not
    /// have.
    #[error("the request gives {given} arguments, and the function takes {read}")]
    UnreadArguments {
        /// How many arguments the request gives.
        given: usize,
        /// How many parameters the function has.
        read: usize,
    },
}

/// Returns the texts of `value`, a tuple of texts in its marked form, or
/// `None` for any other value.
fn texts_of_tuple(value: &Value) -> Option<Vec<&str>> {
    match value {
        Value::Object(tuple) if tuple.get(TAG).and_then(Value::as_str) == Some(TUPLE) => {
            match tuple.get("items") {
                Some(Value::Array(items)) if tuple.len() == 2 => {
                    items.iter().map(Value::as_str).collect()
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Returns the double that `text` spells as Python's `float.hex` writes it:
/// `nan`, `inf` or `-inf`, or a sign, `0x1.` or `0x0.` and the 13 hex
/// digits of the significand (`0x0.0` for a zero), and `p` with the binary
/// exponent, -1022 for a subnormal.
fn from_hex(text: &str) -> Option<f64> {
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
    let exponent: i64 = exponent.parse().ok()?;
    let (lead, fraction) = significand.split_once('.')?;
    let fraction = if fraction == "0" {
        0
    } else if fraction.len() == 13 {
        u64::from_str_radix(fraction, 16).ok()?
    } else {
        return None;
    };
    let biased = match (lead, exponent) {
        ("1", -1022..=1023) => u64::try_from(exponent + 1023).ok()?,
        ("0", -1022) => 0,
        ("0", 0) if fraction == 0 => 0,
        _ => return None,
    };
    let sign = if negative { 1 << 63 } else { 0 };
    Some(f64::from_bits(sign | (biased << 52) | fraction))
}
