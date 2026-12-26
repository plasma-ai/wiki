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
    text: String,
    items: Vec<Item>,
    /// Formatting alone never needs to compile the pattern.
    compiled: OnceLock<Result<Pattern, StrptimeError>>,
}

impl Format {
    /// Parses the directives and literal text of a timestamp format.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidFormatError`] for unknown directives, repeated fields
    /// and digits that could be mistaken for part of a UTC offset.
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
                Some('%') => {
                    literal.push('%');
                    continue;
                }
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
        validate(&items)?;
        Ok(Self {
            text: text.to_owned(),
            items,
            compiled: OnceLock::new(),
        })
    }

    /// Returns the format text as written, including escaped percent signs.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// A yearless stamp can be displayed and checked but cannot date a revision.
    pub fn has_year(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item, Item::Directive(Directive::Year)))
    }

    /// A stamp with an explicit offset needs no zone file to locate it in UTC.
    pub fn has_offset(&self) -> bool {
        self.items.iter().any(|item| {
            matches!(
                item,
                Item::Directive(Directive::Offset | Directive::ColonOffset)
            )
        })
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
        let mut pattern = String::new();
        for item in &self.items {
            match item {
                Item::Literal(text) => push_literal(&mut pattern, text),
                Item::Directive(directive) => pattern.push_str(directive.group()),
            }
        }
        let flags = Flags {
            ignore_case: true,
            ..Flags::default()
        };
        Pattern::new(&pattern, flags).map_err(|error| StrptimeError::Uncompiled(Arc::new(error)))
    }
}

#[derive(Debug)]
pub(super) enum Item {
    Directive(Directive),
    Literal(String),
}

/// A directive of a timestamp format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Directive {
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
    /// `%:z` writes a colon between the offset fields. Both spellings
    /// accept an offset with or without colons.
    ColonOffset,
}

impl Directive {
    /// Reads the field written by this directive, accepting unpadded input.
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
        }
    }
}

fn validate(items: &[Item]) -> Result<(), InvalidFormatError> {
    let mut fields = Vec::new();
    for item in items {
        let field = match item {
            Item::Literal(_) => continue,
            Item::Directive(Directive::Year) => "year",
            Item::Directive(Directive::Month) => "month",
            Item::Directive(Directive::Day) => "day",
            Item::Directive(Directive::Hour) => "hour",
            Item::Directive(Directive::Minute) => "minute",
            Item::Directive(Directive::Second) => "second",
            Item::Directive(Directive::Offset | Directive::ColonOffset) => "UTC offset",
        };
        if fields.contains(&field) {
            return Err(InvalidFormatError::Repeated(field));
        }
        fields.push(field);
    }

    // Offset seconds are optional. An adjacent digit can silently change
    // the offset when reading a stamp back.
    for pair in items.windows(2) {
        if let [
            Item::Directive(Directive::Offset | Directive::ColonOffset),
            next,
        ] = pair
        {
            let digit = match next {
                Item::Literal(text) => text.starts_with(|c: char| c.is_ascii_digit()),
                Item::Directive(_) => true,
            };
            if digit {
                return Err(InvalidFormatError::OffsetDigit);
            }
        }
    }
    Ok(())
}

/// A failure to parse a timestamp format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidFormatError {
    /// A percent sign starts an unsupported directive.
    #[error("unsupported directive {} (expected %Y, %m, %d, %H, %M, %S, %z, %:z or %%)", repr::py_repr(.directive))]
    Unsupported {
        /// The percent sign and the next character, if present.
        directive: String,
    },
    /// Two directives represent the same field.
    #[error("the {0} field appears twice")]
    Repeated(&'static str),
    /// The next character could be interpreted as part of the offset.
    #[error("put a separator between the UTC offset and a following digit")]
    OffsetDigit,
}

/// Permit runs of whitespace and either apostrophe in the literal
/// portions of a stamp. Escape other characters with a regex meaning.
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
