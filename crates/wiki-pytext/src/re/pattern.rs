//! The compiled pattern, and Python's operations on it.

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::ops::Range;

use crate::json;
use crate::re::SearchError;
use crate::re::engine::Anchor;
use crate::re::engine::Compiled;
use crate::re::engine::Engine;
use crate::re::engine::Spans;
use crate::re::parse;
use crate::re::template;
use crate::re::template::Piece;
use crate::repr;

/// The infallible operations require bounded input. See [`Pattern`].
const FINISHED: &str = "the backtracking engine should finish a search of the text a caller passes";

/// The characters `re.escape` puts a backslash before.
const SPECIAL: &str = "()[]{}?*+-|^$\\.&~# \t\n\r\x0B\x0C";

/// A compiled Python `str` pattern.
///
/// Matches report UTF-8 byte offsets on character boundaries. Each operation
/// searches the supplied text from its start, with no offset arguments.
///
/// The `regex` automaton handles patterns without lookarounds or
/// backreferences. For `\b` and `\B` it also needs every word character
/// in the input to be ASCII. A non-multiline `$` needs backtracking
/// when the text contains both an interior and a final newline. These
/// cases use the slower `fancy-regex` engine.
///
/// # Panics
///
/// Operations without a `try_` prefix panic if the backtracking engine
/// fills its stack of 1,000,000 choices. A greedy repeat saves one choice
/// per iteration plus any untried alternatives. For example, `(?:(?=a)a)*`
/// fills the stack at 1,000,000 iterations and `(?:(?=a)a|b)*` at 500,000.
/// For user-supplied patterns or unbounded input, use the corresponding
/// `try_` method to receive a [`SearchError`].
#[derive(Debug)]
pub struct Pattern {
    text: String,
    flags: Flags,
    pub(super) compiled: Compiled,
}

impl Pattern {
    /// Compiles `text` with the supplied Python regex flags.
    ///
    /// # Errors
    ///
    /// Returns [`CompileError::Invalid`] for Python syntax errors,
    /// [`CompileError::Digits`] for integers past Python's digit limit and
    /// [`CompileError::Unsupported`] for unsupported constructs, including
    /// named Unicode characters. [`CompileError::Native`] means the translation
    /// exceeds 100 MiB or the native engine rejected it.
    pub fn new(text: &str, flags: Flags) -> Result<Self, CompileError> {
        let tree = parse::parse(text, flags).tree?;
        Ok(Self {
            text: text.to_owned(),
            flags,
            compiled: Compiled::new(tree)?,
        })
    }

    /// Returns the Python text of the pattern.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns the flags the pattern was compiled under.
    pub fn flags(&self) -> Flags {
        self.flags
    }

    /// Returns how many capturing groups the pattern has.
    pub fn groups(&self) -> usize {
        self.compiled.tree.groups
    }

