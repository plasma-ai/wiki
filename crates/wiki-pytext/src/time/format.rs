//! A timestamp format: the directives v1 takes, with literal text around
//! them.

use std::mem;
use std::sync::Arc;
use std::sync::OnceLock;

use crate::re::CompileError;
use crate::re::Flags;
use crate::re::Pattern;
use crate::repr;
use crate::unicode::WHITESPACE;

/// A timestamp format, as `datetime.strftime` and `datetime.strptime` take
/// one: literal text and the directives `%Y`, `%m`, `%d`, `%H`, `%M`, `%S`,
/// `%z`, `%:z` and `%%`.
#[derive(Debug)]
pub struct Format {
    items: Vec<Item>,
    /// The pattern `_strptime` reads a text of the format by, compiled when a
    /// text is first read, or why the gateway does not compile it.
    compiled: OnceLock<Result<Pattern, Arc<CompileError>>>,
}

impl Format {
    /// Reads the format `text`.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidFormatError::Unsupported`] for a `%` that opens none
    /// of the nine directives, a `%` that ends the text among them.
    pub fn new(text: &str) -> Result<Self, InvalidFormatError> {
        let mut items = Vec::new();
        let mut literal = String::new();
        let mut chars = text.chars();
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
                Some(':') if chars.clone().next() == Some('z') => {
                    chars.next();
                    Directive::ColonOffset
                }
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

    /// Returns the pattern `_strptime` reads a text of the format by, as
    /// CPython 3.14's `TimeRE.pattern` builds it: in the literal text, each
    /// character `re` takes for syntax is escaped, each run of white space
    /// reads as a run of white space, and an apostrophe reads as itself or as
    /// U+02BC; each directive is the group `TimeRE` holds for it, and `%:z`,
    /// which `TimeRE` does not hold, is the group of `%z`.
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

    /// Returns the parts of the format, in order.
    pub(crate) fn items(&self) -> &[Item] {
        &self.items
    }

    /// Returns the first directive whose group the format names a second
    /// time, which `re` rejects in its pattern as a group named twice; `%%`
    /// holds no group, so it may repeat, and `%z` and `%:z` share one.
    pub(crate) fn repeated(&self) -> Option<Directive> {
        let mut seen = Vec::new();
        self.items.iter().find_map(|item| match item {
            Item::Directive(Directive::Percent) | Item::Literal(_) => None,
            Item::Directive(directive) if seen.contains(&directive.group()) => Some(*directive),
            Item::Directive(directive) => {
                seen.push(directive.group());
                None
            }
        })
    }

    /// Returns the pattern a text of the format is read by, compiled under
    /// `re.IGNORECASE` as `_strptime` compiles it.
    ///
    /// The pattern holds the format's literal text escaped and the fixed
    /// group of each directive, so `re` compiles it where the format names no
    /// directive twice, which the caller checks first ([`Format::repeated`]).
    /// The gateway spells each run of white space and each letter out from
    /// the character tables, so a format of some hundred thousand characters
    /// is past its size limit, which Python's engine does not have.
    ///
    /// # Errors
    ///
    /// Returns the [`CompileError`] of a pattern the gateway does not
    /// compile.
    pub(crate) fn compiled(&self) -> Result<&Pattern, Arc<CompileError>> {
        let flags = Flags {
            ignore_case: true,
            ..Flags::default()
        };
        self.compiled
            .get_or_init(|| Pattern::new(&self.pattern(), flags).map_err(Arc::new))
            .as_ref()
            .map_err(Arc::clone)
    }
}

/// A part of a format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    /// A directive.
    Directive(Directive),
    /// Literal text, which holds no `%`.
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
    /// `%z`, the offset from UTC, as `+HHMM` with seconds and microseconds
    /// where it holds them.
    Offset,
    /// `%:z`, the offset from UTC, as `+HH:MM` with seconds and microseconds
    /// where it holds them, as Python 3.12's `strftime` writes it. It reads
    /// as `%z` reads, with or without the colons, since `_strptime` does not
    /// take it.
    ColonOffset,
    /// `%%`, a percent sign.
    Percent,
}

impl Directive {
    /// Returns the group of the pattern `_strptime` reads the directive by,
    /// CPython 3.14's text byte for byte.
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

/// The reason a text is not a timestamp format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidFormatError {
    /// A `%` opens none of the nine directives.
    #[error("unsupported directive {}", repr::py_repr(.directive))]
    Unsupported {
        /// The `%` and the character after it, or the `%` alone where it
        /// ends the text.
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
