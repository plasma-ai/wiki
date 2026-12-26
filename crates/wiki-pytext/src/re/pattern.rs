//! Compiling, matching and replacing regular expressions.

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::ops::Range;

use crate::re::Parsed;
use crate::re::SearchError;
use crate::re::engine::Anchor;
use crate::re::engine::Compiled;
use crate::re::engine::Engine;
use crate::re::engine::Spans;
use crate::re::parse;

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
    pub(super) compiled: Compiled,
}

impl<'a> Parsed<'a> {
    /// Returns the pattern as written, including any inline flags.
    pub fn as_str(&self) -> &'a str {
        self.text
    }

    /// Compiles the parsed pattern without reading its source a second time.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Pattern::new`].
    pub fn compile(self) -> Result<Pattern, CompileError> {
        let compiled = Compiled::new(self.tree?)?;
        Ok(Pattern {
            text: self.text.to_owned(),
            compiled,
        })
    }
}

impl Pattern {
    /// Parses `text` once so callers can show hints even if compilation fails.
    /// With `normalize_flags` and `flags.ignore_case`, the parser accepts
    /// redundant `(?i)` groups where case is already ignored.
    #[must_use]
    pub fn parse(text: &str, flags: Flags, normalize_flags: bool) -> Parsed<'_> {
        parse::parse(text, flags, normalize_flags)
    }

    /// Compiles `text` with the supplied Python regex flags.
    ///
    /// # Errors
    ///
    /// Returns [`CompileError::Invalid`] for syntax errors and
    /// [`CompileError::Unsupported`] for unsupported constructs, including
    /// named Unicode characters. [`CompileError::Native`] means the translation
    /// exceeds 100 MiB or the native engine rejected it.
    pub fn new(text: &str, flags: Flags) -> Result<Self, CompileError> {
        Self::parse(text, flags, false).compile()
    }

    /// Returns the text of the pattern.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns how many capturing groups the pattern has.
    pub fn groups(&self) -> usize {
        self.compiled.tree.groups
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
        let mut written: Option<String> = None;
        let mut last = 0;
        for matched in self.try_finditer(text) {
            let matched = matched?;
            let written = written.get_or_insert_with(|| String::with_capacity(text.len()));
            written.push_str(&text[last..matched.start()]);
            written.push_str(replace(&matched).as_ref());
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

/// A syntax error in a pattern.
#[derive(Debug, thiserror::Error)]
#[error("{}", located(.message, *.position, *.line_column))]
pub struct SyntaxError {
    /// What made the expression invalid.
    pub(super) message: String,
    /// Code-point offset for an error at a particular token.
    pub position: Option<usize>,
    /// Line and column for multiline input.
    pub(super) line_column: Option<LineColumn>,
}

/// The reason a pattern does not compile.
#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    /// The pattern has invalid syntax.
    #[error(transparent)]
    Invalid(#[from] SyntaxError),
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

/// A position in multiline input, as reported by Python's `re.error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LineColumn {
    /// The line, counted from 1.
    pub(super) line: usize,
    /// The column, counted in code points from 1.
    pub(super) column: usize,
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
        let group = self.pattern.compiled.tree.names.get(name)?;
        self.get(*group)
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