    /// Returns the number of the group named `name`.
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.group_names()
            .find_map(|(known, index)| (known == name).then_some(index))
    }

    /// Returns names and group numbers in the order the groups open.
    pub fn group_names(&self) -> impl Iterator<Item = (&str, usize)> {
        self.compiled
            .tree
            .names
            .iter()
            .map(|(name, index)| (name.as_str(), *index))
    }

    /// Returns whether [`Self::search`] finds a match in `text`.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_is_match`] returns the error.
    pub fn is_match(&self, text: &str) -> bool {
        self.try_is_match(text).expect(FINISHED)
    }

    /// Returns whether [`Self::search`] finds a match in `text`.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_is_match(&self, text: &str) -> Result<bool, SearchError> {
        self.compiled.engine(Anchor::Search, text).is_match(text)
    }

    /// Returns the first match in `text`, as `Pattern.search` does.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_search`] returns the error.
    pub fn search<'t>(&self, text: &'t str) -> Option<Match<'_, 't>> {
        self.try_search(text).expect(FINISHED)
    }

    /// Returns the first match in `text`, as `Pattern.search` does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_search<'t>(&self, text: &'t str) -> Result<Option<Match<'_, 't>>, SearchError> {
        self.first(Anchor::Search, text)
    }

    /// Returns the match at the start of `text`, as `Pattern.match` does.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_match_start`] returns the error.
    pub fn match_start<'t>(&self, text: &'t str) -> Option<Match<'_, 't>> {
        self.try_match_start(text).expect(FINISHED)
    }

    /// Returns the match at the start of `text`, as `Pattern.match` does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_match_start<'t>(&self, text: &'t str) -> Result<Option<Match<'_, 't>>, SearchError> {
        self.first(Anchor::Start, text)
    }

    /// Matches all of `text`, as `Pattern.fullmatch` does.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_fullmatch`] returns the error.
    pub fn fullmatch<'t>(&self, text: &'t str) -> Option<Match<'_, 't>> {
        self.try_fullmatch(text).expect(FINISHED)
    }

    /// Matches all of `text`, as `Pattern.fullmatch` does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_fullmatch<'t>(&self, text: &'t str) -> Result<Option<Match<'_, 't>>, SearchError> {
        self.first(Anchor::Whole, text)
    }

    /// Returns non-overlapping matches from left to right, as `Pattern.finditer` does.
    ///
    /// An empty match can immediately follow another match. After an empty
    /// match, the iterator tries a nonempty match at the same offset before
    /// moving forward one character.
    ///
    /// # Panics
    ///
    /// The iterator panics if the backtracking stack fills.
    /// [`Self::try_finditer`] yields the error.
    pub fn finditer<'p, 't>(&'p self, text: &'t str) -> Matches<'p, 't> {
        Matches(self.try_finditer(text))
    }

    /// Returns the matches from [`Self::finditer`], stopping after the
    /// first [`SearchError`] if the backtracking stack fills.
    pub fn try_finditer<'p, 't>(&'p self, text: &'t str) -> TryMatches<'p, 't> {
        TryMatches {
            pattern: self,
            engine: self.compiled.engine(Anchor::Search, text),
            text,
            at: Some(0),
            after_empty: false,
        }
    }

    /// Returns Python's `Pattern.findall` results as a flat list.
    ///
    /// With no groups, each entry is a whole match. Otherwise, each match
    /// contributes one entry per group in numerical order. A group that
    /// did not participate contributes an empty string.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_findall`] returns the error.
    pub fn findall<'t>(&self, text: &'t str) -> Vec<&'t str> {
        self.try_findall(text).expect(FINISHED)
    }

    /// Returns what [`Self::findall`] lists for `text`.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_findall<'t>(&self, text: &'t str) -> Result<Vec<&'t str>, SearchError> {
        let mut found = Vec::new();
        for matched in self.try_finditer(text) {
            let matched = matched?;
            if self.groups() == 0 {
                found.push(matched.as_str());
            }
            found.extend((1..=self.groups()).map(|group| matched.get(group).unwrap_or("")));
        }
        Ok(found)
    }

    /// Splits `text` at matches, as `Pattern.split` does.
    ///
    /// Each separator contributes its captured groups in order between
    /// the pieces of text. A group that did not participate gives `None`.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_split`] returns the error.
    pub fn split<'t>(&self, text: &'t str) -> Vec<Option<&'t str>> {
        self.try_split(text).expect(FINISHED)
    }

    /// Returns the pieces of `text` that [`Self::split`] returns.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_split<'t>(&self, text: &'t str) -> Result<Vec<Option<&'t str>>, SearchError> {
        let mut pieces = Vec::new();
        let mut last = 0;
        for matched in self.try_finditer(text) {
            let matched = matched?;
            pieces.push(Some(&text[last..matched.start()]));
            pieces.extend((1..=self.groups()).map(|group| matched.get(group)));
            last = matched.end();
        }
        pieces.push(Some(&text[last..]));
        Ok(pieces)
    }

    /// Returns `text` with each match replaced by `replacement`, as
    /// `Pattern.sub` does with a replacement text.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_sub`] returns the error.
    pub fn sub<'t>(&self, replacement: &Replacement, text: &'t str) -> Cow<'t, str> {
        self.try_sub(replacement, text).expect(FINISHED)
    }

    /// Returns `text` with each match replaced by `replacement`, as
    /// [`Self::sub`] does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_sub<'t>(
        &self,
        replacement: &Replacement,
        text: &'t str,
    ) -> Result<Cow<'t, str>, SearchError> {
        self.substitute(text, |written, matched| {
            for piece in &replacement.pieces {
                match piece {
                    Piece::Text(text) => written.push_str(text),
                    Piece::Group(group) => written.push_str(matched.get(*group).unwrap_or("")),
                }
            }
        })
    }

    /// Returns `text` with each match replaced by what `replace` returns for
    /// it, as `Pattern.sub` does with a function.
    ///
    /// # Panics
    ///
    /// Panics if the backtracking stack fills.
    /// [`Self::try_sub_with`] returns the error.
    pub fn sub_with<'t, R: AsRef<str>>(
        &self,
        text: &'t str,
        replace: impl FnMut(&Match<'_, 't>) -> R,
    ) -> Cow<'t, str> {
        self.try_sub_with(text, replace).expect(FINISHED)
    }

    /// Returns `text` with each match replaced by what `replace` returns for
    /// it, as [`Self::sub_with`] does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_sub_with<'t, R: AsRef<str>>(
        &self,
        text: &'t str,
        mut replace: impl FnMut(&Match<'_, 't>) -> R,
    ) -> Result<Cow<'t, str>, SearchError> {
        self.substitute(text, |written, matched| {
            written.push_str(replace(matched).as_ref());
        })
    }

    /// Both replacement forms write directly into the result. If nothing
    /// matches, return the original text without allocating.
    fn substitute<'t>(
        &self,
        text: &'t str,
        mut append: impl FnMut(&mut String, &Match<'_, 't>),
    ) -> Result<Cow<'t, str>, SearchError> {
        let mut written: Option<String> = None;
        let mut last = 0;
        for matched in self.try_finditer(text) {
            let matched = matched?;
            let written = written.get_or_insert_with(|| String::with_capacity(text.len()));
            written.push_str(&text[last..matched.start()]);
            append(written, &matched);
            last = matched.end();
        }
        Ok(match written {
            Some(mut written) => {
                written.push_str(&text[last..]);
                Cow::Owned(written)
            }
            None => Cow::Borrowed(text),
        })
    }

    fn first<'t>(
        &self,
        anchor: Anchor,
        text: &'t str,
    ) -> Result<Option<Match<'_, 't>>, SearchError> {
        let found = self
            .compiled
            .engine(anchor, text)
            .search(text, 0, self.groups(), anchor)?;
        Ok(found.map(|spans| Match {
            pattern: self,
            text,
            spans,
        }))
    }
}

