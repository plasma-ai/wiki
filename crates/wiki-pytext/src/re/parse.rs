//! Python `str` patterns, following CPython 3.14's `re._parser`.
//!
//! Parse unsupported constructs too. A later syntax error takes priority,
//! and the caller needs hints up to the first parse error.

use std::collections::HashMap;
use std::mem;

use crate::re::CompileError;
use crate::re::Construct;
use crate::re::Flags;
use crate::re::SyntaxError;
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

/// Ambiguous character classes found before the first syntax error.
#[derive(Debug, Clone, Copy, Default)]
pub struct Hints {
    /// An unescaped `[` immediately inside a class.
    pub nested_set: bool,
    /// A doubled `-`, `&`, `~` or `|` inside a class.
    pub set_operation: bool,
}

/// A pattern ready for compilation, with hints available even on failure.
#[derive(Debug)]
pub struct Parsed<'a> {
    pub(super) text: &'a str,
    pub(super) tree: Result<Tree, CompileError>,
    /// Hints for ambiguous character classes.
    pub hints: Hints,
}

pub(super) fn parse(text: &str, flags: Flags, normalize_flags: bool) -> Parsed<'_> {
    let source = match Tokenizer::new(text) {
        Ok(source) => source,
        Err(error) => {
            return Parsed {
                text,
                tree: Err(error.into()),
                hints: Hints::default(),
            };
        }
    };
    let mut parser = Parser {
        source,
        normalize_flags: normalize_flags && flags.ignore_case,
        flags,
        ascii: false,
        unicode: false,
        widths: vec![None],
        names: HashMap::new(),
        look_behind_groups: None,
        conditions: Vec::new(),
        depth: 0,
        uses: Uses::default(),
        hints: Hints::default(),
        unsupported: None,
        compiler_error: None,
        named_character: false,
    };
    let tree = match parser.pattern() {
        Err(CompileError::Invalid(_)) if parser.named_character => Err(CompileError::Unsupported {
            construct: Construct::NamedCharacter,
        }),
        tree => tree,
    };
    Parsed {
        text,
        tree,
        hints: parser.hints,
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
    /// Allow redundant `(?i)` groups under the command's ignore-case flag.
    normalize_flags: bool,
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
    hints: Hints,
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
                return Err(SyntaxError {
                    message: format!("invalid group reference {group}"),
                    position: Some(position),
                    line_column: token::line_column(self.source.text, position),
                }
                .into());
            }
        }
        if let Some(message) = self.compiler_error {
            return Err(invalid(message));
        }
        if let Some(construct) = self.unsupported {
            return Err(CompileError::Unsupported { construct });
        }
        Ok(Tree {
            root: sub.node,
            groups,
            names: mem::take(&mut self.names),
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
    match digits.parse::<u32>() {
        Ok(number) if number < MAX_REPEAT => Ok(number),
        _ => Err(invalid("the repetition number is too large")),
    }
}

/// An error that applies to the whole pattern.
fn invalid(message: &str) -> CompileError {
    SyntaxError {
        message: message.to_owned(),
        position: None,
        line_column: None,
    }
    .into()
}
