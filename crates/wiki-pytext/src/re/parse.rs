//! The parser of a pattern: Python pattern text to a syntax tree, as
//! `re._parser` of CPython 3.14 reads a `str` pattern.
//!
//! The parser reads all of Python's syntax, the constructs outside the
//! supported set among them, because Python's own errors and warnings come
//! from the whole text: a pattern Python rejects is invalid whatever else it
//! holds, and a warning stands for a place past a construct the gateway
//! refuses.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use crate::json::INT_MAX_STR_DIGITS;
use crate::re::CompileError;
use crate::re::Construct;
use crate::re::Flags;
use crate::re::InvalidReplacementError;
use crate::re::LineColumn;
use crate::repr;
use crate::text;
use crate::unicode;

/// Python's `MAXREPEAT`, which no stated count may reach.
const MAX_REPEAT: u32 = u32::MAX;

/// Python's `MAXGROUPS`, which a group number in a conditional may not reach.
const MAX_GROUPS: u64 = (1 << 30) - 1;

/// Python's `MAXWIDTH`, the width at which `getwidth` stops counting.
const MAX_WIDTH: u128 = 1 << 64;

/// Python's `MAXCODE`, the widest look-behind `_sre` holds.
const MAX_CODE: u128 = (1 << 32) - 1;

/// The deepest nesting of groups the gateway compiles. One level translates
/// to as many as three native ones (a group that may be left out, of an
/// alternation, is a choice that holds the group that holds it), an
/// alternation of the whole pattern to one, and a spelled `\b` or `$` to two
/// more; the backtracking engine reads at most 63. So every pattern nested
/// this deep compiles, and one level more does not always.
const NESTING_LIMIT: usize = 20;

/// How deep groups may nest for the parser to read them. The parser calls
/// itself for each level, so the limit bounds its stack: a pattern at the
/// limit takes less than 256 KiB of it in a release build and 1 MiB in a
/// debug one. Python reads deeper, until its own stack runs out several
/// hundred levels down; a pattern past this limit is refused unread, as one
/// nested deeper than the gateway compiles.
const PARSE_LIMIT: usize = 100;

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

/// What a parse gives: the tree or the reason there is none, and the
/// warnings the parse reached either way.
#[derive(Debug)]
pub(super) struct Parsed {
    pub(super) tree: Result<Tree, CompileError>,
    pub(super) warnings: Vec<ParseWarning>,
}

/// A parsed pattern inside the supported set.
#[derive(Debug)]
pub(super) struct Tree {
    pub(super) root: Node,
    /// How many capturing groups the pattern has.
    pub(super) groups: usize,
    /// Each group name with the number of its group, in the order of the
    /// pattern.
    pub(super) names: Vec<(String, usize)>,
    /// The fewest and the most code points a match holds.
    pub(super) width: Width,
    pub(super) uses: Uses,
}

/// What a tree holds that decides how it runs.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Uses {
    /// A lookahead, a look-behind or a backreference.
    pub(super) backtracking: bool,
    /// A backreference.
    pub(super) backreference: bool,
    /// Number of `\b` and `\B` assertions.
    pub(super) boundaries: usize,
    /// A `$` outside the multiline flag.
    pub(super) dollar: bool,
}

/// One node of a tree. Every flag that changes what a node matches is
/// resolved into the node, so a node reads the same wherever it stands.
#[derive(Debug)]
pub(super) enum Node {
    /// One code point, or under `negated` any other. A surrogate is a code
    /// point no text holds.
    Literal {
        code: u32,
        negated: bool,
        ignore_case: bool,
    },
    /// The dot.
    Any {
        dot_all: bool,
    },
    Class(Class),
    At(At),
    /// A capturing group. Groups are numbered in the order they open.
    Group(Box<Node>),
    Concat(Vec<Node>),
    Branch(Vec<Node>),
    Repeat {
        min: u32,
        /// `None` for no upper bound.
        max: Option<u32>,
        lazy: bool,
        node: Box<Node>,
    },
    Look {
        behind: bool,
        negated: bool,
        node: Box<Node>,
    },
    Backreference(usize),
    /// What never matches: a negative lookaround of nothing.
    Failure,
}

/// A character class.
#[derive(Debug)]
pub(super) struct Class {
    pub(super) negated: bool,
    pub(super) members: Vec<Member>,
    pub(super) ignore_case: bool,
}

/// One member of a character class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Member {
    Literal(u32),
    Range(u32, u32),
    Category(Category),
}

/// A class escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Category {
    Digit,
    NotDigit,
    Space,
    NotSpace,
    Word,
    NotWord,
}

/// A place a pattern asserts, with the multiline flag resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum At {
    /// `\A`, and `^` outside the multiline flag.
    StartOfText,
    /// `^` under the multiline flag.
    StartOfLine,
    /// `$` outside the multiline flag: the end of the text, or before a
    /// newline that ends it.
    Dollar,
    /// `$` under the multiline flag.
    EndOfLine,
    /// `\z` and `\Z`.
    EndOfText,
    /// `\b`.
    Boundary,
    /// `\B`.
    NotBoundary,
}

/// The fewest and the most code points a subpattern matches, as Python's
/// `getwidth` counts them: each stops at [`MAX_WIDTH`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Width {
    pub(super) lo: u128,
    pub(super) hi: u128,
}

impl Width {
    const ZERO: Self = Self { lo: 0, hi: 0 };
    const ONE: Self = Self { lo: 1, hi: 1 };