/// Supported flags for Python patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flags {
    /// `re.IGNORECASE`: letters match without regard to case.
    pub ignore_case: bool,
    /// `re.MULTILINE`: `^` and `$` also match at the start and the end of
    /// each line.
    pub multiline: bool,
    /// `re.DOTALL`: the dot also matches a newline.
    pub dot_all: bool,
    /// `re.VERBOSE`: white space and comments in the pattern are skipped.
    pub verbose: bool,
}

/// A Python regex construct the native engines cannot reproduce here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Construct {
    /// `(?>...)`.
    AtomicGroup,
    /// A quantifier with `+` after it, such as `a*+`.
    PossessiveQuantifier,
    /// `(?(1)...)`.
    ConditionalGroup,
    /// The flag `a`, inline for the pattern or for a group.
    AsciiFlag,
    /// `\N{...}`. Without Python's character-name table, the parser
    /// cannot tell whether a name is valid or which error comes first.
    NamedCharacter,
    /// A backreference under the ignore-case flag.
    IgnoreCaseBackreference,
    /// A subpattern that can match empty text repeated twice or more.
    EmptyRepeat,
    /// Groups nested past the supported depth.
    Nesting,
}

impl fmt::Display for Construct {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AtomicGroup => "atomic group",
            Self::PossessiveQuantifier => "possessive quantifier",
            Self::ConditionalGroup => "conditional group",
            Self::AsciiFlag => "flag a",
            Self::NamedCharacter => "named character",
            Self::IgnoreCaseBackreference => "backreference under flag i",
            Self::EmptyRepeat => "repeat of what can match the empty text",
            Self::Nesting => "groups nested too deep",
        })
    }
}

