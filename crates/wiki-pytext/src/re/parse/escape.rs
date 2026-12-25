//! Escapes and character classes, including the warnings emitted before an error.

use crate::re::CompileError;
use crate::re::Construct;
use crate::re::Flags;
use crate::re::ParseWarningKind;
use crate::re::parse::Item;
use crate::re::parse::Parser;
use crate::re::token;
use crate::re::token::NumericEscape;
use crate::re::token::Token;
use crate::re::token::Tokenizer;
use crate::re::tree::At;
use crate::re::tree::Category;
use crate::re::tree::Class;
use crate::re::tree::Member;
use crate::re::tree::Node;

impl Parser<'_> {
    /// Python's `_escape`: an escape outside a class.
    pub(super) fn escape(&mut self, escaped: char, scope: Flags) -> Result<Item, CompileError> {
        match escaped {
            'A' => Ok(Item::at(At::StartOfText)),
            'z' | 'Z' => Ok(Item::at(At::EndOfText)),
            'b' | 'B' => {
                self.uses.boundaries += 1;
                Ok(Item::at(if escaped == 'b' {
                    At::Boundary
                } else {
                    At::NotBoundary
                }))
            }
            '0'..='9' => match self.source.numeric_escape(escaped)? {
                NumericEscape::Octal(c) => Ok(Item::literal(u32::from(c), scope)),
                NumericEscape::Group { number, digits } => {
                    if number >= self.widths.len() {
                        return Err(self.error(format!("invalid group reference {number}"), digits));
                    }
                    self.backreference(number, digits + 1, scope)
                }
            },
            _ => match self.class_escape(escaped)? {
                Member::Literal(code) => Ok(Item::literal(code, scope)),
                member => {
                    let class = Class {
                        negated: false,
                        members: vec![member],
                        ignore_case: scope.ignore_case,
                    };
                    Ok(Item::single(Node::Class(class)))
                }
            },
        }
    }

    /// Reads the escapes that name a code point by its number or its name,
    /// in a class or outside one: `\x`, `\u`, `\U` and `\N`.
    fn code_escape(&mut self, escaped: char) -> Result<Option<u32>, CompileError> {
        let digits = match escaped {
            'x' => 2,
            'u' => 4,
            'U' => 8,
            'N' => {
                if !self.source.eat('{')? {
                    return Err(self.error("missing {", 0));
                }
                self.source.get_until('}', "character name")?;
                self.named_character = true;
                self.refuse(Construct::NamedCharacter);
                return Ok(Some(0));
            }
            _ => return Ok(None),
        };
        let taken = self.source.get_while(digits, |c| c.is_ascii_hexdigit())?;
        if taken.len() != digits {
            return Err(self.error(
                format!("incomplete escape \\{escaped}{taken}"),
                2 + taken.len(),
            ));
        }
        let code = u32::from_str_radix(taken, 16).expect("eight hex digits should fit");
        if code > u32::from(char::MAX) {
            return Err(self.error(format!("bad escape \\{escaped}{taken}"), 2 + taken.len()));
        }
        Ok(Some(code))
    }

    /// Parses class escapes and the escapes shared with ordinary patterns.
    fn class_escape(&mut self, escaped: char) -> Result<Member, CompileError> {
        if let Some(c) = token::control(escaped) {
            return Ok(Member::Literal(u32::from(c)));
        }
        if let Some(category) = category(escaped) {
            return Ok(Member::Category(category));
        }
        if let Some(code) = self.code_escape(escaped)? {
            return Ok(Member::Literal(code));
        }
        match escaped {
            '0'..='7' => {
                let c = self.source.octal_escape(escaped)?;
                Ok(Member::Literal(u32::from(c)))
            }
            _ if escaped.is_ascii_alphanumeric() => {
                Err(self.error(format!("bad escape \\{escaped}"), 2))
            }
            _ => Ok(Member::Literal(u32::from(escaped))),
        }
    }

    /// Reads a character class, the `[` already taken.
    pub(super) fn class(&mut self, scope: Flags) -> Result<Item, CompileError> {
        let start = self.source.position - 1;
        let mut members: Vec<Member> = Vec::new();
        if self.source.at('[') {
            self.warn(ParseWarningKind::NestedSet, self.source.position);
        }
        let negated = self.source.eat('^')?;
        let unterminated = |source: &Tokenizer<'_>| {
            CompileError::from(source.error("unterminated character set", source.position - start))
        };
        loop {
            let Some(this) = self.source.get()? else {
                return Err(unterminated(&self.source));
            };
            let first = match this {
                Token::Char(']') if !members.is_empty() => break,
                Token::Escape(escaped) => self.class_escape(escaped)?,
                Token::Char(c) => {
                    if !members.is_empty()
                        && self.source.at(c)
                        && let Some(kind) = set_operation(c)
                    {
                        self.warn(kind, self.source.position - 1);
                    }
                    Member::Literal(u32::from(c))
                }
            };
            if !self.source.eat('-')? {
                members.push(first);
                continue;
            }
            let Some(that) = self.source.get()? else {
                return Err(unterminated(&self.source));
            };
            let second = match that {
                Token::Char(']') => {
                    members.push(first);
                    members.push(Member::Literal(u32::from('-')));
                    break;
                }
                Token::Escape(escaped) => self.class_escape(escaped)?,
                Token::Char(c) => {
                    if c == '-' {
                        self.warn(ParseWarningKind::SetDifference, self.source.position - 2);
                    }
                    Member::Literal(u32::from(c))
                }
            };
            match (first, second) {
                // A named character has no known value here. Keep a
                // placeholder range so a following `]` closes the class,
                // without diagnosing a potentially valid range.
                (Member::Literal(lo), Member::Literal(hi))
                    if this == Token::Escape('N') || that == Token::Escape('N') =>
                {
                    members.push(Member::Range(lo.min(hi), lo.max(hi)));
                }
                (Member::Literal(lo), Member::Literal(hi)) if lo <= hi => {
                    members.push(Member::Range(lo, hi));
                }
                _ => {
                    return Err(self.error(
                        format!("bad character range {this}-{that}"),
                        this.len() + 1 + that.len(),
                    ));
                }
            }
        }
        // Only the warnings depend on member order. A class that names
        // one literal several times still follows the literal case rules.
        members.sort_unstable();
        members.dedup();
        let node = match members[..] {
            [Member::Literal(code)] => Node::Literal {
                code,
                negated,
                ignore_case: scope.ignore_case,
            },
            _ => Node::Class(Class {
                negated,
                members,
                ignore_case: scope.ignore_case,
            }),
        };
        Ok(Item::single(node))
    }
}

/// Returns the class an escape letter names.
fn category(escaped: char) -> Option<Category> {
    match escaped {
        'd' => Some(Category::Digit),
        'D' => Some(Category::NotDigit),
        's' => Some(Category::Space),
        'S' => Some(Category::NotSpace),
        'w' => Some(Category::Word),
        'W' => Some(Category::NotWord),
        _ => None,
    }
}

/// Returns the warning for a doubled `c` inside a class.
fn set_operation(c: char) -> Option<ParseWarningKind> {
    match c {
        '-' => Some(ParseWarningKind::SetDifference),
        '&' => Some(ParseWarningKind::SetIntersection),
        '~' => Some(ParseWarningKind::SetSymmetricDifference),
        '|' => Some(ParseWarningKind::SetUnion),
        _ => None,
    }
}