    fn capped(self) -> Self {
        Self {
            lo: self.lo.min(MAX_WIDTH),
            hi: self.hi.min(MAX_WIDTH),
        }
    }

    fn plus(self, other: Self) -> Self {
        Self {
            lo: self.lo.saturating_add(other.lo),
            hi: self.hi.saturating_add(other.hi),
        }
    }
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

/// Parses `text` under `flags`. A pattern that names a character is refused,
/// whatever error it holds.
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
        ignore_case: flags.ignore_case,
        multiline: flags.multiline,
        dot_all: flags.dot_all,
        verbose: flags.verbose,
        ascii: false,
        unicode: false,
        widths: vec![None],
        names: HashMap::new(),
        look_behind_groups: None,
        conditions: Vec::new(),
        depth: 0,
        uses: Uses::default(),
        warnings: Vec::new(),
        outside: None,
        uncompiled: None,
        named: false,
    };
    let tree = match parser.pattern() {
        Err(CompileError::Invalid { .. } | CompileError::Digits(_)) if parser.named => {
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

/// What Python's tokenizer or parser rejects a text for, with the place as a
/// count of code points where Python names one.
#[derive(Debug)]
pub(super) struct SyntaxError {
    pub(super) message: String,
    pub(super) position: Option<usize>,
    pub(super) line_column: Option<LineColumn>,
}

impl From<SyntaxError> for CompileError {
    fn from(error: SyntaxError) -> Self {
        Self::Invalid {
            message: error.message,
            position: error.position,
            line_column: error.line_column,
        }
    }
}

/// One token of Python's tokenizer: a character, or a backslash with the
/// character after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Char(char),
    Escape(char),
}

impl Token {
    /// Returns how many code points the token holds.
    fn len(self) -> usize {
        match self {
            Self::Char(_) => 1,
            Self::Escape(_) => 2,
        }
    }

    fn push_to(self, text: &mut String) {
        match self {
            Self::Char(c) => text.push(c),
            Self::Escape(c) => {
                text.push('\\');
                text.push(c);
            }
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

/// Python's `Tokenizer`. It reads one token ahead, so a backslash that ends
/// the pattern fails the call that reads the token before it, which is where
/// Python raises and what decides the warnings a broken pattern still gives.
struct Tokenizer<'a> {
    text: &'a str,
    /// The byte offset of `next`.
    start: usize,
    /// The byte offset past `next`.
    index: usize,
    /// How many code points lie before `index`.
    count: usize,
    next: Option<Token>,
}

/// A place in the text a tokenizer can return to.
#[derive(Clone, Copy)]
struct Mark {
    start: usize,
    count: usize,
}

impl<'a> Tokenizer<'a> {
    fn new(text: &'a str) -> Result<Self, SyntaxError> {
        let mut source = Self {
            text,
            start: 0,
            index: 0,
            count: 0,
            next: None,
        };
        source.advance()?;
        Ok(source)
    }

    fn advance(&mut self) -> Result<(), SyntaxError> {
        self.start = self.index;
        let mut rest = self.text[self.index..].chars();
        let Some(c) = rest.next() else {
            self.next = None;
            return Ok(());
        };
        if c != '\\' {
            self.index += c.len_utf8();
            self.count += 1;
            self.next = Some(Token::Char(c));
            return Ok(());
        }
        let Some(escaped) = rest.next() else {
            return Err(SyntaxError {
                message: String::from("bad escape (end of pattern)"),
                position: Some(self.count),
                line_column: line_column(self.text, self.count),
            });
        };
        self.index += 1 + escaped.len_utf8();
        self.count += 2;
        self.next = Some(Token::Escape(escaped));
        Ok(())
    }

    /// Returns whether the next token is the character `c`, without taking
    /// it.
    fn at(&self, c: char) -> bool {
        self.next == Some(Token::Char(c))
    }

    /// Takes the next token if it is the character `c`.
    fn eat(&mut self, c: char) -> Result<bool, SyntaxError> {
        if self.at(c) {
            self.advance()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn get(&mut self) -> Result<Option<Token>, SyntaxError> {
        let this = self.next;
        self.advance()?;
        Ok(this)
    }

    /// Takes up to `limit` characters that `accepts` holds.
    fn get_while(
        &mut self,
        limit: usize,
        accepts: impl Fn(char) -> bool,
    ) -> Result<String, SyntaxError> {
        let mut taken = String::new();
        for _ in 0..limit {
            match self.next {
                Some(Token::Char(c)) if accepts(c) => taken.push(c),
                _ => break,
            }
            self.advance()?;
        }
        Ok(taken)
    }

    /// Takes the text up to `terminator`, and the terminator.
    fn get_until(&mut self, terminator: char, name: &str) -> Result<String, SyntaxError> {
        let mut taken = String::new();
        loop {
            let token = self.next;
            self.advance()?;
            match token {
                None if taken.is_empty() => return Err(self.error(format!("missing {name}"), 0)),
                None => {
                    return Err(self.error(
                        format!("missing {terminator}, unterminated name"),
                        taken.chars().count(),
                    ));
                }
                Some(Token::Char(c)) if c == terminator => {
                    if taken.is_empty() {
                        return Err(self.error(format!("missing {name}"), 1));
                    }
                    return Ok(taken);
                }
                Some(token) => token.push_to(&mut taken),
            }
        }
    }

    /// Returns the position of the next token, as a count of code points.
    fn tell(&self) -> usize {
        self.count - self.next.map_or(0, Token::len)
    }

    fn mark(&self) -> Mark {
        Mark {
            start: self.start,
            count: self.tell(),
        }
    }

    fn seek(&mut self, mark: Mark) -> Result<(), SyntaxError> {
        self.index = mark.start;
        self.count = mark.count;
        self.advance()
    }

    /// Builds Python's error, `offset` code points before the next token.
    fn error(&self, message: impl Into<String>, offset: usize) -> SyntaxError {
        let position = self.tell().saturating_sub(offset);
        SyntaxError {
            message: message.into(),
            position: Some(position),
            line_column: line_column(self.text, position),
        }
    }

    /// Refuses a group name that is no identifier.
    fn check_group_name(&self, name: &str, offset: usize) -> Result<(), SyntaxError> {
        if text::isidentifier(name) {
            return Ok(());
        }
        Err(self.error(
            format!("bad character in group name {}", repr::py_repr(name)),
            name.chars().count() + offset,
        ))
    }
}

/// The flags a group may change for what it holds.
#[derive(Clone, Copy)]
struct Scope {
    ignore_case: bool,
    multiline: bool,
    dot_all: bool,
    verbose: bool,
}

/// What Python's parser reads the last item of a sequence as when a
/// quantifier follows it.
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

/// A parsed subpattern with its width.
struct Sub {
    node: Node,
    width: Width,
}

/// The flags an inline group names.
#[derive(Clone, Copy, Default)]
struct FlagSet {
    ignore_case: bool,
    multiline: bool,
    dot_all: bool,
    verbose: bool,
    ascii: bool,
    unicode: bool,
}

impl FlagSet {
    /// Sets the flag of `letter`, and returns whether it is one of the two
    /// that say how a pattern reads characters.
    fn set(&mut self, letter: char) -> bool {
        match letter {
            'i' => self.ignore_case = true,
            'm' => self.multiline = true,
            's' => self.dot_all = true,
            'x' => self.verbose = true,
            'a' => self.ascii = true,
            _ => self.unicode = true,
        }
        matches!(letter, 'a' | 'u')
    }

    fn is_empty(self) -> bool {
        !(self.ignore_case || self.multiline || self.dot_all || self.verbose)
    }

    fn overlaps(self, other: Self) -> bool {
        (self.ignore_case && other.ignore_case)
            || (self.multiline && other.multiline)
            || (self.dot_all && other.dot_all)
            || (self.verbose && other.verbose)
    }
}

/// The flags of an inline group: those it sets for the whole pattern, or
/// those it turns on and off for what the group holds.
enum InlineFlags {
    Global,
    Scoped { on: FlagSet, off: FlagSet },
}

struct Parser<'a> {
    source: Tokenizer<'a>,
    /// Byte offsets past redundant `(?i)` flags when normalizing a pattern.
    redundant: Option<&'a mut Vec<usize>>,
    // The flags of the whole pattern: the ones given, and the ones an
    // inline group at the start of the pattern sets.
    ignore_case: bool,
    multiline: bool,
    dot_all: bool,
    verbose: bool,
    ascii: bool,
    unicode: bool,
    /// The width of each group by its number, `None` while the group is
    /// open. Group zero is the pattern and stays open.
    widths: Vec<Option<Width>>,
    names: HashMap<String, usize>,
    /// How many groups there were when the outermost look-behind opened.
    look_behind_groups: Option<usize>,
    /// Group numbers named by conditionals, with their positions in order.
    conditions: Vec<(u64, usize)>,
    depth: usize,
    uses: Uses,
    warnings: Vec<ParseWarning>,
    /// The first construct outside the supported set.
    outside: Option<Construct>,
    /// The first error of Python's compiler, which runs after the parser.
    uncompiled: Option<CompileError>,
    /// Whether the parser read a named character. The pattern is refused
    /// then, whatever error follows: Python rejects a name its Unicode
    /// database does not hold, and stops there, so without a table of names
    /// the gateway cannot tell which error Python gives, or which warnings.
    named: bool,
}

impl Parser<'_> {
    /// Python's `parse`, then the errors of `_compiler` and the constructs
    /// outside the supported set, in that order: what Python rejects is
    /// invalid whatever else it holds.
    fn pattern(&mut self) -> Result<Tree, CompileError> {
        let scope = self.scope();
        let sub = self.alternation(scope, 0)?;
        if self.ascii && self.unicode {
            return Err(CompileError::Invalid {
                message: String::from("ASCII and UNICODE flags are incompatible"),
                position: None,
                line_column: None,
            });
        }
        if self.source.next.is_some() {
            return Err(self.error("unbalanced parenthesis", 0));
        }
        let groups = self.widths.len() - 1;
        for &(group, position) in &self.conditions {
            if usize::try_from(group).map_or(true, |group| group > groups) {
                return Err(CompileError::Invalid {
                    message: format!("invalid group reference {group}"),
                    position: Some(position),
                    line_column: line_column(self.source.text, position),
                });
            }
        }
        if let Some(error) = self.uncompiled.take() {
            return Err(error);
        }
        if let Some(construct) = self.outside {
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

    fn scope(&self) -> Scope {
        Scope {
            ignore_case: self.ignore_case,
            multiline: self.multiline,
            dot_all: self.dot_all,
            verbose: self.verbose,
        }
    }

    fn refuse(&mut self, construct: Construct) {
        self.outside.get_or_insert(construct);
    }

    fn warn(&mut self, kind: ParseWarningKind, position: usize) {
        self.warnings.push(ParseWarning { kind, position });
    }

    /// Python's `_parse_sub`: the branches of an alternation.
    ///
    /// Python also factors common prefixes and combines single characters
    /// into classes. Only common word boundaries need factoring here.
    fn alternation(&mut self, mut scope: Scope, nested: usize) -> Result<Sub, CompileError> {
        let mut branches = Vec::new();
        loop {
            let first = nested == 0 && branches.is_empty();
            branches.push(self.sequence(scope, first)?);
            if !self.source.eat('|')? {
                break;
            }
            if nested == 0 {
                scope = self.scope();
            }
        }
        if branches.len() == 1 {
            return Ok(branches.remove(0));
        }
        let mut width = Width {
            lo: MAX_WIDTH,
            hi: 0,
        };
        let mut nodes = Vec::with_capacity(branches.len());
        for branch in branches {
            width.lo = width.lo.min(branch.width.lo);
            width.hi = width.hi.max(branch.width.hi);
            nodes.push(branch.node);
        }
        Ok(Sub {
            node: branch(nodes),
            width,
        })
    }

    /// Python's `_parse`: the items of one branch.
    fn sequence(&mut self, mut scope: Scope, first: bool) -> Result<Sub, CompileError> {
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
                Token::Char('.') => items.push(Item {
                    node: Node::Any {
                        dot_all: scope.dot_all,
                    },
                    width: Width::ONE,
                    kind: ItemKind::Other,
                }),
                Token::Char('(') => {
                    if let Some(item) = self.group(&mut scope, first && items.is_empty())? {
                        items.push(item);
                    }
                }
                Token::Char('^') => items.push(at(if scope.multiline {
                    At::StartOfLine
                } else {
                    At::StartOfText
                })),
                Token::Char('$') => {
                    self.uses.dollar |= !scope.multiline;
                    items.push(at(if scope.multiline {
                        At::EndOfLine
                    } else {
                        At::Dollar
                    }));
                }
                Token::Char(c) => items.push(literal(u32::from(c), scope)),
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
        Ok(Sub {
            node,
            width: width.capped(),
        })
    }

    /// Python's `_escape`: an escape outside a class.
    fn escape(&mut self, escaped: char, scope: Scope) -> Result<Item, CompileError> {
        if let Some(place) = match escaped {
            'A' => Some(At::StartOfText),
            'b' => Some(At::Boundary),
            'B' => Some(At::NotBoundary),
            'z' | 'Z' => Some(At::EndOfText),
            _ => None,
        } {
            if matches!(place, At::Boundary | At::NotBoundary) {
                self.uses.boundaries += 1;
            }
            return Ok(at(place));
        }
        if let Some(category) = category(escaped) {
            return Ok(Item {
                node: Node::Class(Class {
                    negated: false,
                    members: vec![Member::Category(category)],
                    ignore_case: scope.ignore_case,
                }),
                width: Width::ONE,
                kind: ItemKind::Other,
            });
        }
        if let Some(c) = control(escaped) {
            return Ok(literal(u32::from(c), scope));
        }
        if let Some(code) = self.code_escape(escaped)? {
            return Ok(literal(code, scope));
        }
        let code = match escaped {
            '0' => {
                let digits = self.source.get_while(2, is_octal)?;
                octal(escaped, &digits)
            }
            '1'..='9' => {
                let mut digits = String::from(escaped);
                if let Some(Token::Char(second @ '0'..='9')) = self.source.next {
                    self.source.advance()?;
                    digits.push(second);
                    if let (true, true, Some(Token::Char(third @ '0'..='7'))) =
                        (is_octal(escaped), is_octal(second), self.source.next)
                    {
                        self.source.advance()?;
                        let code = octal(escaped, &format!("{second}{third}"));
                        if code > 0o377 {
                            return Err(self.error(
                                format!(
                                    "octal escape value \\{digits}{third} outside of range 0-0o377"
                                ),
                                4,
                            ));
                        }
                        return Ok(literal(code, scope));
                    }
                }
                return self.backreference(&digits, scope);
            }
            _ if escaped.is_ascii_alphabetic() => {
                return Err(self.error(format!("bad escape \\{escaped}"), 2));
            }
            _ => u32::from(escaped),
        };
        Ok(literal(code, scope))
    }

    /// Reads a backreference by number, the digits already taken.
    fn backreference(&mut self, digits: &str, scope: Scope) -> Result<Item, CompileError> {
        let group = digits
            .parse::<usize>()
            .expect("one or two digits should be a number");
        if group >= self.widths.len() {
            return Err(self.error(format!("invalid group reference {group}"), digits.len()));
        }
        let Some(width) = self.widths[group] else {
            return Err(self.error("cannot refer to an open group", digits.len() + 1));
        };
        self.check_look_behind_group(group)?;
        Ok(self.reference(group, width, scope))
    }

    fn reference(&mut self, group: usize, width: Width, scope: Scope) -> Item {
        if scope.ignore_case {
            self.refuse(Construct::IgnoreCaseBackreference);
        }
        self.uses.backtracking = true;
        self.uses.backreference = true;
        Item {
            node: Node::Backreference(group),
            width,
            kind: ItemKind::Other,
        }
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
                self.named = true;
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
        let code = u32::from_str_radix(&taken, 16).expect("eight hex digits should fit");
        if code > u32::from(char::MAX) {
            return Err(self.error(format!("bad escape \\{escaped}{taken}"), 2 + taken.len()));
        }
        Ok(Some(code))
    }

    /// Python's `_class_escape`: an escape inside a class.
    fn class_escape(&mut self, escaped: char) -> Result<Member, CompileError> {
        if escaped == 'b' {
            return Ok(Member::Literal(0x08));
        }
        if let Some(c) = control(escaped) {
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
                let digits = self.source.get_while(2, is_octal)?;
                let code = octal(escaped, &digits);
                if code > 0o377 {
                    return Err(self.error(
                        format!("octal escape value \\{escaped}{digits} outside of range 0-0o377"),
                        2 + digits.len(),
                    ));
                }
                Ok(Member::Literal(code))
            }
            _ if escaped.is_ascii_alphanumeric() => {
                Err(self.error(format!("bad escape \\{escaped}"), 2))
            }
            _ => Ok(Member::Literal(u32::from(escaped))),
        }
    }

    /// Reads a character class, the `[` already taken.
    fn class(&mut self, scope: Scope) -> Result<Item, CompileError> {
        let here = self.source.tell() - 1;
        let mut members: Vec<Member> = Vec::new();
        if self.source.at('[') {
            self.warn(ParseWarningKind::NestedSet, self.source.tell());
        }
        let negated = self.source.eat('^')?;
        loop {
            let unterminated = |source: &Tokenizer<'_>| {
                CompileError::from(source.error("unterminated character set", source.tell() - here))
            };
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
                        self.warn(kind, self.source.tell() - 1);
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
                        self.warn(ParseWarningKind::SetDifference, self.source.tell() - 2);
                    }
                    Member::Literal(u32::from(c))
                }
            };
            match (first, second) {
                // NOTE: A named character is refused and stands for no code
                // point here, so its range is not checked, and a valid one is
                // never called invalid. The range is still pushed as a member,
                // so a `]` after it ends the class.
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
        Ok(Item {
            node,
            width: Width::ONE,
            kind: ItemKind::Other,
        })
    }

    /// Reads a quantifier, its first character already taken, and puts the
    /// last item under it.
    fn repeat(&mut self, quantifier: char, items: &mut Vec<Item>) -> Result<(), CompileError> {
        let here = self.source.tell();
        let (min, max) = match quantifier {
            '?' => (0, Some(1)),
            '*' => (0, None),
            '+' => (1, None),
            _ => {
                let brace = Item {
                    node: Node::Literal {
                        code: u32::from('{'),
                        negated: false,
                        ignore_case: false,
                    },
                    width: Width::ONE,
                    kind: ItemKind::Other,
                };
                if self.source.at('}') {
                    items.push(brace);
                    return Ok(());
                }
                let mark = self.source.mark();
                let lo = self.source.get_while(usize::MAX, |c| c.is_ascii_digit())?;
                let hi = if self.source.eat(',')? {
                    self.source.get_while(usize::MAX, |c| c.is_ascii_digit())?
                } else {
                    lo.clone()
                };
                if !self.source.eat('}')? {
                    items.push(brace);
                    self.source.seek(mark)?;
                    return Ok(());
                }
                let min = if lo.is_empty() { 0 } else { count(&lo)? };
                let max = if hi.is_empty() {
                    None
                } else {
                    Some(count(&hi)?)
                };
                if max.is_some_and(|max| max < min) {
                    return Err(self.error(
                        "min repeat greater than max repeat",
                        self.source.tell() - here,
                    ));
                }
                (min, max)
            }
        };
        let offset = self.source.tell() - here + 1;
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
        // NOTE: Python stops a repeat after a round that matched the empty
        // text, and no native engine does as it does.
        if max.is_none_or(|max| max >= 2) && item.width.lo == 0 {
            self.refuse(Construct::EmptyRepeat);
        }
        let hi = match max {
            None if item.width.hi > 0 => MAX_WIDTH,
            None => 0,
            Some(max) => item.width.hi.saturating_mul(u128::from(max)),
        };
        items.push(Item {
            node: Node::Repeat {
                min,
                max,
                lazy,
                node: Box::new(item.node),
            },
            width: Width {
                lo: item.width.lo.saturating_mul(u128::from(min)),
                hi,
            },
            kind: ItemKind::Repeat,
        });
        Ok(())
    }

    /// Reads what a `(` opens, the `(` already taken. A comment, a group of
    /// flags for the whole pattern and a backreference by name leave no
    /// group, and the first two leave no item.
    fn group(&mut self, scope: &mut Scope, first: bool) -> Result<Option<Item>, CompileError> {
        let start = self.source.tell() - 1;
        let mut capture = true;
        let mut name = None;
        let mut inner = *scope;
        if self.source.eat('?')? {
            let Some(extension) = self.source.get()? else {
                return Err(self.error("unexpected end of pattern", 0));
            };
            match extension {
                Token::Char('P') => {
                    if self.source.eat('<')? {
                        let named = self.source.get_until('>', "group name")?;
                        self.source.check_group_name(&named, 1)?;
                        name = Some(named);
                    } else if self.source.eat('=')? {
                        return self.named_backreference(*scope).map(Some);
                    } else {
                        let Some(other) = self.source.get()? else {
                            return Err(self.error("unexpected end of pattern", 0));
                        };
                        return Err(
                            self.error(format!("unknown extension ?P{other}"), other.len() + 2)
                        );
                    }
                }
                Token::Char(':') => capture = false,
                Token::Char('#') => {
                    loop {
                        if self.source.next.is_none() {
                            return Err(self.error(
                                "missing ), unterminated comment",
                                self.source.tell() - start,
                            ));
                        }
                        if self.source.get()? == Some(Token::Char(')')) {
                            break;
                        }
                    }
                    return Ok(None);
                }
                Token::Char(look @ ('=' | '!' | '<')) => {
                    return self.look(look, *scope, start).map(Some);
                }
                Token::Char('(') => return self.conditional(*scope, start).map(Some),
                Token::Char('>') => {
                    capture = false;
                    self.refuse(Construct::AtomicGroup);
                }
                Token::Char(letter @ ('i' | 'L' | 'm' | 's' | 'x' | 'a' | 'u' | '-')) => match self
                    .inline_flags(letter)?
                {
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
                                self.source.tell() - start,
                            ));
                        }
                        *scope = self.scope();
                        return Ok(None);
                    }
                    InlineFlags::Scoped { on, off } => {
                        if on.ascii {
                            self.refuse(Construct::AsciiFlag);
                        }
                        inner = Scope {
                            ignore_case: (scope.ignore_case || on.ignore_case) && !off.ignore_case,
                            multiline: (scope.multiline || on.multiline) && !off.multiline,
                            dot_all: (scope.dot_all || on.dot_all) && !off.dot_all,
                            verbose: (scope.verbose || on.verbose) && !off.verbose,
                        };
                        capture = false;
                    }
                },
                other => {
                    return Err(self.error(format!("unknown extension ?{other}"), other.len() + 1));
                }
            }
        }
        let index = if capture {
            Some(self.open_group(name)?)
        } else {
            None
        };
        let sub = self.nested(inner)?;
        if !self.source.eat(')')? {
            return Err(self.error(
                "missing ), unterminated subpattern",
                self.source.tell() - start,
            ));
        }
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

    /// Parses what a group holds, one level deeper.
    fn nested(&mut self, scope: Scope) -> Result<Sub, CompileError> {
        self.descend()?;
        let sub = self.alternation(scope, self.depth);
        self.depth -= 1;
        sub
    }

    /// Goes one level deeper, where the parser reads that deep.
    fn descend(&mut self) -> Result<(), CompileError> {
        // Remember the first unsupported construct in source order, but
        // keep parsing for syntax errors and warnings up to the stack limit.
        if self.depth == NESTING_LIMIT {
            self.refuse(Construct::Nesting);
        }
        if self.depth == PARSE_LIMIT {
            return Err(CompileError::Unsupported {
                construct: self.outside.unwrap_or(Construct::Nesting),
            });
        }
        self.depth += 1;
        Ok(())
    }

    /// Python's `opengroup`.
    fn open_group(&mut self, name: Option<String>) -> Result<usize, CompileError> {
        let index = self.widths.len();
        self.widths.push(None);
        if let Some(name) = name {
            if let Some(other) = self.names.get(&name) {
                return Err(self.error(
                    format!(
                        "redefinition of group name {} as group {index}; was group {other}",
                        repr::py_repr(&name),
                    ),
                    name.chars().count() + 1,
                ));
            }
            self.names.insert(name, index);
        }
        Ok(index)
    }

    /// Reads `(?P=name)`, up to its name already taken.
    fn named_backreference(&mut self, scope: Scope) -> Result<Item, CompileError> {
        let name = self.source.get_until(')', "group name")?;
        self.source.check_group_name(&name, 1)?;
        let offset = name.chars().count() + 1;
        let Some(&group) = self.names.get(&name) else {
            return Err(self.error(
                format!("unknown group name {}", repr::py_repr(&name)),
                offset,
            ));
        };
        let Some(width) = self.widths[group] else {
            return Err(self.error("cannot refer to an open group", offset));
        };
        self.check_look_behind_group(group)?;
        Ok(self.reference(group, width, scope))
    }

    /// Reads a lookahead or a look-behind, up to `look` already taken.
    fn look(&mut self, look: char, scope: Scope, start: usize) -> Result<Item, CompileError> {
        let mut kind = look;
        let behind = look == '<';
        let mut outermost = false;
        if behind {
            let Some(direction) = self.source.get()? else {
                return Err(self.error("unexpected end of pattern", 0));
            };
            let Token::Char(direction @ ('=' | '!')) = direction else {
                return Err(self.error(
                    format!("unknown extension ?<{direction}"),
                    direction.len() + 2,
                ));
            };
            kind = direction;
            if self.look_behind_groups.is_none() {
                self.look_behind_groups = Some(self.widths.len());
                outermost = true;
            }
        }
        let recorded = self.uncompiled.is_some();
        let sub = self.nested(scope)?;
        if outermost {
            self.look_behind_groups = None;
        }
        if !self.source.eat(')')? {
            return Err(self.error(
                "missing ), unterminated subpattern",
                self.source.tell() - start,
            ));
        }
        let negated = kind == '!';
        let empty = matches!(&sub.node, Node::Concat(nodes) if nodes.is_empty());
        if negated && empty {
            return Ok(Item {
                node: Node::Failure,
                width: Width::ZERO,
                kind: ItemKind::Other,
            });
        }
        // NOTE: Python checks the width of a look-behind as it compiles it,
        // before the look-behinds inside it, so its error replaces one its
        // body recorded, and an earlier one recorded outside it stands.
        if behind && !recorded {
            if sub.width.lo > MAX_CODE {
                self.uncompiled = Some(CompileError::Invalid {
                    message: String::from("looks too much behind"),
                    position: None,
                    line_column: None,
                });
            } else if sub.width.lo != sub.width.hi {
                self.uncompiled = Some(CompileError::Invalid {
                    message: String::from("look-behind requires fixed-width pattern"),
                    position: None,
                    line_column: None,
                });
            }
        }
        self.uses.backtracking = true;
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

    /// Reads a conditional group, up to its second `(` already taken. It is
    /// outside the supported set, and it is read whole for the errors and
    /// the warnings of what it holds.
    fn conditional(&mut self, scope: Scope, start: usize) -> Result<Item, CompileError> {
        self.refuse(Construct::ConditionalGroup);
        let name = self.source.get_until(')', "group name")?;
        let offset = name.chars().count() + 1;
        let group = if name.bytes().all(|byte| byte.is_ascii_digit()) {
            let number = int(&name).map_err(CompileError::Digits)?;
            if number == 0 {
                return Err(self.error("bad group number", offset));
            }
            if number >= MAX_GROUPS {
                return Err(self.error(
                    format!("invalid group reference {}", name.trim_start_matches('0')),
                    offset,
                ));
            }
            self.conditions.push((number, self.source.tell() - offset));
            usize::try_from(number).unwrap_or(usize::MAX)
        } else {
            self.source.check_group_name(&name, 1)?;
            let Some(&group) = self.names.get(&name) else {
                return Err(self.error(
                    format!("unknown group name {}", repr::py_repr(&name)),
                    offset,
                ));
            };
            group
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
        if !self.source.eat(')')? {
            return Err(self.error(
                "missing ), unterminated subpattern",
                self.source.tell() - start,
            ));
        }
        let (lo, hi) = match &no {
            Some(no) => (yes.width.lo.min(no.width.lo), yes.width.hi.max(no.width.hi)),
            None => (0, yes.width.hi),
        };
        let mut nodes = vec![yes.node];
        nodes.extend(no.map(|no| no.node));
        Ok(Item {
            node: Node::Branch(nodes),
            width: Width { lo, hi },
            kind: ItemKind::Other,
        })
    }

    /// Python's `_parse_flags`: the letters of an inline group of flags,
    /// the first already taken.
    fn inline_flags(&mut self, first: char) -> Result<InlineFlags, CompileError> {
        let mut on = FlagSet::default();
        let mut off = FlagSet::default();
        let mut letter = first;
        if letter != '-' {
            loop {
                if letter == 'L' {
                    return Err(self.error(
                        "bad inline flags: cannot use 'L' flag with a str pattern",
                        0,
                    ));
                }
                if on.set(letter) && on.ascii && on.unicode {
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
            self.ignore_case |= on.ignore_case;
            self.multiline |= on.multiline;
            self.dot_all |= on.dot_all;
            self.verbose |= on.verbose;
            self.unicode |= on.unicode;
            if on.ascii {
                self.ascii = true;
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
                    Token::Char(':') if !off.is_empty() => break,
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
        Ok(InlineFlags::Scoped { on, off })
    }
}

/// One piece of a replacement: text to write as it is, or the number of
/// the group whose text is written.
#[derive(Debug)]
pub(super) enum Piece {
    Text(String),
    Group(usize),
}

impl From<SyntaxError> for InvalidReplacementError {
    fn from(error: SyntaxError) -> Self {
        Self::Invalid {
            message: error.message,
            position: error.position,
            line_column: error.line_column,
        }
    }
}

/// Python's `parse_template`: the pieces of a replacement for a pattern of
/// `groups` groups, some of them named as `names` states.
pub(super) fn template(
    text: &str,
    groups: usize,
    names: &[(String, usize)],
) -> Result<Vec<Piece>, InvalidReplacementError> {
    let mut source = Tokenizer::new(text)?;
    let mut pieces = Vec::new();
    let mut literal = String::new();
    while let Some(this) = source.get()? {
        let escaped = match this {
            Token::Char(c) => {
                literal.push(c);
                continue;
            }
            Token::Escape(escaped) => escaped,
        };
        let (group, offset) = match escaped {
            'g' => {
                if !source.eat('<')? {
                    return Err(source.error("missing <", 0).into());
                }
                let name = source.get_until('>', "group name")?;
                let offset = name.chars().count() + 1;
                if name.bytes().all(|byte| byte.is_ascii_digit()) {
                    let number = int(&name).map_err(InvalidReplacementError::Digits)?;
                    if number >= MAX_GROUPS {
                        return Err(source
                            .error(
                                format!("invalid group reference {}", name.trim_start_matches('0')),
                                offset,
                            )
                            .into());
                    }
                    (usize::try_from(number).unwrap_or(usize::MAX), offset)
                } else {
                    source.check_group_name(&name, 1)?;
                    let Some(&(_, group)) = names.iter().find(|(known, _)| *known == name) else {
                        return Err(InvalidReplacementError::UnknownGroup { name });
                    };
                    (group, offset)
                }
            }
            '0' => {
                let digits = source.get_while(2, is_octal)?;
                literal.push(latin(octal(escaped, &digits) & 0xFF));
                continue;
            }
            '1'..='9' => {
                let mut digits = String::from(escaped);
                if let Some(Token::Char(second @ '0'..='9')) = source.next {
                    source.advance()?;
                    digits.push(second);
                    if let (true, true, Some(Token::Char(third @ '0'..='7'))) =
                        (is_octal(escaped), is_octal(second), source.next)
                    {
                        source.advance()?;
                        let code = octal(escaped, &format!("{second}{third}"));
                        if code > 0o377 {
                            return Err(source
                                .error(
                                    format!(
                                        "octal escape value \\{digits}{third} outside of range 0-0o377"
                                    ),
                                    4,
                                )
                                .into());
                        }
                        literal.push(latin(code));
                        continue;
                    }
                }
                let group = digits
                    .parse::<usize>()
                    .expect("one or two digits should be a number");
                (group, digits.len())
            }
            'b' => {
                literal.push('\x08');
                continue;
            }
            _ => {
                match control(escaped) {
                    Some(c) => literal.push(c),
                    None if escaped.is_ascii_alphabetic() => {
                        return Err(source.error(format!("bad escape \\{escaped}"), 2).into());
                    }
                    None => this.push_to(&mut literal),
                }
                continue;
            }
        };
        if group > groups {
            return Err(source
                .error(format!("invalid group reference {group}"), offset)
                .into());
        }
        if !literal.is_empty() {
            pieces.push(Piece::Text(std::mem::take(&mut literal)));
        }
        pieces.push(Piece::Group(group));
    }
    if !literal.is_empty() {
        pieces.push(Piece::Text(literal));
    }
    Ok(pieces)
}

/// Returns the character of a code point up to U+00FF.
fn latin(code: u32) -> char {
    char::from(u8::try_from(code).expect("an octal escape should be checked to fit a byte"))
}

/// A word boundary expands to four copies of the Unicode word class.
/// Share it across literal alternatives, keeping the original count in
/// `Uses` for the size check. Leave complex arms separate: merging their
/// automata can put a counted repeat over the engine's size limit.
fn branch(mut arms: Vec<Node>) -> Node {
    let boundaries = |arm: &Node| {
        let Node::Concat(items) = arm else {
            return None;
        };
        let (start, items) = match items.as_slice() {
            [Node::At(at @ (At::Boundary | At::NotBoundary)), rest @ ..] => (Some(*at), rest),
            items => (None, items),
        };
        let (end, word) = match items {
            [rest @ .., Node::At(at @ (At::Boundary | At::NotBoundary))] => (Some(*at), rest),
            items => (None, items),
        };
        if start.is_none() && end.is_none() || word.is_empty() {
            return None;
        }
        word.iter()
            .all(|node| matches!(node, Node::Literal { negated: false, .. }))
            .then_some((start, end))
    };
    let Some((start, end)) = boundaries(&arms[0]) else {
        return Node::Branch(arms);
    };
    if arms[1..]
        .iter()
        .any(|arm| boundaries(arm) != Some((start, end)))
    {
        return Node::Branch(arms);
    }
    for arm in &mut arms {
        if let Node::Concat(items) = arm {
            if start.is_some() {
                items.remove(0);
            }
            if end.is_some() {
                items.pop();
            }
        }
    }
    let mut nodes = Vec::with_capacity(3);
    nodes.extend(start.map(Node::At));
    nodes.push(Node::Branch(arms));
    nodes.extend(end.map(Node::At));
    Node::Concat(nodes)
}

/// Builds the item of an anchor or a boundary.
fn at(place: At) -> Item {
    Item {
        node: Node::At(place),
        width: Width::ZERO,
        kind: ItemKind::At,
    }
}

/// Builds the item of one code point.
fn literal(code: u32, scope: Scope) -> Item {
    Item {
        node: Node::Literal {
            code,
            negated: false,
            ignore_case: scope.ignore_case,
        },
        width: Width::ONE,
        kind: ItemKind::Other,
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

/// Returns the control character an escape letter names, or the backslash.
/// `\b` is one only where no boundary is read, and those places read it
/// first.
fn control(escaped: char) -> Option<char> {
    match escaped {
        'a' => Some('\x07'),
        'f' => Some('\x0C'),
        'n' => Some('\n'),
        'r' => Some('\r'),
        't' => Some('\t'),
        'v' => Some('\x0B'),
        '\\' => Some('\\'),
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

fn is_octal(c: char) -> bool {
    matches!(c, '0'..='7')
}

/// Returns the number that an octal digit and up to two more spell.
fn octal(first: char, rest: &str) -> u32 {
    let mut digits = String::from(first);
    digits.push_str(rest);
    u32::from_str_radix(&digits, 8).expect("three octal digits should be a number")
}

/// Reads a repeat count, which may not reach [`MAX_REPEAT`].
fn count(digits: &str) -> Result<u32, CompileError> {
    let number = int(digits).map_err(CompileError::Digits)?;
    match u32::try_from(number) {
        Ok(number) if number < MAX_REPEAT => Ok(number),
        _ => Err(CompileError::Invalid {
            message: String::from("the repetition number is too large"),
            position: None,
            line_column: None,
        }),
    }
}

/// Reads a run of ASCII digits as Python's `int` reads it, before any check
/// of the number: `Err` holds how many digits a run of more than
/// [`INT_MAX_STR_DIGITS`] has, which `int` refuses with a `ValueError`, and a
/// number past `u64` reads as `u64::MAX`, which every check refuses.
fn int(digits: &str) -> Result<u64, usize> {
    if digits.len() > INT_MAX_STR_DIGITS {
        return Err(digits.len());
    }
    Ok(digits.parse::<u64>().unwrap_or(u64::MAX))
}

/// Returns the line and the column Python names for the place `position`, a
/// count of code points, in `text`: only where the text holds a newline.
fn line_column(text: &str, position: usize) -> Option<LineColumn> {
    if !text.contains('\n') {
        return None;
    }
    let mut place = LineColumn { line: 1, column: 1 };
    for c in text.chars().take(position) {
        if c == '\n' {
            place = LineColumn {
                line: place.line + 1,
                column: 1,
            };
        } else {
            place.column += 1;
        }
    }
    Some(place)
}

/// Words Python's error for a token that is no flag where one is read.
fn flag_error(token: Token, expected: &str) -> String {
    match token {
        Token::Char(c) if unicode::ALPHA.contains(c) => String::from("unknown flag"),
        _ => format!("missing {expected}"),
    }
}