/// The reason a pattern does not compile.
#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    /// Python rejects the pattern with a regex error.
    #[error("{}", located(.message, *.position, *.line_column))]
    Invalid {
        /// Python's error message.
        message: String,
        /// Code-point offset in the pattern, if Python specifies one.
        position: Option<usize>,
        /// Line and column for multiline input.
        line_column: Option<LineColumn>,
    },
    /// The number of digits in an integer that exceeds Python's limit.
    /// Python raises `ValueError` before checking the integer's value.
    #[error("{}", json::digit_limit_message(*.0))]
    Digits(usize),
    /// An unsupported construct or a named Unicode character.
    #[error("unsupported construct: {construct}")]
    Unsupported {
        /// The first such construct of the pattern.
        construct: Construct,
    },
    /// The pattern is inside the supported set, but its translation is too
    /// large or the native engine cannot compile it.
    #[error("the native engine does not compile the pattern")]
    Native(#[source] Box<dyn Error + Send + Sync>),
}

/// The reason a replacement template is invalid for a pattern.
#[derive(Debug, thiserror::Error)]
pub enum InvalidReplacementError {
    /// Python rejects the replacement with a regex error.
    #[error("{}", located(.message, *.position, *.line_column))]
    Invalid {
        /// Python's error message.
        message: String,
        /// Code-point offset in the replacement, if Python specifies one.
        position: Option<usize>,
        /// Line and column for multiline input.
        line_column: Option<LineColumn>,
    },
    /// The number of digits in a group number that exceeds Python's
    /// integer conversion limit, raising `ValueError`.
    #[error("{}", json::digit_limit_message(*.0))]
    Digits(usize),
    /// The replacement names a group the pattern does not have, which Python
    /// rejects with an `IndexError`.
    #[error("unknown group name {}", repr::py_repr(.name))]
    UnknownGroup {
        /// The name.
        name: String,
    },
}

/// A position in multiline input, as reported by Python's `re.error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineColumn {
    /// The line, counted from 1.
    pub line: usize,
    /// The column, counted in code points from 1.
    pub column: usize,
}

/// A regex match and its captures in the original text.
#[derive(Debug, Clone)]
pub struct Match<'p, 't> {
    pattern: &'p Pattern,
    text: &'t str,
    spans: Spans,
}

impl<'t> Match<'_, 't> {
    /// Returns the byte offset the match starts at.
    pub fn start(&self) -> usize {
        self.spans.whole.start
    }

    /// Returns the byte offset the match ends at.
    pub fn end(&self) -> usize {
        self.spans.whole.end
    }

    /// Returns the bytes of the text the match covers.
    pub fn range(&self) -> Range<usize> {
        self.spans.whole.clone()
    }

    /// Returns the matched text.
    pub fn as_str(&self) -> &'t str {
        &self.text[self.spans.whole.clone()]
    }

    /// Returns the bytes of the text that group `group` covers, group zero
    /// being the match, or `None` for a group that took no part in the
    /// match or that the pattern does not have.
    pub fn span(&self, group: usize) -> Option<Range<usize>> {
        match group.checked_sub(1) {
            None => Some(self.spans.whole.clone()),
            Some(index) => self.spans.groups.get(index)?.clone(),
        }
    }

    /// Returns the text of group `group`, group zero being the match, or
    /// `None` for a group that took no part in the match or that the
    /// pattern does not have.
    pub fn get(&self, group: usize) -> Option<&'t str> {
        Some(&self.text[self.span(group)?])
    }

    /// Returns the text of the group named `name`, or `None` for a group
    /// that took no part in the match or that the pattern does not have.
    pub fn name(&self, name: &str) -> Option<&'t str> {
        self.get(self.pattern.group_index(name)?)
    }
}

