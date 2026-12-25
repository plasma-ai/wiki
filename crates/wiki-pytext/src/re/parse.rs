//! Python `str` patterns, following CPython 3.14's `re._parser`.
//!
//! Parse unsupported constructs too. A later syntax error takes priority,
//! and the caller needs all warnings up to the first parse error.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use crate::re::CompileError;
use crate::re::Construct;
use crate::re::Flags;
use crate::re::token;
use crate::re::token::Token;
use crate::re::token::Tokenizer;
use crate::re::tree;
use crate::re::tree::At;
use crate::re::tree::Node;
use crate::re::tree::Tree;
use crate::re::tree::Uses;
use crate::re::tree::Width;

mod escape;
mod group;

/// Python's `MAXREPEAT`, which no stated count may reach.
const MAX_REPEAT: u32 = u32::MAX;

/// A warning of Python's parser about a character class, which `re.compile`
/// raises as a `FutureWarning`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseWarning {
    /// What the parser warns about.
    pub kind: ParseWarningKind,
    /// Where in the pattern, as a count of code points.
    pub position: usize,
}

/// What a [`ParseWarning`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseWarningKind {
    /// A `[` straight after the `[` that opens a class.
    NestedSet,
    /// A doubled `-` inside a class.
    SetDifference,
    /// A doubled `&` inside a class.
    SetIntersection,
    /// A doubled `~` inside a class.
    SetSymmetricDifference,
    /// A doubled `|` inside a class.
    SetUnion,
}

impl fmt::Display for ParseWarning {
    /// Writes the message of Python's warning.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            ParseWarningKind::NestedSet => "nested set",
            ParseWarningKind::SetDifference => "set difference",
            ParseWarningKind::SetIntersection => "set intersection",
            ParseWarningKind::SetSymmetricDifference => "set symmetric difference",
            ParseWarningKind::SetUnion => "set union",
        };
        write!(f, "Possible {what} at position {}", self.position)
    }
}

/// Warnings survive a parse error.
#[derive(Debug)]
pub(super) struct Parsed {
    pub(super) tree: Result<Tree, CompileError>,
    pub(super) warnings: Vec<ParseWarning>,
}

/// Replaces standalone `(?i)` flags with empty comments under ignore-case.
/// The replacement preserves token boundaries and character offsets so a
/// diagnostic still points to the right place in the original pattern.
/// Only the parser knows which occurrences are flags in the current scope.
#[must_use]
pub fn normalize_inline_ignore_case(text: &str) -> Cow<'_, str> {
    let mut ends = Vec::new();
    let flags = Flags {
        ignore_case: true,
        ..Flags::default()
    };
    parse_pattern(text, flags, Some(&mut ends));
    if ends.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for end in ends {
        out.push_str(&text[start..end - "(?i)".len()]);
        // A comment keeps tokens apart in a{2(?i)} but, like the flag,
        // leaves the preceding item for a quantifier in a(?i){2}.
        out.push_str("(?#)");
        start = end;
    }
    out.push_str(&text[start..]);
    Cow::Owned(out)
}

pub(super) fn parse(text: &str, flags: Flags) -> Parsed {
    parse_pattern(text, flags, None)
}

fn parse_pattern(text: &str, flags: Flags, redundant: Option<&mut Vec<usize>>) -> Parsed {
    let source = match Tokenizer::new(text) {
        Ok(source) => source,
        Err(error) => {
            return Parsed {
                tree: Err(error.into()),
                warnings: Vec::new(),
            };
        }
    };
    let mut parser = Parser {
        source,
        redundant,
        flags,
        ascii: false,
        unicode: false,
        widths: vec![None],
        names: HashMap::new(),
        look_behind_groups: None,
        conditions: Vec::new(),
        depth: 0,
        uses: Uses::default(),
        warnings: Vec::new(),
        unsupported: None,
        compiler_error: None,
        named_character: false,
    };
    let tree = match parser.pattern() {
        Err(CompileError::Invalid { .. } | CompileError::Digits(_)) if parser.named_character => {
            Err(CompileError::Unsupported {
                construct: Construct::NamedCharacter,
            })
        }
        tree => tree,
    };
    Parsed {
        tree,
        warnings: parser.warnings,
    }
}

/// Whether a quantifier can follow this item depends on its syntax.
/// For example, a group around a repeat can itself be repeated.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    /// An anchor or a boundary, which nothing repeats.
    At,
    /// A repeat, which nothing repeats again.
    Repeat,
    Other,
}

struct Item {
    node: Node,
    width: Width,
    kind: ItemKind,
}

