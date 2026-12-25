//! Capturing groups, references, assertions and inline flag scopes.

use crate::re::CompileError;
use crate::re::Construct;
use crate::re::Flags;
use crate::re::parse::Item;
use crate::re::parse::ItemKind;
use crate::re::parse::Parser;
use crate::re::parse::Sub;
use crate::re::token::GroupRef;
use crate::re::token::Token;
use crate::re::tree::Node;
use crate::re::tree::Width;
use crate::repr;
use crate::unicode;

/// CPython's `MAXCODE` is the largest look-behind width `_sre` accepts.
const MAX_CODE: u32 = u32::MAX;

/// The backtracking parser allows 63 nested groups. Each Python group
/// can need three levels (an optional capturing group with alternatives),
/// plus one outer alternation and two levels for a boundary or `$`.
const NESTING_LIMIT: usize = 20;

/// Keep parsing beyond the compile limit to collect warnings and syntax
/// errors. This separate limit bounds the recursive parser's stack use.
const PARSE_LIMIT: usize = 100;

impl Parser<'_> {
    /// Parses a group after its opening `(`. Comments and global flag
    /// declarations leave the preceding item available for a quantifier.
    pub(super) fn group(
        &mut self,
        scope: &mut Flags,
        first: bool,
    ) -> Result<Option<Item>, CompileError> {
        let start = self.source.position - 1;
        let mut inner = *scope;
        let index = if self.source.eat('?')? {
            let Some(extension) = self.source.get()? else {
                return Err(self.error("unexpected end of pattern", 0));
            };
            match extension {
                Token::Char('P') => match self.source.get()? {
                    Some(Token::Char('<')) => {
                        let name = self.source.group_name('>')?;
                        Some(self.open_group(Some(name))?)
                    }
                    Some(Token::Char('=')) => return self.named_backreference(*scope).map(Some),
                    Some(other) => {
                        return Err(
                            self.error(format!("unknown extension ?P{other}"), other.len() + 2)
                        );
                    }
                    None => return Err(self.error("unexpected end of pattern", 0)),
                },
                Token::Char(':') => None,
                Token::Char('#') => {
                    while !self.source.eat(')')? {
                        if self.source.get()?.is_none() {
                            return Err(self.error(
                                "missing ), unterminated comment",
                                self.source.position - start,
                            ));
                        }
                    }
                    return Ok(None);
                }
                Token::Char(look @ ('=' | '!' | '<')) => {
                    return self.look(look, *scope, start).map(Some);
                }
                Token::Char('(') => return self.conditional(*scope, start).map(Some),
                Token::Char('>') => {
                    self.refuse(Construct::AtomicGroup);
                    None
                }
                Token::Char(letter @ ('i' | 'L' | 'm' | 's' | 'x' | 'a' | 'u' | '-')) => {
                    match self.inline_flags(letter, *scope)? {
                        InlineFlags::Global => {
                            if scope.ignore_case
                                && let Some(ends) = &mut self.redundant
                                && self.source.text[..self.source.start].ends_with("(?i)")
                            {
                                ends.push(self.source.start);
                                return Ok(None);
                            }
                            if !first {
                                return Err(self.error(
                                    "global flags not at the start of the expression",
                                    self.source.position - start,
                                ));
                            }
                            *scope = self.flags;
                            return Ok(None);
                        }
                        InlineFlags::Scoped(flags) => {
                            inner = flags;
                            None
                        }
                    }
                }
                other => {
                    return Err(self.error(format!("unknown extension ?{other}"), other.len() + 1));
                }
            }
        } else {
            Some(self.open_group(None)?)
        };
        let sub = self.nested(inner)?;
        self.close_group(start)?;
        let node = match index {
            Some(index) => {
                self.widths[index] = Some(sub.width);
                Node::Group(Box::new(sub.node))
            }
            None => sub.node,
        };
        Ok(Some(Item {
            node,
            width: sub.width,
            kind: ItemKind::Other,
        }))
    }

    fn close_group(&mut self, start: usize) -> Result<(), CompileError> {
        if !self.source.eat(')')? {
            return Err(self.error(
                "missing ), unterminated subpattern",
                self.source.position - start,
            ));
        }
        Ok(())
    }

    fn nested(&mut self, scope: Flags) -> Result<Sub, CompileError> {
        self.descend()?;
        let sub = self.alternation(scope);
        self.depth -= 1;
        sub
    }

    fn descend(&mut self) -> Result<(), CompileError> {
        // Remember the first unsupported construct in source order, but
        // keep parsing for syntax errors and warnings up to the stack limit.
        if self.depth == NESTING_LIMIT {
            self.refuse(Construct::Nesting);
        }
        if self.depth == PARSE_LIMIT {
            return Err(CompileError::Unsupported {
                construct: self.unsupported.unwrap_or(Construct::Nesting),
            });
        }
        self.depth += 1;
        Ok(())
    }

    /// Reserves a group number before parsing any nested captures.
    fn open_group(&mut self, name: Option<&str>) -> Result<usize, CompileError> {
        let index = self.widths.len();
        self.widths.push(None);
        if let Some(name) = name {
            if let Some(other) = self.names.get(name) {
                return Err(self.error(
                    format!(
                        "redefinition of group name {} as group {index}; was group {other}",
                        repr::py_repr(name),
                    ),
                    name.chars().count() + 1,
                ));
            }
            self.names.insert(name.to_owned(), index);
        }
        Ok(index)
    }

    fn named_backreference(&mut self, scope: Flags) -> Result<Item, CompileError> {
        let position = self.source.position;
        let name = self.source.group_name(')')?;
        let offset = self.source.position - position;
        let group = self.group_number(name, offset)?;
        self.backreference(group, offset, scope)
    }

    fn group_number(&self, name: &str, offset: usize) -> Result<usize, CompileError> {
        self.names.get(name).copied().ok_or_else(|| {
            self.error(
                format!("unknown group name {}", repr::py_repr(name)),
                offset,
            )
        })
    }

    pub(super) fn backreference(
        &mut self,
        group: usize,
        offset: usize,
        scope: Flags,
    ) -> Result<Item, CompileError> {
        let Some(width) = self.widths[group] else {
            return Err(self.error("cannot refer to an open group", offset));
        };
        self.check_look_behind_group(group)?;
        if scope.ignore_case {
            self.refuse(Construct::IgnoreCaseBackreference);
        }
        self.uses.backreference = true;
        Ok(Item {
            node: Node::Backreference(group),
            width,
            kind: ItemKind::Other,
        })
    }

    /// Python's `checklookbehindgroup`: inside a look-behind, a reference
    /// names only a group that closed before the look-behind opened.
    fn check_look_behind_group(&self, group: usize) -> Result<(), CompileError> {
        let Some(groups) = self.look_behind_groups else {
            return Ok(());
        };
        if self.widths.get(group).copied().flatten().is_none() {
            return Err(self.error("cannot refer to an open group", 0));
        }
        if group >= groups {
            return Err(self.error(
                "cannot refer to group defined in the same lookbehind subpattern",
                0,
            ));
        }
        Ok(())
    }

    fn look(&mut self, look: char, scope: Flags, start: usize) -> Result<Item, CompileError> {
        let behind = look == '<';
        let outer_groups = self.look_behind_groups;
        let kind = if behind {
            let Some(direction) = self.source.get()? else {
                return Err(self.error("unexpected end of pattern", 0));
            };
            let Token::Char(direction @ ('=' | '!')) = direction else {
                return Err(self.error(
                    format!("unknown extension ?<{direction}"),
                    direction.len() + 2,
                ));
            };
            self.look_behind_groups.get_or_insert(self.widths.len());
            direction
        } else {
            look
        };
        let recorded = self.compiler_error.is_some();
        let sub = self.nested(scope)?;
        self.look_behind_groups = outer_groups;
        self.close_group(start)?;
        let negated = kind == '!';
        let empty = matches!(&sub.node, Node::Concat(nodes) if nodes.is_empty());
        if negated && empty {
            return Ok(Item {
                node: Node::Failure,
                width: Width::ZERO,
                kind: ItemKind::Other,
            });
        }
        // Python checks the outer width before nested look-behinds.
        // Its error overrides one from inside, but never an earlier sibling.
        if behind && !recorded {
            if sub.width.lo > u128::from(MAX_CODE) {
                self.compiler_error = Some("looks too much behind");
            } else if sub.width.lo != sub.width.hi {
                self.compiler_error = Some("look-behind requires fixed-width pattern");
            }
        }
        self.uses.lookaround = true;
        Ok(Item {
            node: Node::Look {
                behind,
                negated,
                node: Box::new(sub.node),
            },
            width: Width::ZERO,
            kind: ItemKind::Other,
        })
    }

    /// Conditionals are unsupported, but both branches still contribute
    /// syntax errors, warnings and captures.
    fn conditional(&mut self, scope: Flags, start: usize) -> Result<Item, CompileError> {
        self.refuse(Construct::ConditionalGroup);
        let (reference, offset) = self.source.group_reference(')')?;
        let group = match reference {
            GroupRef::Number(0) => return Err(self.error("bad group number", offset)),
            GroupRef::Number(number) => {
                self.conditions
                    .push((number, self.source.position - offset));
                number
            }
            GroupRef::Name(name) => self.group_number(name, offset)?,
        };
        self.check_look_behind_group(group)?;
        self.descend()?;
        let yes = self.sequence(scope, false)?;
        let no = if self.source.eat('|')? {
            let no = self.sequence(scope, false)?;
            if self.source.at('|') {
                return Err(self.error("conditional backref with more than two branches", 0));
            }
            Some(no)
        } else {
            None
        };
        self.depth -= 1;
        self.close_group(start)?;
        let width = yes
            .width
            .either(no.as_ref().map_or(Width::ZERO, |no| no.width));
        let mut nodes = vec![yes.node];
        nodes.extend(no.map(|no| no.node));
        Ok(Item {
            node: Node::Branch(nodes),
            width,
            kind: ItemKind::Other,
        })
    }

    /// Python's `_parse_flags`: the letters of an inline group of flags,
    /// the first already taken.
    fn inline_flags(&mut self, first: char, scope: Flags) -> Result<InlineFlags, CompileError> {
        let mut on = Flags::default();
        let mut off = Flags::default();
        let mut ascii = false;
        let mut unicode = false;
        let mut letter = first;
        if letter != '-' {
            loop {
                if letter == 'L' {
                    return Err(self.error(
                        "bad inline flags: cannot use 'L' flag with a str pattern",
                        0,
                    ));
                }
                match letter {
                    'a' => ascii = true,
                    'u' => unicode = true,
                    flag => on.set(flag),
                }
                if ascii && unicode {
                    return Err(self.error(
                        "bad inline flags: flags 'a', 'u' and 'L' are incompatible",
                        0,
                    ));
                }
                let Some(next) = self.source.get()? else {
                    return Err(self.error("missing -, : or )", 0));
                };
                match next {
                    Token::Char(end @ (')' | '-' | ':')) => {
                        letter = end;
                        break;
                    }
                    Token::Char(flag @ ('i' | 'L' | 'm' | 's' | 'x' | 'a' | 'u')) => letter = flag,
                    other => return Err(self.error(flag_error(other, "-, : or )"), other.len())),
                }
            }
        }
        if letter == ')' {
            self.flags = self.flags.with_flags(on, off);
            self.unicode |= unicode;
            self.ascii |= ascii;
            if ascii {
                self.refuse(Construct::AsciiFlag);
            }
            return Ok(InlineFlags::Global);
        }
        if letter == '-' {
            let mut expected = "flag";
            loop {
                let Some(next) = self.source.get()? else {
                    return Err(self.error(format!("missing {expected}"), 0));
                };
                match next {
                    Token::Char(':') if off != Flags::default() => break,
                    Token::Char('a' | 'u' | 'L') => {
                        return Err(self.error(
                            "bad inline flags: cannot turn off flags 'a', 'u' and 'L'",
                            0,
                        ));
                    }
                    Token::Char(flag @ ('i' | 'm' | 's' | 'x')) => {
                        off.set(flag);
                    }
                    other => {
                        return Err(self.error(flag_error(other, expected), other.len()));
                    }
                }
                expected = ":";
            }
        }
        if on.overlaps(off) {
            return Err(self.error("bad inline flags: flag turned on and off", 1));
        }
        if ascii {
            self.refuse(Construct::AsciiFlag);
        }
        Ok(InlineFlags::Scoped(scope.with_flags(on, off)))
    }
}

impl Flags {
    fn set(&mut self, letter: char) {
        match letter {
            'i' => self.ignore_case = true,
            'm' => self.multiline = true,
            's' => self.dot_all = true,
            'x' => self.verbose = true,
            _ => unreachable!("the parser checks the supported flag letters"),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        (self.ignore_case && other.ignore_case)
            || (self.multiline && other.multiline)
            || (self.dot_all && other.dot_all)
            || (self.verbose && other.verbose)
    }

    fn with_flags(self, on: Self, off: Self) -> Self {
        Self {
            ignore_case: (self.ignore_case || on.ignore_case) && !off.ignore_case,
            multiline: (self.multiline || on.multiline) && !off.multiline,
            dot_all: (self.dot_all || on.dot_all) && !off.dot_all,
            verbose: (self.verbose || on.verbose) && !off.verbose,
        }
    }
}

enum InlineFlags {
    Global,
    Scoped(Flags),
}

/// Python distinguishes unknown letters from missing punctuation.
fn flag_error(token: Token, expected: &str) -> String {
    match token {
        Token::Char(c) if unicode::ALPHA.contains(c) => String::from("unknown flag"),
        _ => format!("missing {expected}"),
    }
}
