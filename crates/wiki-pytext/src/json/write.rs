//! The writer of JSON text: what Python's `json.dumps` writes for a value.

use std::fmt::Write as _;

use crate::float;
use crate::json::Value;

/// The options of `json.dumps` that v1 passes, each with Python's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DumpOptions {
    /// `indent`: the spaces each level of an array or object is indented
    /// by, each member on a line of its own; `None` writes the value on one
    /// line.
    pub indent: Option<usize>,
    /// `sort_keys`: write the keys of an object in the order of their code
    /// points, not in their own order.
    pub sort_keys: bool,
    /// `ensure_ascii`: escape each character past ASCII, and the DEL, as
    /// `\uXXXX`.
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

/// Returns the JSON text Python's `json.dumps` writes for `value` under
/// `options`.
///
/// Members are parted by `, ` on one line and by `,` and a line break under
/// an indent, and a key from its value by `: `. A float is written as its
/// `repr`, and its NaN and infinities as `NaN`, `Infinity` and `-Infinity`.
/// A string escapes `"`, `\` and the control characters, `\b`, `\f`, `\n`,
/// `\r` and `\t` by their letters and the others as `\u00XX`.
pub fn dumps(value: &Value, options: DumpOptions) -> String {
    let mut text = String::new();
    Writer {
        options,
        text: &mut text,
    }
    .write(value, 0);
    text
}

/// The text of one call of [`dumps`] as it is written.
struct Writer<'w> {
    options: DumpOptions,
    text: &'w mut String,
}

impl Writer<'_> {
    /// Writes `value`, whose array or object opens the level `level`.
    fn write(&mut self, value: &Value, level: usize) {
        match value {
            Value::Null => self.text.push_str("null"),
            Value::Bool(true) => self.text.push_str("true"),
            Value::Bool(false) => self.text.push_str("false"),
            Value::Int(int) => self.text.push_str(int.as_str()),
            Value::Float(double) => self.write_float(*double),
            Value::Str(string) => self.write_string(string),
            Value::List(items) => {
                if items.is_empty() {
                    self.text.push_str("[]");
                    return;
                }
                self.text.push('[');
                for (index, item) in items.iter().enumerate() {
                    self.separate(index, level + 1);
                    self.write(item, level + 1);
                }
                self.close(level);
                self.text.push(']');
            }
            Value::Dict(pairs) => {
                if pairs.is_empty() {
                    self.text.push_str("{}");
                    return;
                }
                let mut ordered: Vec<&(String, Value)> = pairs.iter().collect();
                if self.options.sort_keys {
                    ordered.sort_by(|left, right| left.0.cmp(&right.0));
                }
                self.text.push('{');
                for (index, (key, item)) in ordered.into_iter().enumerate() {
                    self.separate(index, level + 1);
                    self.write_string(key);
                    self.text.push_str(": ");
                    self.write(item, level + 1);
                }
                self.close(level);
                self.text.push('}');
            }
        }
    }

    /// Writes what comes before the member `index` of an array or object
    /// whose members sit at the level `level`.
    fn separate(&mut self, index: usize, level: usize) {
        match self.options.indent {
            Some(indent) => {
                if index > 0 {
                    self.text.push(',');
                }
                self.newline(indent * level);
            }
            None if index > 0 => self.text.push_str(", "),
            None => {}
        }
    }

    /// Writes what comes before the close of an array or object that opens
    /// the level `level`.
    fn close(&mut self, level: usize) {
        if let Some(indent) = self.options.indent {
            self.newline(indent * level);
        }
    }

    fn newline(&mut self, spaces: usize) {
        self.text.push('\n');
        self.text.extend(std::iter::repeat_n(' ', spaces));
    }

    fn write_float(&mut self, double: f64) {
        if double.is_nan() {
            self.text.push_str("NaN");
        } else if double == f64::INFINITY {
            self.text.push_str("Infinity");
        } else if double == f64::NEG_INFINITY {
            self.text.push_str("-Infinity");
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
                '\0'..='\u{1F}' => self.escape(u32::from(c)),
                ' '..='~' => self.text.push(c),
                _ if !self.options.ensure_ascii => self.text.push(c),
                _ => {
                    // A character past the Basic Multilingual Plane is
                    // written as the escapes of its surrogate pair.
                    let mut units = [0; 2];
                    for unit in c.encode_utf16(&mut units) {
                        self.escape(u32::from(*unit));
                    }
                }
            }
        }
        self.text.push('"');
    }

    /// Writes a code unit as `\uXXXX`, in small hex digits.
    fn escape(&mut self, unit: u32) {
        // A write to a `String` cannot fail.
        let _ = write!(self.text, "\\u{unit:04x}");
    }
}