impl Item {
    fn single(node: Node) -> Self {
        Self {
            node,
            width: Width::ONE,
            kind: ItemKind::Other,
        }
    }

    fn literal(code: u32, scope: Flags) -> Self {
        Self::single(Node::Literal {
            code,
            negated: false,
            ignore_case: scope.ignore_case,
        })
    }

    fn at(place: At) -> Self {
        Self {
            node: Node::At(place),
            width: Width::ZERO,
            kind: ItemKind::At,
        }
    }
}

/// A parsed subpattern with its width.
struct Sub {
    node: Node,
    width: Width,
}

struct Parser<'a> {
    source: Tokenizer<'a>,
    /// Byte offsets past redundant `(?i)` flags when normalizing a pattern.
    redundant: Option<&'a mut Vec<usize>>,
    /// The initial flags plus global inline flags.
    flags: Flags,
    ascii: bool,
    unicode: bool,
    /// The width of each group by its number, `None` while the group is
    /// open. Group zero is the pattern and stays open.
    widths: Vec<Option<Width>>,
    names: HashMap<String, usize>,
    /// How many groups there were when the outermost look-behind opened.
    look_behind_groups: Option<usize>,
    /// Group numbers named by conditionals, with their positions in order.
    conditions: Vec<(usize, usize)>,
    depth: usize,
    uses: Uses,
    warnings: Vec<ParseWarning>,
    /// The first construct outside the supported set.
    unsupported: Option<Construct>,
    /// The first error of Python's compiler, which runs after the parser.
    compiler_error: Option<&'static str>,
    /// Without a Unicode name table we cannot know whether `\N{...}`
    /// would have stopped Python before a later error.
    named_character: bool,
}

