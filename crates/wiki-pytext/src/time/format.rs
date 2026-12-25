//! Timestamp directives and the patterns used to read them.

use std::mem;
use std::sync::Arc;
use std::sync::OnceLock;

use crate::re::Flags;
use crate::re::Pattern;
use crate::repr;
use crate::time::StrptimeError;
use crate::unicode::WHITESPACE;

/// A timestamp format made up of literal text and the directives `%Y`,
/// `%m`, `%d`, `%H`, `%M`, `%S`, `%z`, `%:z` and `%%`.
#[derive(Debug)]
pub struct Format {
    items: Vec<Item>,
    /// Formatting alone never needs to compile the pattern.
    compiled: OnceLock<Result<Pattern, StrptimeError>>,
}

impl Format {
    /// Parses the directives and literal text of a timestamp format.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidFormatError::Unsupported`] for the first unknown
    /// directive or a trailing `%`.
    pub fn new(text: &str) -> Result<Self, InvalidFormatError> {
        let mut items = Vec::new();
        let mut literal = String::new();
        let mut chars = text.chars().peekable();
        while let Some(char) = chars.next() {
            if char != '%' {
                literal.push(char);
                continue;
            }
            let next = chars.next();
            let directive = match next {
                Some('Y') => Directive::Year,
                Some('m') => Directive::Month,
                Some('d') => Directive::Day,
                Some('H') => Directive::Hour,
                Some('M') => Directive::Minute,
                Some('S') => Directive::Second,
                Some('z') => Directive::Offset,
                Some(':') if chars.next_if_eq(&'z').is_some() => Directive::ColonOffset,
                Some('%') => Directive::Percent,
                _ => {
                    return Err(InvalidFormatError::Unsupported {
                        directive: next.map_or_else(|| "%".to_owned(), |next| format!("%{next}")),
                    });
                }
            };
            if !literal.is_empty() {
                items.push(Item::Literal(mem::take(&mut literal)));
            }
            items.push(Item::Directive(directive));
        }
        if !literal.is_empty() {
            items.push(Item::Literal(literal));
        }
        Ok(Self {
            items,
            compiled: OnceLock::new(),
        })
    }

    /// Returns the regular expression for reading a stamp in this format.
    ///
    /// As in CPython 3.14's `TimeRE.pattern`, literal whitespace matches
    /// runs of whitespace and an apostrophe also matches U+02BC. Other
    /// regex syntax is escaped. The two offset directives share one group.
    pub fn pattern(&self) -> String {
        let mut pattern = String::new();
        for item in &self.items {
            match item {
                Item::Literal(text) => push_literal(&mut pattern, text),
                Item::Directive(directive) => pattern.push_str(directive.group()),
            }
        }
        pattern
    }

    pub(super) fn items(&self) -> &[Item] {
        &self.items
    }

    pub(super) fn compiled(&self) -> Result<&Pattern, StrptimeError> {
        self.compiled
            .get_or_init(|| self.compile())
            .as_ref()
            .map_err(Clone::clone)
    }

    fn compile(&self) -> Result<Pattern, StrptimeError> {
        // A group can only be named once. %% has no capture and the two
        // offset directives name the same group.
        let mut seen = Vec::new();
        for item in &self.items {
            let Item::Directive(directive) = item else {
                continue;
            };
            if *directive == Directive::Percent {
                continue;
            }
            let group = directive.group();
            if seen.contains(&group) {
                return Err(StrptimeError::Repeated(*directive));
            }
            seen.push(group);
        }
        let flags = Flags {
            ignore_case: true,
            ..Flags::default()
        };
        Pattern::new(&self.pattern(), flags)
            .map_err(|error| StrptimeError::Uncompiled(Arc::new(error)))
    }
}

#[derive(Debug)]
pub(super) enum Item {
    Directive(Directive),
    Literal(String),
}

/// A directive of a timestamp format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Directive {
    /// `%Y`, the year with its century, of four digits.
    Year,
    /// `%m`, the month, of two digits.
    Month,
    /// `%d`, the day of the month, of two digits.
    Day,
    /// `%H`, the hour of a 24-hour clock, of two digits.
    Hour,
    /// `%M`, the minute, of two digits.
    Minute,
    /// `%S`, the second, of two digits.
    Second,
    /// `%z` writes an offset like `+HHMM`, adding seconds and microseconds
    /// when necessary.
    Offset,
    /// `%:z` writes a colon between the offset fields. Python's
    /// `_strptime` lacks this directive, so it reads the same forms as `%z`.
    ColonOffset,
    /// `%%`, a percent sign.
    Percent,
}

impl Directive {
    /// Returns the capture pattern from CPython 3.14's `_strptime.TimeRE`.
    fn group(self) -> &'static str {
        match self {
            Self::Year => r"(?P<Y>\d\d\d\d)",
            Self::Month => r"(?P<m>1[0-2]|0[1-9]|[1-9])",
            Self::Day => r"(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])",
            Self::Hour => r"(?P<H>2[0-3]|[0-1]\d|\d| \d)",
            Self::Minute => r"(?P<M>[0-5]\d|\d)",
            Self::Second => r"(?P<S>6[0-1]|[0-5]\d|\d)",
            Self::Offset | Self::ColonOffset => {
                r"(?P<z>[+-]\d\d:?[0-5]\d(:?[0-5]\d(\.\d{1,6})?)?|(?-i:Z))"
            }
            Self::Percent => "%",
        }
    }
}

/// A failure to parse a timestamp format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidFormatError {
    /// A percent sign starts an unsupported directive.
    #[error("unsupported directive {}", repr::py_repr(.directive))]
    Unsupported {
        /// The percent sign and the next character, if present.
        directive: String,
    },
}

/// Writes the literal text `text` into `pattern` as `TimeRE.pattern` does.
fn push_literal(pattern: &mut String, text: &str) {
    let mut blank = false;
    for char in text.chars() {
        if WHITESPACE.contains(char) {
            if !blank {
                pattern.push_str(r"\s+");
            }
            blank = true;
            continue;
        }
        blank = false;
        match char {
            '\\' | '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '{' | '}' | '[' | ']' | '|' => {
                pattern.push('\\');
                pattern.push(char);
            }
            '\'' => pattern.push_str("['\u{2bc}]"),
            _ => pattern.push(char),
        }
    }
}