/// The matches of a pattern in a text, from left to right.
///
/// # Panics
///
/// The iterator panics if the backtracking stack fills. [`TryMatches`]
/// yields the error.
#[derive(Debug)]
#[must_use = "an iterator finds no match until it is advanced"]
pub struct Matches<'p, 't>(TryMatches<'p, 't>);

impl<'p, 't> Iterator for Matches<'p, 't> {
    type Item = Match<'p, 't>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|matched| matched.expect(FINISHED))
    }
}

/// The matches of a pattern in a text, from left to right, each as a
/// result. The iterator ends after a [`SearchError`].
#[derive(Debug)]
#[must_use = "an iterator finds no match until it is advanced"]
pub struct TryMatches<'p, 't> {
    pattern: &'p Pattern,
    engine: &'p Engine,
    text: &'t str,
    /// The next byte offset, or `None` after exhaustion or a search error.
    at: Option<usize>,
    after_empty: bool,
}

impl TryMatches<'_, '_> {
    fn next_spans(&self, mut at: usize) -> Result<Option<Spans>, SearchError> {
        let groups = self.pattern.groups();
        if self.after_empty {
            if let Some(engine) = &self.pattern.compiled.advancing
                && let Some(spans) = engine.search(self.text, at, groups, Anchor::Start)?
            {
                return Ok(Some(spans));
            }
            let Some(c) = self.text[at..].chars().next() else {
                return Ok(None);
            };
            at += c.len_utf8();
        }
        self.engine.search(self.text, at, groups, Anchor::Search)
    }
}

impl<'p, 't> Iterator for TryMatches<'p, 't> {
    type Item = Result<Match<'p, 't>, SearchError>;

    fn next(&mut self) -> Option<Self::Item> {
        let at = self.at.take()?;
        let spans = match self.next_spans(at).transpose()? {
            Ok(spans) => spans,
            Err(error) => return Some(Err(error)),
        };
        self.after_empty = spans.whole.is_empty();
        self.at = Some(spans.whole.end);
        Some(Ok(Match {
            pattern: self.pattern,
            text: self.text,
            spans,
        }))
    }
}

/// A parsed replacement template containing literal text and group references.
#[derive(Debug)]
pub struct Replacement {
    pieces: Vec<Piece>,
}

impl Replacement {
    /// Parses a replacement for `pattern` using Python's `Pattern.sub` rules.
    ///
    /// `\1` and `\g<1>` refer to a group by number, `\g<name>` by name.
    /// An unmatched group contributes an empty string.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidReplacementError::Invalid`] for invalid syntax or
    /// group numbers, [`InvalidReplacementError::Digits`] for numbers past
    /// Python's digit limit and [`InvalidReplacementError::UnknownGroup`]
    /// for a name missing from the pattern.
    pub fn new(text: &str, pattern: &Pattern) -> Result<Self, InvalidReplacementError> {
        let pieces = template::parse(text, pattern)?;
        Ok(Self { pieces })
    }
}

/// Escapes regex metacharacters in `text`, as `re.escape` does.
pub fn escape(text: &str) -> Cow<'_, str> {
    if !text.contains(|c| SPECIAL.contains(c)) {
        return Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len() + 1);
    for c in text.chars() {
        if SPECIAL.contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    Cow::Owned(escaped)
}

/// Formats Python's optional position and line information.
fn located(message: &str, position: Option<usize>, line_column: Option<LineColumn>) -> String {
    match (position, line_column) {
        (Some(position), Some(LineColumn { line, column })) => {
            format!("{message} at position {position} (line {line}, column {column})")
        }
        (Some(position), None) => format!("{message} at position {position}"),
        (None, _) => String::from(message),
    }
}
