//! Tokens and escapes in a regular expression.

use std::fmt;

use crate::re::SyntaxError;
use crate::re::pattern::LineColumn;
use crate::repr;
use crate::text;

/// One character, or a backslash and the character after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Token {
    Char(char),
    Escape(char),
}

impl Token {
    pub(super) fn len(self) -> usize {
        match self {
            Self::Char(_) => 1,
            Self::Escape(_) => 2,
        }
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(c) => write!(f, "{c}"),
            Self::Escape(c) => write!(f, "\\{c}"),
        }
    }
}

pub(super) enum NumericEscape {
    Octal(char),
    Group { number: usize, digits: usize },
}

/// Reads one token ahead. A trailing backslash fails the call that reads
/// the preceding token, before the parser can emit hints for it.
#[derive(Clone)]
pub(super) struct Tokenizer<'a> {
    pub(super) text: &'a str,
    pub(super) next: Option<Token>,
    /// Byte offset of the next token, for slicing the source.
    pub(super) start: usize,
    /// Code points before the next token, for Python's diagnostics.
    pub(super) position: usize,
    end: usize,
}

impl<'a> Tokenizer<'a> {
    pub(super) fn new(text: &'a str) -> Result<Self, SyntaxError> {
        let mut source = Self {
            text,
            next: None,
            start: 0,
            position: 0,
            end: 0,
        };
        source.advance()?;
        Ok(source)
    }

    pub(super) fn advance(&mut self) -> Result<(), SyntaxError> {
        self.position += self.next.map_or(0, Token::len);
        self.start = self.end;
        let mut rest = self.text[self.start..].chars();
        self.next = match rest.next() {
            Some('\\') => {
                let Some(escaped) = rest.next() else {
                    return Err(self.error("bad escape (end of pattern)", 0));
                };
                Some(Token::Escape(escaped))
            }
            Some(c) => Some(Token::Char(c)),
            None => None,
        };
        self.end = self.text.len() - rest.as_str().len();
        Ok(())
    }

    pub(super) fn at(&self, c: char) -> bool {
        self.next == Some(Token::Char(c))
    }

    pub(super) fn eat(&mut self, c: char) -> Result<bool, SyntaxError> {
        if !self.at(c) {
            return Ok(false);
        }
        self.advance()?;
        Ok(true)
    }

    pub(super) fn get(&mut self) -> Result<Option<Token>, SyntaxError> {
        let token = self.next;
        self.advance()?;
        Ok(token)
    }

    pub(super) fn get_while(
        &mut self,
        limit: usize,
        accepts: impl Fn(char) -> bool,
    ) -> Result<&'a str, SyntaxError> {
        let start = self.start;
        for _ in 0..limit {
            if !matches!(self.next, Some(Token::Char(c)) if accepts(c)) {
                break;
            }
            self.advance()?;
        }
        Ok(&self.text[start..self.start])
    }

    /// Consumes the terminator but leaves it out of the returned slice.
    pub(super) fn get_until(
        &mut self,
        terminator: char,
        name: &str,
    ) -> Result<&'a str, SyntaxError> {
        let start = self.start;
        let position = self.position;
        while self.next.is_some() && !self.at(terminator) {
            self.advance()?;
        }
        let taken = &self.text[start..self.start];
        let closed = self.eat(terminator)?;
        if taken.is_empty() {
            return Err(self.error(format!("missing {name}"), self.position - position));
        }
        if !closed {
            return Err(self.error(
                format!("missing {terminator}, unterminated name"),
                self.position - position,
            ));
        }
        Ok(taken)
    }

    pub(super) fn group_name(&mut self, terminator: char) -> Result<&'a str, SyntaxError> {
        let name = self.get_until(terminator, "group name")?;
        self.check_group_name(name)?;
        Ok(name)
    }

    pub(super) fn check_group_name(&self, name: &str) -> Result<(), SyntaxError> {
        if text::isidentifier(name) {
            return Ok(());
        }
        Err(self.error(
            format!("bad character in group name {}", repr::py_repr(name)),
            name.chars().count() + 1,
        ))
    }

    /// The escape token supplies the first digit. Outside a class, a leading
    /// zero or three octal digits denote a byte. Otherwise one or two decimal
    /// digits denote a group.
    pub(super) fn numeric_escape(&mut self, first: char) -> Result<NumericEscape, SyntaxError> {
        let rest = &self.text.as_bytes()[self.start..];
        if matches!(
            (first, rest),
            ('0', _) | ('1'..='7', [b'0'..=b'7', b'0'..=b'7', ..])
        ) {
            return self.octal_escape(first).map(NumericEscape::Octal);
        }
        let (number, digits) = self.escape_digits(first, 10, 2)?;
        Ok(NumericEscape::Group {
            number: usize::try_from(number).expect("two decimal digits fit in usize"),
            digits,
        })
    }

    pub(super) fn octal_escape(&mut self, first: char) -> Result<char, SyntaxError> {
        let (value, digits) = self.escape_digits(first, 8, 3)?;
        u8::try_from(value).map(char::from).map_err(|_error| {
            self.error(
                format!("octal escape value \\{value:o} outside of range 0-0o377"),
                1 + digits,
            )
        })
    }

    /// Returns the value and digit count, both including the escaped digit.
    fn escape_digits(
        &mut self,
        first: char,
        radix: u32,
        limit: usize,
    ) -> Result<(u32, usize), SyntaxError> {
        let mut value = first
            .to_digit(radix)
            .expect("the escape starts with a digit");
        let mut digits = 1;
        while digits < limit
            && let Some(Token::Char(c)) = self.next
            && let Some(digit) = c.to_digit(radix)
        {
            self.advance()?;
            value = value * radix + digit;
            digits += 1;
        }
        Ok((value, digits))
    }

    /// Locates an error `offset` code points before the next token.
    pub(super) fn error(&self, message: impl Into<String>, offset: usize) -> SyntaxError {
        let position = self.position.saturating_sub(offset);
        SyntaxError {
            message: message.into(),
            position: Some(position),
            line_column: line_column(self.text, position),
        }
    }
}

/// Inside a character class `\b` means backspace.
pub(super) fn control(escaped: char) -> Option<char> {
    match escaped {
        'a' => Some('\x07'),
        'b' => Some('\x08'),
        'f' => Some('\x0C'),
        'n' => Some('\n'),
        'r' => Some('\r'),
        't' => Some('\t'),
        'v' => Some('\x0B'),
        '\\' => Some('\\'),
        _ => None,
    }
}

/// Python reports a line and column only for multiline input.
pub(super) fn line_column(text: &str, position: usize) -> Option<LineColumn> {
    if !text.contains('\n') {
        return None;
    }
    let mut place = LineColumn { line: 1, column: 1 };
    for c in text.chars().take(position) {
        if c == '\n' {
            place.line += 1;
            place.column = 1;
        } else {
            place.column += 1;
        }
    }
    Some(place)
}