impl Parser<'_> {
    /// Python's parse errors precede its compiler errors. Both take
    /// priority over an unsupported construct.
    fn pattern(&mut self) -> Result<Tree, CompileError> {
        let sub = self.alternation(self.flags)?;
        if self.ascii && self.unicode {
            return Err(invalid("ASCII and UNICODE flags are incompatible"));
        }
        if self.source.next.is_some() {
            return Err(self.error("unbalanced parenthesis", 0));
        }
        let groups = self.widths.len() - 1;
        for &(group, position) in &self.conditions {
            if group > groups {
                return Err(CompileError::Invalid {
                    message: format!("invalid group reference {group}"),
                    position: Some(position),
                    line_column: token::line_column(self.source.text, position),
                });
            }
        }
        if let Some(message) = self.compiler_error {
            return Err(invalid(message));
        }
        if let Some(construct) = self.unsupported {
            return Err(CompileError::Unsupported { construct });
        }
        // Group numbers follow opening order, including unnamed groups.
        let mut names: Vec<_> = self.names.drain().collect();
        names.sort_unstable_by_key(|&(_, index)| index);
        Ok(Tree {
            root: sub.node,
            groups,
            names,
            width: sub.width,
            uses: self.uses,
        })
    }

    /// Builds Python's error, `offset` code points before the next token.
    fn error(&self, message: impl Into<String>, offset: usize) -> CompileError {
        self.source.error(message, offset).into()
    }

    fn refuse(&mut self, construct: Construct) {
        self.unsupported.get_or_insert(construct);
    }

    fn warn(&mut self, kind: ParseWarningKind, position: usize) {
        self.warnings.push(ParseWarning { kind, position });
    }

    /// Parses alternatives. Global flags in the first branch apply to
    /// every subsequent top-level branch.
    fn alternation(&mut self, mut scope: Flags) -> Result<Sub, CompileError> {
        let first = self.sequence(scope, self.depth == 0)?;
        if !self.source.at('|') {
            return Ok(first);
        }
        if self.depth == 0 {
            scope = self.flags;
        }
        let mut width = first.width;
        let mut nodes = vec![first.node];
        while self.source.eat('|')? {
            let next = self.sequence(scope, false)?;
            width = width.either(next.width);
            nodes.push(next.node);
        }
        Ok(Sub {
            node: tree::branch(nodes),
            width,
        })
    }

    /// Python's `_parse`: the items of one branch.
    fn sequence(&mut self, mut scope: Flags, first: bool) -> Result<Sub, CompileError> {
        let mut items: Vec<Item> = Vec::new();
        while let Some(this) = self.source.next {
            if matches!(this, Token::Char('|' | ')')) {
                break;
            }
            self.source.advance()?;
            if scope.verbose {
                if matches!(
                    this,
                    Token::Char(' ' | '\t' | '\n' | '\r' | '\x0B' | '\x0C')
                ) {
                    continue;
                }
                if this == Token::Char('#') {
                    while !matches!(self.source.get()?, None | Some(Token::Char('\n'))) {}
                    continue;
                }
            }
            match this {
                Token::Escape(escaped) => items.push(self.escape(escaped, scope)?),
                Token::Char('[') => items.push(self.class(scope)?),
                Token::Char(quantifier @ ('*' | '+' | '?' | '{')) => {
                    self.repeat(quantifier, &mut items)?;
                }
                Token::Char('.') => items.push(Item::single(Node::Any {
                    dot_all: scope.dot_all,
                })),
                Token::Char('(') => {
                    if let Some(item) = self.group(&mut scope, first && items.is_empty())? {
                        items.push(item);
                    }
                }
                Token::Char('^') => items.push(Item::at(if scope.multiline {
                    At::StartOfLine
                } else {
                    At::StartOfText
                })),
                Token::Char('$') => {
                    self.uses.dollar |= !scope.multiline;
                    items.push(Item::at(if scope.multiline {
                        At::EndOfLine
                    } else {
                        At::Dollar
                    }));
                }
                Token::Char(c) => items.push(Item::literal(u32::from(c), scope)),
            }
        }
        let mut width = Width::ZERO;
        let mut nodes = Vec::with_capacity(items.len());
        for item in items {
            width = width.plus(item.width);
            nodes.push(item.node);
        }
        let node = if nodes.len() == 1 {
            nodes.remove(0)
        } else {
            Node::Concat(nodes)
        };
        Ok(Sub { node, width })
    }

    /// Applies a quantifier to the preceding item.
    fn repeat(&mut self, quantifier: char, items: &mut Vec<Item>) -> Result<(), CompileError> {
        let here = self.source.position;
        let (min, max) = match quantifier {
            '?' => (0, Some(1)),
            '*' => (0, None),
            '+' => (1, None),
            _ => {
                let Some(counts) = self.braced_counts()? else {
                    items.push(Item::literal(u32::from('{'), Flags::default()));
                    return Ok(());
                };
                counts
            }
        };
        let offset = self.source.position - here + 1;
        let Some(item) = items.pop().filter(|item| item.kind != ItemKind::At) else {
            return Err(self.error("nothing to repeat", offset));
        };
        if item.kind == ItemKind::Repeat {
            return Err(self.error("multiple repeat", offset));
        }
        let lazy = self.source.eat('?')?;
        if !lazy && self.source.eat('+')? {
            self.refuse(Construct::PossessiveQuantifier);
        }
        // Python stops a repeat after an empty iteration. Native engines
        // differ on which captures and alternatives survive that step.
        if max.is_none_or(|max| max >= 2) && item.width.lo == 0 {
            self.refuse(Construct::EmptyRepeat);
        }
        items.push(Item {
            node: Node::Repeat {
                min,
                max,
                lazy,
                node: Box::new(item.node),
            },
            width: item.width.repeated(min, max),
            kind: ItemKind::Repeat,
        });
        Ok(())
    }

    /// Only a complete quantifier triggers Python's integer checks. Try
    /// the grammar on a copy of the cursor so an unmatched `{` stays literal.
    fn braced_counts(&mut self) -> Result<Option<(u32, Option<u32>)>, CompileError> {
        if self.source.at('}') {
            return Ok(None);
        }
        let mut source = self.source.clone();
        let lo = source.get_while(usize::MAX, |c| c.is_ascii_digit())?;
        let hi = if source.eat(',')? {
            Some(source.get_while(usize::MAX, |c| c.is_ascii_digit())?)
        } else {
            None
        };
        if !source.eat('}')? {
            return Ok(None);
        }
        let start = self.source.position;
        self.source = source;
        let min = if lo.is_empty() { 0 } else { count(lo)? };
        let max = match hi {
            None => Some(min),
            Some("") => None,
            Some(hi) => Some(count(hi)?),
        };
        if max.is_some_and(|max| max < min) {
            return Err(self.error(
                "min repeat greater than max repeat",
                self.source.position - start,
            ));
        }
        Ok(Some((min, max)))
    }
}

/// Reads a repeat count, which may not reach [`MAX_REPEAT`].
fn count(digits: &str) -> Result<u32, CompileError> {
    let number = token::integer(digits)?;
    match u32::try_from(number) {
        Ok(number) if number < MAX_REPEAT => Ok(number),
        _ => Err(invalid("the repetition number is too large")),
    }
}

/// Some of Python's diagnostics have no source position.
fn invalid(message: &str) -> CompileError {
    CompileError::Invalid {
        message: message.to_owned(),
        position: None,
        line_column: None,
    }
}
