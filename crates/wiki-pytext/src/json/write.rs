//! Python's `json.dumps` formatting rules.

use std::fmt::Write as _;
use std::iter;

use crate::float;
use crate::json::Constant;
use crate::json::Value;

/// Formatting options with Python's `json.dumps` defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DumpOptions {
    /// Spaces per level, with each member on its own line. `None` writes
    /// the entire value on one line.
    pub indent: Option<usize>,
    /// Sorts object keys by code point instead of preserving insertion order.
    pub sort_keys: bool,
    /// Escapes DEL and non-ASCII characters as `\uXXXX` sequences.
    pub ensure_ascii: bool,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self {
            indent: None,
            sort_keys: false,
            ensure_ascii: true,
        }
    }
}

/// Formats a value like Python's `json.dumps`.
///
/// Finite floats use their Python `repr`. Other floats use the spellings
/// in [`Constant`]. Strings escape quotes, backslashes and control characters.
pub fn dumps(value: &Value, options: DumpOptions) -> String {
    let mut writer = Writer {
        options,
        text: String::new(),
    };
    writer.write(value, 0);
    writer.text
}

struct Writer {
    options: DumpOptions,
    text: String,
}

impl Writer {
    fn write(&mut self, value: &Value, level: usize) {
        match value {
            Value::Null => self.text.push_str("null"),
            Value::Bool(true) => self.text.push_str("true"),
            Value::Bool(false) => self.text.push_str("false"),
            Value::Int(int) => self.text.push_str(int.as_str()),
            Value::Float(double) => self.write_float(*double),
            Value::Str(string) => self.write_string(string),
            Value::List(items) => {
                self.text.push('[');
                for (index, item) in items.iter().enumerate() {
                    self.separate(index, level + 1);
                    self.write(item, level + 1);
                }
                if !items.is_empty() {
                    self.newline(level);
                }
                self.text.push(']');
            }
            Value::Dict(pairs) => {
                self.text.push('{');
                if self.options.sort_keys {
                    let mut ordered: Vec<_> = pairs.iter().collect();
                    ordered.sort_by(|left, right| left.0.cmp(&right.0));
                    self.write_pairs(ordered.into_iter(), level + 1);
                } else {
                    self.write_pairs(pairs.iter(), level + 1);
                }
                if !pairs.is_empty() {
                    self.newline(level);
                }
                self.text.push('}');
            }
        }
    }

    fn write_pairs<'a>(&mut self, pairs: impl Iterator<Item = &'a (String, Value)>, level: usize) {
        for (index, (key, item)) in pairs.enumerate() {
            self.separate(index, level);
            self.write_string(key);
            self.text.push_str(": ");
            self.write(item, level);
        }
    }

    fn separate(&mut self, index: usize, level: usize) {
        if index > 0 {
            self.text.push(',');
            if self.options.indent.is_none() {
                self.text.push(' ');
            }
        }
        self.newline(level);
    }

    fn newline(&mut self, level: usize) {
        if let Some(indent) = self.options.indent {
            self.text.push('\n');
            self.text.extend(iter::repeat_n(' ', indent * level));
        }
    }

    fn write_float(&mut self, double: f64) {
        if double.is_nan() {
            self.text.push_str(Constant::NaN.as_str());
        } else if double == f64::INFINITY {
            self.text.push_str(Constant::Infinity.as_str());
        } else if double == f64::NEG_INFINITY {
            self.text.push_str(Constant::NegativeInfinity.as_str());
        } else {
            self.text.push_str(&float::py_float_repr(double));
        }
    }

    fn write_string(&mut self, string: &str) {
        self.text.push('"');
        for c in string.chars() {
            match c {
                '"' => self.text.push_str("\\\""),
                '\\' => self.text.push_str("\\\\"),
                '\u{8}' => self.text.push_str("\\b"),
                '\u{C}' => self.text.push_str("\\f"),
                '\n' => self.text.push_str("\\n"),
                '\r' => self.text.push_str("\\r"),
                '\t' => self.text.push_str("\\t"),
                ' '..='~' => self.text.push(c),
                _ if c >= ' ' && !self.options.ensure_ascii => self.text.push(c),
                _ => {
                    // JSON escapes UTF-16 code units, including both halves
                    // of a surrogate pair.
                    let mut units = [0; 2];
                    for unit in c.encode_utf16(&mut units) {
                        let _ = write!(self.text, "\\u{unit:04x}");
                    }
                }
            }
        }
        self.text.push('"');
    }
}
