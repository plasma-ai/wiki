//! The compiled pattern, and Python's operations on it.

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::sync::OnceLock;

use crate::json::INT_MAX_STR_DIGITS;
use crate::re::parse;
use crate::re::parse::Category;
use crate::re::parse::Class;
use crate::re::parse::Member;
use crate::re::parse::Node;
use crate::re::parse::Piece;
use crate::re::parse::Tree;
use crate::re::translate;
use crate::re::translate::Boundary;
use crate::re::translate::Dollar;
use crate::repr;
use crate::unicode;

/// The size, in bytes, past which a compiled native pattern is refused, or a
/// form fitted to a text is passed over for the exact one, and the size the
/// cache of its lazy automaton may grow to.
const SIZE_LIMIT: usize = 100 * (1 << 20);

/// The deepest nesting of groups the gateway compiles. One level translates
/// to as many as three native ones (a group that may be left out, of an
/// alternation, is a choice that holds the group that holds it), an
/// alternation of the whole pattern to one, and a spelled `\b` or `$` to two
/// more; the backtracking engine reads at most 63. So every pattern nested
/// this deep compiles, and one level more does not always.
const NESTING_LIMIT: usize = 20;

/// Why an operation that returns no [`SearchError`] may expect none: its
/// caller passes text no repeat runs over for long enough (see [`Pattern`],
/// Panics).
const FINISHED: &str = "the backtracking engine should finish a search of the text a caller passes";

/// The characters `re.escape` puts a backslash before.
const SPECIAL: &str = "()[]{}?*+-|^$\\.&~# \t\n\r\x0B\x0C";

/// A compiled pattern of Python's `re`, for `str` patterns.
///
/// Every operation gives what the same method of Python's pattern gives for
/// the same text, with each position as a byte offset on a character
/// boundary. No operation takes a start or an end position, since no caller
/// passes one.
///
/// A pattern runs on the automaton of the `regex` crate where it holds no
/// lookaround and no backreference, and on the backtracking engine of the
/// `fancy-regex` crate otherwise. `\b` and a `$` outside the multiline flag
/// have plain spellings for the automaton, which fit a line: `\b` where
/// every word character of the text is an ASCII one, and `$` where the text
/// holds no newline but a last one. A text they do not fit, such as a page
/// of several lines for `$` or one with a non-ASCII word character for
/// `\b`, runs on the backtracking engine, at several times the cost of
/// CPython's; so a pattern with either is run per line where it can be.
///
/// # Panics
///
/// An operation panics where the backtracking engine runs out of its stack,
/// which holds 1,000,000 places to go back to. A greedy repeat that the
/// engine runs keeps one for each round, and one more for each choice a
/// round leaves untried: `(?:(?=a)a)*` runs out at 1,000,000 rounds and
/// `(?:(?=a)a|b)*` at 500,000. Each operation has a `try_` form that
/// returns [`SearchError`] there instead: a caller whose pattern or text
/// has no such bound, such as a user's pattern or a whole page, calls it.
#[derive(Debug)]
pub struct Pattern {
    text: String,
    flags: Flags,
    tree: Tree,
    /// The compiled forms, by [`Form::slot`]. A form is compiled when a text
    /// first asks for it; `None` is a form the native engine refuses.
    forms: [OnceLock<Option<Engine>>; Form::SLOTS],
    /// The form that matches no empty text, for the step after an empty
    /// match; `None` where the pattern matches nothing but the empty text,
    /// or never does.
    advancing: Option<Engine>,
}

impl Pattern {
    /// Compiles the Python pattern `text` under `flags`, as `re.compile`
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`CompileError::Invalid`] for a pattern Python rejects with
    /// its `re` error, [`CompileError::Digits`] for one it rejects with the
    /// `ValueError` of `int`, [`CompileError::Unsupported`] for one that
    /// holds a construct outside the supported set or names a character, and
    /// [`CompileError::Native`] for one the native engine refuses.
    pub fn new(text: &str, flags: Flags) -> Result<Self, CompileError> {
        let tree = parse::parse(text, flags).tree?;
        if tree.depth > NESTING_LIMIT {
            return Err(CompileError::Unsupported {
                construct: Construct::Nesting,
            });
        }
        let pattern = Self {
            text: String::from(text),
            flags,
            advancing: advancing(&tree)?,
            tree,
            forms: [const { OnceLock::new() }; Form::SLOTS],
        };
        let engine = pattern
            .compile(Form::EXACT, SIZE_LIMIT)
            .map_err(|error| CompileError::Native(Box::new(error)))?;
        // NOTE: Every other form is compiled when it is first asked for. The
        // exact form under another anchor differs from this one only at its
        // ends, so it takes no size limit. A form fitted to a text takes this
        // one's limit and falls back to the exact form past it: the
        // backtracking engine keeps a counted repeat of a hard body as a loop,
        // where the automaton the fitted form runs on unrolls it, so the fitted
        // form can be far the larger. The cell is new, so `set` cannot fail.
        let _ = pattern.forms[Form::EXACT.slot(&pattern.tree)].set(Some(engine));
        Ok(pattern)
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
        self.tree.groups
    }

    /// Returns the number of the group named `name`.
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.tree
            .names
            .iter()
            .find_map(|(known, index)| (known == name).then_some(*index))
    }

    /// Returns each group name with the number of its group, in the order
    /// of the pattern.
    pub fn group_names(&self) -> impl Iterator<Item = (&str, usize)> {
        self.tree
            .names
            .iter()
            .map(|(name, index)| (name.as_str(), *index))
    }

    /// Returns whether [`Self::search`] finds a match in `text`.
    ///
    /// # Panics
    ///
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_is_match`] returns the error.
    pub fn is_match(&self, text: &str) -> bool {
        self.try_is_match(text).expect(FINISHED)
    }

    /// Returns whether [`Self::search`] finds a match in `text`.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_is_match(&self, text: &str) -> Result<bool, SearchError> {
        self.engine(Anchor::Search, text).is_match(text)
    }

    /// Returns the first match in `text`, as `Pattern.search` does.
    ///
    /// # Panics
    ///
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_search`] returns the error.
    pub fn search<'t>(&self, text: &'t str) -> Option<Match<'_, 't>> {
        self.try_search(text).expect(FINISHED)
    }

    /// Returns the first match in `text`, as `Pattern.search` does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_search<'t>(&self, text: &'t str) -> Result<Option<Match<'_, 't>>, SearchError> {
        self.first(Anchor::Search, text)
    }

    /// Returns the match at the start of `text`, as `Pattern.match` does.
    ///
    /// # Panics
    ///
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_match_start`] returns the error.
    pub fn match_start<'t>(&self, text: &'t str) -> Option<Match<'_, 't>> {
        self.try_match_start(text).expect(FINISHED)
    }

    /// Returns the match at the start of `text`, as `Pattern.match` does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_match_start<'t>(&self, text: &'t str) -> Result<Option<Match<'_, 't>>, SearchError> {
        self.first(Anchor::Start, text)
    }

    /// Returns the match that is the whole of `text`, as `Pattern.fullmatch`
    /// does.
    ///
    /// # Panics
    ///
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_fullmatch`] returns the error.
    pub fn fullmatch<'t>(&self, text: &'t str) -> Option<Match<'_, 't>> {
        self.try_fullmatch(text).expect(FINISHED)
    }

    /// Returns the match that is the whole of `text`, as `Pattern.fullmatch`
    /// does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_fullmatch<'t>(&self, text: &'t str) -> Result<Option<Match<'_, 't>>, SearchError> {
        self.first(Anchor::Whole, text)
    }

    /// Returns the matches in `text` from left to right, none overlapping
    /// another, as `Pattern.finditer` does.
    ///
    /// An empty match is one, also straight after another match. After an
    /// empty match the next one starts at the same place if it is not
    /// empty, and one character on otherwise.
    ///
    /// # Panics
    ///
    /// The iterator panics where the backtracking engine runs out of its
    /// stack (see the type's Panics); [`Self::try_finditer`] yields the
    /// error.
    pub fn finditer<'p, 't>(&'p self, text: &'t str) -> Matches<'p, 't> {
        Matches(self.try_finditer(text))
    }

    /// Returns the matches in `text` as [`Self::finditer`] does, each as a
    /// result: the iterator ends after a [`SearchError`], where the
    /// backtracking engine runs out of its stack.
    pub fn try_finditer<'p, 't>(&'p self, text: &'t str) -> TryMatches<'p, 't> {
        TryMatches {
            pattern: self,
            engine: self.engine(Anchor::Search, text),
            text,
            at: 0,
            must_advance: false,
            done: false,
        }
    }

    /// Returns what `Pattern.findall` lists for `text`, flattened: the text
    /// of each match of a pattern with no group, and otherwise the text of
    /// each group of each match in turn, empty for a group that took no
    /// part.
    ///
    /// For a pattern with at most one group this is Python's list. For one
    /// with more, Python's list holds a tuple for each match, and this one
    /// holds the items of those tuples in order.
    ///
    /// # Panics
    ///
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_findall`] returns the error.
    pub fn findall<'t>(&self, text: &'t str) -> Vec<&'t str> {
        self.try_findall(text).expect(FINISHED)
    }

    /// Returns what [`Self::findall`] lists for `text`.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_findall<'t>(&self, text: &'t str) -> Result<Vec<&'t str>, SearchError> {
        let mut found = Vec::new();
        for matched in self.try_finditer(text) {
            let matched = matched?;
            if self.tree.groups == 0 {
                found.push(matched.as_str());
            }
            found.extend((1..=self.tree.groups).map(|group| matched.get(group).unwrap_or("")));
        }
        Ok(found)
    }

    /// Returns the pieces of `text` between the matches, as `Pattern.split`
    /// does: after each piece but the last come the groups of the match
    /// that ended it, `None` for a group that took no part.
    ///
    /// # Panics
    ///
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_split`] returns the error.
    pub fn split<'t>(&self, text: &'t str) -> Vec<Option<&'t str>> {
        self.try_split(text).expect(FINISHED)
    }

    /// Returns the pieces of `text` that [`Self::split`] returns.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_split<'t>(&self, text: &'t str) -> Result<Vec<Option<&'t str>>, SearchError> {
        let mut pieces = Vec::new();
        let mut last = 0;
        for matched in self.try_finditer(text) {
            let matched = matched?;
            pieces.push(Some(&text[last..matched.start()]));
            pieces.extend((1..=self.tree.groups).map(|group| matched.get(group)));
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
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_sub`] returns the error.
    pub fn sub<'t>(&self, replacement: &Replacement, text: &'t str) -> Cow<'t, str> {
        self.try_sub(replacement, text).expect(FINISHED)
    }

    /// Returns `text` with each match replaced by `replacement`, as
    /// [`Self::sub`] does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_sub<'t>(
        &self,
        replacement: &Replacement,
        text: &'t str,
    ) -> Result<Cow<'t, str>, SearchError> {
        self.try_sub_with(text, |matched| {
            let mut written = String::new();
            for piece in &replacement.pieces {
                match piece {
                    Piece::Text(text) => written.push_str(text),
                    Piece::Group(group) => written.push_str(matched.get(*group).unwrap_or("")),
                }
            }
            written
        })
    }

    /// Returns `text` with each match replaced by what `replace` returns for
    /// it, as `Pattern.sub` does with a function.
    ///
    /// # Panics
    ///
    /// Panics where the backtracking engine runs out of its stack (see the
    /// type's Panics); [`Self::try_sub_with`] returns the error.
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
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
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
            .engine(anchor, text)
            .search(text, 0, self.tree.groups, anchor)?;
        Ok(found.map(|spans| Match {
            pattern: self,
            text,
            spans,
        }))
    }

    /// Returns the compiled form that reads `text` as Python does: the one
    /// that fits the text where the native engine compiles it, and the one
    /// for any text otherwise.
    fn engine(&self, anchor: Anchor, text: &str) -> &Engine {
        let fitted = Form {
            anchor,
            ..self.fit(text)
        };
        let exact = Form {
            anchor,
            ..Form::EXACT
        };
        [fitted, exact]
            .into_iter()
            .find_map(|form| {
                let size_limit = if form == exact {
                    usize::MAX
                } else {
                    SIZE_LIMIT
                };
                self.forms[form.slot(&self.tree)]
                    .get_or_init(|| self.compile(form, size_limit).ok())
                    .as_ref()
            })
            .expect("every form of a pattern should compile once its largest form has")
    }

    /// Returns the spellings of `\b` and `$` that read `text` as Python
    /// does and need no lookaround, where there are such.
    fn fit(&self, text: &str) -> Form {
        let uses = self.tree.uses;
        if uses.backtracking {
            return Form::EXACT;
        }
        let mut form = Form::EXACT;
        if uses.boundary {
            let ascii_words = text.is_ascii()
                || text
                    .chars()
                    .all(|c| c.is_ascii() || !unicode::ALNUM.contains(c));
            if !ascii_words {
                return Form::EXACT;
            }
            form.boundary = Boundary::Ascii;
        }
        if uses.dollar {
            form.dollar = match text.strip_suffix('\n') {
                None => Dollar::End,
                Some(rest) if !rest.contains('\n') => Dollar::Line,
                Some(_) => return Form::EXACT,
            };
        }
        form
    }

    /// Returns the line filter of the pattern: the pattern with `\b`, `\B`
    /// and each lookaround left out, compiled on the automaton. It matches
    /// every text that does not end in a newline and that the pattern
    /// matches. `None` where the pattern holds a backreference, which the
    /// automaton cannot run, or neither `\b`, `\B` nor a lookaround, where
    /// the filter would be the pattern itself, or the automaton does not
    /// compile the filter.
    pub(super) fn line_filter(&self) -> Option<Engine> {
        let uses = self.tree.uses;
        if uses.backreference || !(uses.boundary || uses.backtracking) {
            return None;
        }
        compile(
            &translate::filter(&self.tree),
            Native::Automaton,
            SIZE_LIMIT,
        )
        .ok()
    }

    /// Returns a whole-text prefilter compiled on the automaton: every
    /// zero-width assertion (anchors, word boundaries and lookarounds) is
    /// left out, so any text holding a matching line matches the filter.
    /// `None` where the pattern holds a backreference, matches the empty
    /// text after stripping assertions, or the automaton does not compile it.
    pub(super) fn text_filter(&self) -> Option<Engine> {
        if self.tree.uses.backreference {
            return None;
        }
        let engine = compile(
            &translate::text_filter(&self.tree),
            Native::Automaton,
            SIZE_LIMIT,
        )
        .ok()?;
        if engine.is_match("").unwrap_or(true) {
            return None;
        }
        Some(engine)
    }

    /// Returns whether [`Self::text_filter`] decides whole-body line matching
    /// exactly: the pattern contains no zero-width assertions, no
    /// backreferences, matches at least one character, and can never match any
    /// Python line-break character.
    pub(super) fn is_exact_single_line_text_filter(&self) -> bool {
        let uses = self.tree.uses;
        if uses.backtracking || uses.backreference || uses.boundary || uses.dollar {
            return false;
        }
        self.tree.width.lo > 0 && node_is_single_line_pure(&self.tree.root)
    }

    /// Returns whether every line yielded by `split_lines(text)` runs on the
    /// infallible automaton engine (so early exit after the first hit cannot
    /// hide a later backtracking failure).
    pub(super) fn is_automaton_for_lines(&self, text: &str) -> bool {
        let uses = self.tree.uses;
        if uses.backtracking {
            return false;
        }
        if uses.boundary && !text.is_ascii() {
            return false;
        }
        let sample = if text.is_ascii() { "a" } else { "\u{00e9}" };
        matches!(self.search_engine(sample), Engine::Automaton(_))
    }

    /// Returns the compiled form a search of `text` runs. One on the
    /// backtracking engine is the form for any text, the one
    /// [`Self::bounded`] compiles: a form fitted to a text runs on the
    /// automaton, since a pattern with a lookaround or a backreference is
    /// fitted to no text.
    pub(super) fn search_engine(&self, text: &str) -> &Engine {
        self.engine(Anchor::Search, text)
    }

    /// Compiles the form a search of any text runs, on the backtracking
    /// engine, which gives up a search past `backtrack_limit` backtracks.
    pub(super) fn bounded(&self, backtrack_limit: usize) -> Engine {
        let native = translate::translate(&self.tree, Form::EXACT.boundary, Form::EXACT.dollar);
        compile(
            &native,
            Native::Backtracking {
                not_empty: false,
                backtrack_limit,
            },
            SIZE_LIMIT,
        )
        .expect("the form for any text should compile again as it compiled for the pattern")
    }

    fn compile(&self, form: Form, size_limit: usize) -> Result<Engine, NativeError> {
        let native = translate::translate(&self.tree, form.boundary, form.dollar);
        if form.backtracks(&self.tree) {
            let native = match form.anchor {
                Anchor::Search | Anchor::Start => native,
                Anchor::Whole => native + r"\z",
            };
            compile(
                &native,
                Native::Backtracking {
                    not_empty: false,
                    backtrack_limit: usize::MAX,
                },
                size_limit,
            )
        } else {
            let native = match form.anchor {
                Anchor::Search => native,
                Anchor::Start => format!(r"\A{native}"),
                Anchor::Whole => format!(r"\A{native}\z"),
            };
            compile(&native, Native::Automaton, size_limit)
        }
    }
}

/// The flags of a pattern: the four of Python's that the gateway takes.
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

/// A construct of Python's patterns outside the set the gateway supports.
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
    /// `\N{...}`, whether or not Python holds the name, and whatever error
    /// the pattern holds: without a table of names the gateway cannot tell
    /// which error Python gives.
    NamedCharacter,
    /// A backreference where the ignore-case flag holds.
    IgnoreCaseBackreference,
    /// A repeat, of two times or more, of what can match the empty text.
    EmptyRepeat,
    /// Groups nested deeper than the gateway compiles.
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
    /// Python does not compile the pattern either.
    #[error("{}", located(.message, *.position, *.line_column))]
    Invalid {
        /// What Python rejects the pattern for, in the words of its `re`.
        message: String,
        /// Where in the pattern, as a count of code points, when Python
        /// names a place.
        position: Option<usize>,
        /// The line and the column of that place, which Python names where
        /// the pattern holds a newline.
        line_column: Option<LineColumn>,
    },
    /// A number of the pattern holds more digits than Python's `int` reads
    /// from a text by default, which Python's parser refuses with a
    /// `ValueError` before it checks the number: how many digits it holds.
    #[error(
        "Exceeds the limit ({INT_MAX_STR_DIGITS} digits) for integer string conversion: value has {0} digits; use sys.set_int_max_str_digits() to increase the limit"
    )]
    Digits(usize),
    /// Python compiles the pattern, and it holds a construct outside the
    /// supported set; or the pattern names a character.
    #[error("unsupported construct: {construct}")]
    Unsupported {
        /// The first such construct of the pattern.
        construct: Construct,
    },
    /// The pattern is inside the supported set, and the native engine does
    /// not compile what it translates to, such as a pattern past the size
    /// limit.
    #[error("the native engine does not compile the pattern")]
    Native(#[source] Box<dyn Error + Send + Sync>),
}

/// The reason a replacement is not one for a pattern.
#[derive(Debug, thiserror::Error)]
pub enum InvalidReplacementError {
    /// Python rejects the replacement with the error of its `re`.
    #[error("{}", located(.message, *.position, *.line_column))]
    Invalid {
        /// What Python rejects the replacement for, in the words of its
        /// `re`.
        message: String,
        /// Where in the replacement, as a count of code points, when Python
        /// names a place.
        position: Option<usize>,
        /// The line and the column of that place, which Python names where
        /// the replacement holds a newline.
        line_column: Option<LineColumn>,
    },
    /// A group number of the replacement holds more digits than Python's
    /// `int` reads from a text by default, which Python refuses with a
    /// `ValueError`: how many digits it holds.
    #[error(
        "Exceeds the limit ({INT_MAX_STR_DIGITS} digits) for integer string conversion: value has {0} digits; use sys.set_int_max_str_digits() to increase the limit"
    )]
    Digits(usize),
    /// The replacement names a group the pattern does not have, which Python
    /// rejects with an `IndexError`.
    #[error("unknown group name {}", repr::py_repr(.name))]
    UnknownGroup {
        /// The name.
        name: String,
    },
}

/// A place in a text of several lines, as Python's `re.error` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineColumn {
    /// The line, counted from 1.
    pub line: usize,
    /// The column, counted in code points from 1.
    pub column: usize,
}

/// The reason a search did not finish: the backtracking engine ran out of
/// the stack that holds the places it may go back to. Python's engine has no
/// such limit, so it answers where this one does not.
#[derive(Debug, thiserror::Error)]
#[error("the backtracking engine ran out of its stack")]
pub struct SearchError(#[source] fancy_regex::Error);

impl SearchError {
    /// Returns whether the search gave up past the backtracks its engine was
    /// compiled to take, rather than running out of its stack.
    pub(super) fn gave_up(&self) -> bool {
        matches!(
            self.0,
            fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::BacktrackLimitExceeded)
        )
    }
}

/// The reason a native engine does not compile a translated pattern.
#[derive(Debug, thiserror::Error)]
enum NativeError {
    #[error(transparent)]
    Automaton(#[from] regex::Error),
    #[error(transparent)]
    Backtracking(#[from] fancy_regex::Error),
}

/// Where a match of a form may lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    /// Anywhere.
    Search,
    /// At the start of the text.
    Start,
    /// Over the whole text.
    Whole,
}

/// One way to spell a pattern natively. The spellings read the same text
/// alike wherever both read it as Python does, and differ in the texts they
/// do so for and in the native engine they need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Form {
    anchor: Anchor,
    boundary: Boundary,
    dollar: Dollar,
}

impl Form {
    /// The form that reads any text as Python does.
    const EXACT: Self = Self {
        anchor: Anchor::Search,
        boundary: Boundary::Spelled,
        dollar: Dollar::Spelled,
    };

    /// How many slots the forms of one pattern take.
    const SLOTS: usize = 18;

    /// Returns whether the form of `tree` needs the backtracking engine.
    fn backtracks(self, tree: &Tree) -> bool {
        tree.uses.backtracking
            || (tree.uses.boundary && self.boundary == Boundary::Spelled)
            || (tree.uses.dollar && self.dollar == Dollar::Spelled)
    }

    /// Returns the slot of the form among the forms of `tree`. The
    /// backtracking engine is anchored at the start by the search, not by
    /// the pattern, so there one compiled form serves both anchors.
    fn slot(self, tree: &Tree) -> usize {
        let anchor = match self.anchor {
            Anchor::Start if self.backtracks(tree) => 0,
            Anchor::Search => 0,
            Anchor::Start => 1,
            Anchor::Whole => 2,
        };
        let boundary = match self.boundary {
            Boundary::Ascii => 0,
            Boundary::Spelled => 1,
        };
        let dollar = match self.dollar {
            Dollar::End => 0,
            Dollar::Line => 1,
            Dollar::Spelled => 2,
        };
        (anchor * 2 + boundary) * 3 + dollar
    }
}

/// Which native engine compiles a pattern.
#[derive(Clone, Copy)]
enum Native {
    /// The automaton of the `regex` crate.
    Automaton,
    /// The backtracking engine of the `fancy-regex` crate, which under
    /// `not_empty` passes over each match of the empty text, and gives up a
    /// search past `backtrack_limit` backtracks.
    Backtracking {
        not_empty: bool,
        backtrack_limit: usize,
    },
}

/// A compiled native pattern.
#[derive(Debug)]
pub(super) enum Engine {
    Automaton(regex::Regex),
    Backtracking(fancy_regex::Regex),
}

/// The spans of one match: the whole, then each group by its number less
/// one, `None` for a group that took no part.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spans {
    whole: Range<usize>,
    groups: Vec<Option<Range<usize>>>,
}

impl Engine {
    pub(super) fn is_match(&self, text: &str) -> Result<bool, SearchError> {
        match self {
            Self::Automaton(regex) => Ok(regex.is_match(text)),
            Self::Backtracking(regex) => regex.is_match(text).map_err(SearchError),
        }
    }

    /// Returns the first match at or after the byte offset `at`, and for an
    /// anchor other than [`Anchor::Search`] only one that starts there. The
    /// automaton is anchored by its pattern, and reads the anchor from it.
    fn search(
        &self,
        text: &str,
        at: usize,
        groups: usize,
        anchor: Anchor,
    ) -> Result<Option<Spans>, SearchError> {
        match self {
            Self::Automaton(regex) if groups == 0 => {
                Ok(regex.find_at(text, at).map(|found| Spans {
                    whole: found.range(),
                    groups: Vec::new(),
                }))
            }
            Self::Automaton(regex) => {
                let mut locations = regex.capture_locations();
                let found = regex.captures_read_at(&mut locations, text, at);
                Ok(found.map(|found| Spans {
                    whole: found.range(),
                    groups: (1..=groups)
                        .map(|group| locations.get(group).map(|(start, end)| start..end))
                        .collect(),
                }))
            }
            Self::Backtracking(regex) => {
                let input = fancy_regex::RegexInput::new(text)
                    .from_pos(at)
                    .anchored(anchor != Anchor::Search);
                if groups == 0 {
                    let found = regex.find_input(input).map_err(SearchError)?;
                    return Ok(found.map(|found| Spans {
                        whole: found.range(),
                        groups: Vec::new(),
                    }));
                }
                let captures = regex.captures_input(input).map_err(SearchError)?;
                Ok(captures.and_then(|captures| {
                    Some(Spans {
                        whole: captures.get(0)?.range(),
                        groups: (1..=groups)
                            .map(|group| captures.get(group).map(|found| found.range()))
                            .collect(),
                    })
                }))
            }
        }
    }
}

/// Compiles the form of `tree` that matches no empty text, where the
/// pattern can match both the empty text and more.
fn advancing(tree: &Tree) -> Result<Option<Engine>, CompileError> {
    if tree.width.lo > 0 || tree.width.hi == 0 {
        return Ok(None);
    }
    let native = translate::translate(tree, Boundary::Spelled, Dollar::Spelled);
    match compile(
        &native,
        Native::Backtracking {
            not_empty: true,
            backtrack_limit: usize::MAX,
        },
        SIZE_LIMIT,
    ) {
        Ok(engine) => Ok(Some(engine)),
        Err(error) if never_matches(&error) => Ok(None),
        Err(error) => Err(CompileError::Native(Box::new(error))),
    }
}

/// Returns whether `error` is the backtracking engine's refusal of a pattern
/// that, kept from the empty text, matches nothing.
fn never_matches(error: &NativeError) -> bool {
    matches!(
        error,
        NativeError::Backtracking(fancy_regex::Error::CompileError(cause))
            if matches!(**cause, fancy_regex::CompileError::PatternCanNeverMatch)
    )
}

/// Compiles a native pattern. Python has no limit on backtracking, so a
/// pattern's own forms are given none; a line search gives one only to stop
/// between rounds (see [`LineSearch`](super::LineSearch)). Nor does that engine rewrite the
/// pattern before it runs it: its rewrites keep its own reading of a
/// pattern, and two of them change what a pattern matches by Python's
/// reading. One takes `(a+?)*a` for `(a+?)?a`, which matches `aa` where
/// Python's matches `aaaa`; the other takes `a{2,}b*?a*` for
/// `a{2,}(?:b+?a*)?`, which matches `aab` where Python's matches `aa`. The
/// rewrite that saves the most moves a lookahead that ends a pattern out of
/// it: without it a `$` outside the multiline flag, spelled for a text of
/// several lines, runs about a thousand times slower on such a text, so a
/// static of a crate states the text it is given.
#[expect(
    clippy::disallowed_methods,
    reason = "the gateway is where a translated pattern is compiled"
)]
fn compile(native: &str, engine: Native, size_limit: usize) -> Result<Engine, NativeError> {
    match engine {
        Native::Automaton => Ok(Engine::Automaton(
            regex::RegexBuilder::new(native)
                .size_limit(size_limit)
                .dfa_size_limit(SIZE_LIMIT)
                .build()?,
        )),
        Native::Backtracking {
            not_empty,
            backtrack_limit,
        } => Ok(Engine::Backtracking(
            fancy_regex::RegexBuilder::new(native)
                .backtrack_limit(backtrack_limit)
                .delegate_size_limit(size_limit)
                .delegate_dfa_size_limit(SIZE_LIMIT)
                .find_not_empty(not_empty)
                .optimize(false)
                .build()?,
        )),
    }
}

/// One match of a pattern in a text.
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
/// The iterator panics where the backtracking engine runs out of its stack
/// (see [`Pattern`], Panics); [`TryMatches`] yields the error.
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
    /// The byte offset the next search starts at.
    at: usize,
    /// Whether the last match was empty, so that the next one may not be an
    /// empty one at the same place.
    must_advance: bool,
    done: bool,
}

impl<'p, 't> TryMatches<'p, 't> {
    /// Returns the spans of the next match, or `None` where there is none.
    fn find(&mut self) -> Result<Option<Spans>, SearchError> {
        let groups = self.pattern.tree.groups;
        if self.must_advance {
            if let Some(engine) = &self.pattern.advancing
                && let Some(spans) = engine.search(self.text, self.at, groups, Anchor::Start)?
            {
                return Ok(Some(spans));
            }
            match self.text[self.at..].chars().next() {
                Some(c) => self.at += c.len_utf8(),
                None => return Ok(None),
            }
        }
        self.engine
            .search(self.text, self.at, groups, Anchor::Search)
    }
}

impl<'p, 't> Iterator for TryMatches<'p, 't> {
    type Item = Result<Match<'p, 't>, SearchError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let spans = match self.find() {
            Ok(Some(spans)) => spans,
            Ok(None) => {
                self.done = true;
                return None;
            }
            Err(error) => {
                self.done = true;
                return Some(Err(error));
            }
        };
        self.must_advance = spans.whole.is_empty();
        self.at = spans.whole.end;
        Some(Ok(Match {
            pattern: self.pattern,
            text: self.text,
            spans,
        }))
    }
}

/// A replacement for the matches of a pattern: text, with a reference to a
/// group where the text of that group goes.
#[derive(Debug)]
pub struct Replacement {
    pieces: Vec<Piece>,
}

impl Replacement {
    /// Reads `text` as a replacement for the matches of `pattern`, as
    /// `Pattern.sub` reads a replacement text: `\1` and `\g<1>` stand for a
    /// group by its number, `\g<name>` for one by its name, and a group
    /// that took no part in a match gives no text.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidReplacementError::Invalid`] for a text Python
    /// rejects with its `re` error, such as a reference to a group number
    /// the pattern does not have, [`InvalidReplacementError::Digits`] for a
    /// group number it rejects with the `ValueError` of `int`, and
    /// [`InvalidReplacementError::UnknownGroup`] for a name the pattern
    /// does not have.
    pub fn new(text: &str, pattern: &Pattern) -> Result<Self, InvalidReplacementError> {
        let pieces = parse::template(text, pattern.tree.groups, &pattern.tree.names)?;
        Ok(Self { pieces })
    }
}

/// Returns whether `node` can only match non-empty strings free of Python
/// line-break characters and free of zero-width assertions or backreferences.
fn node_is_single_line_pure(node: &Node) -> bool {
    match node {
        Node::Literal {
            code,
            negated: false,
            ..
        } => char::from_u32(*code).is_some_and(|ch| !unicode::LINE_BREAK.contains(ch)),
        Node::Group(inner) => node_is_single_line_pure(inner),
        Node::Concat(parts) => !parts.is_empty() && parts.iter().all(node_is_single_line_pure),
        Node::Branch(alts) => !alts.is_empty() && alts.iter().all(node_is_single_line_pure),
        Node::Repeat { min, node, .. } if *min > 0 => node_is_single_line_pure(node),
        Node::Class(Class {
            negated: false,
            members,
            ..
        }) => {
            !members.is_empty()
                && members.iter().all(|member| match *member {
                    Member::Literal(code) => {
                        char::from_u32(code).is_some_and(|ch| !unicode::LINE_BREAK.contains(ch))
                    }
                    Member::Range(start, end) => {
                        start <= end && end <= 0x10_ffff && !line_break_in_range(start, end)
                    }
                    Member::Category(Category::Digit | Category::Word | Category::NotSpace) => true,
                    Member::Category(_) => false,
                })
        }
        _ => false,
    }
}

/// Returns whether any Python `splitlines` separator falls inside `start..=end`.
fn line_break_in_range(start: u32, end: u32) -> bool {
    [
        0x000A, 0x000B, 0x000C, 0x000D, 0x001C, 0x001D, 0x001E, 0x0085, 0x2028, 0x2029,
    ]
    .into_iter()
    .any(|code| (start..=end).contains(&code))
}

/// Returns `text` with a backslash before each character a pattern reads as
/// more than itself, as `re.escape` does.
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

/// Words Python's error: the message, with the position where there is one,
/// and the line and the column where Python names them too.
fn located(message: &str, position: Option<usize>, line_column: Option<LineColumn>) -> String {
    match (position, line_column) {
        (Some(position), Some(LineColumn { line, column })) => {
            format!("{message} at position {position} (line {line}, column {column})")
        }
        (Some(position), None) => format!("{message} at position {position}"),
        (None, _) => String::from(message),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use test_case::test_case;

    use super::*;

    /// The pieces of a drawn pattern: `\b` and `$` among constructs of
    /// every other kind, and those that put a pattern on the backtracking
    /// engine whatever its text.
    const PIECES: &[&str] = &[
        "a", "é", "\\w", "\\W+", "\\b", "\\B", "$", "^", "(a|é)", "\\s*", ".", "[^a]", "(?m:$)",
        "(?=a)", "(\\w)\\1",
    ];

    /// The pieces of a text: ASCII and other word characters, and the ends of
    /// lines.
    const TEXT: &[&str] = &["a", "é", "²", "_", " ", "-", "\n", "\n\n"];

    /// Checks the engine each form of a pattern runs on: the automaton
    /// wherever the pattern holds neither a lookaround nor a backreference,
    /// and its plain spellings of `\b` and `$` fit the text.
    #[test_case("a+", "a ab", false; "no spelled construct")]
    #[test_case(r"\ba", "a ab", false; "ascii word characters")]
    #[test_case(r"\ba", "é ab", true; "a word character past ascii")]
    #[test_case(r"\ba", "² a", true; "a digit past ascii")]
    #[test_case(r"\ba", "— a", false; "a character past ascii that is no word character")]
    #[test_case("a$", "ab", false; "no newline")]
    #[test_case("a$", "ab\n", false; "one final newline")]
    #[test_case("a$", "a\nb", false; "a newline inside")]
    #[test_case("a$", "a\nb\n", true; "a newline inside and a final one")]
    #[test_case("(?m)a$", "a\nb\n", false; "dollar under multiline")]
    #[test_case("(?=a)a", "a", true; "lookahead")]
    #[test_case(r"(a)\1", "aa", true; "backreference")]
    fn a_form_runs_on_the_engine_it_needs(
        pattern: &str,
        text: &str,
        backtracks: bool,
    ) -> anyhow::Result<()> {
        let pattern = Pattern::new(pattern, Flags::default())?;
        let engine = pattern.engine(Anchor::Search, text);
        assert_eq!(matches!(engine, Engine::Backtracking(_)), backtracks);
        Ok(())
    }

    /// Checks that a form fitted to the text that is past the size limit is
    /// passed over for the exact one: the automaton unrolls a counted repeat
    /// of a word boundary or an end, which the backtracking engine keeps as a
    /// loop, so the exact form compiles under the limit and the fitted one
    /// would not.
    #[test_case(r"(?:\w{1,255}\b){1,50}"; "word boundary")]
    #[test_case(r"(?:\w{1,255}$){1,50}"; "end")]
    fn a_fitted_form_past_the_size_limit_falls_back_to_the_exact_one(
        pattern: &str,
    ) -> anyhow::Result<()> {
        let pattern = Pattern::new(pattern, Flags::default())?;
        let engine = pattern.engine(Anchor::Search, "abc");
        assert!(matches!(engine, Engine::Backtracking(_)));
        assert!(pattern.is_match("abc"));
        Ok(())
    }

    /// Checks both sides of the nesting the gateway compiles, on the pattern
    /// whose translation nests deepest for its nesting: at the limit it
    /// compiles, and runs in every form a text may ask for; one level more
    /// is refused, and its translation is one the backtracking engine does
    /// not compile, so no deeper limit would hold.
    #[test_case(r"\b"; "word boundary")]
    #[test_case("$"; "end")]
    fn the_nesting_limit_is_the_deepest_that_compiles(leaf: &str) -> anyhow::Result<()> {
        let pattern = Pattern::new(&deepest(NESTING_LIMIT, leaf), Flags::default())?;
        for text in ["y", "y\n", "é y\ny\n"] {
            for anchor in [Anchor::Search, Anchor::Start, Anchor::Whole] {
                let engine = pattern.engine(anchor, text);
                assert!(engine.search(text, 0, pattern.groups(), anchor).is_ok());
            }
        }
        let past = deepest(NESTING_LIMIT + 1, leaf);
        assert!(matches!(
            Pattern::new(&past, Flags::default()),
            Err(CompileError::Unsupported {
                construct: Construct::Nesting
            })
        ));
        let tree = parse::parse(&past, Flags::default()).tree?;
        let native = translate::translate(&tree, Boundary::Spelled, Dollar::Spelled);
        assert!(
            compile(
                &native,
                Native::Backtracking {
                    not_empty: false,
                    backtrack_limit: usize::MAX,
                },
                SIZE_LIMIT
            )
            .is_err()
        );
        Ok(())
    }

    /// Returns the pattern whose translation nests deepest for `depth`:
    /// `depth` levels of a group of an alternation that may be left out,
    /// around `leaf`, in an alternation of the whole pattern.
    fn deepest(depth: usize, leaf: &str) -> String {
        let mut text = String::from(leaf);
        for _ in 0..depth {
            text = format!("({text}|y)?");
        }
        text + "|z"
    }

    proptest! {
        /// Checks that the form a text fits finds what the form for any
        /// text finds: the same match, groups and all, from every place a
        /// search may start, and at the start and over the whole text.
        #[test]
        fn a_fitted_form_finds_what_the_exact_one_finds(
            pieces in prop::collection::vec(prop::sample::select(PIECES), 1..5),
            text in prop::collection::vec(prop::sample::select(TEXT), 0..8),
        ) {
            let text = text.concat();
            let Ok(pattern) = Pattern::new(&pieces.concat(), Flags::default()) else {
                return Ok(());
            };
            let fitted = pattern.fit(&text);
            for anchor in [Anchor::Search, Anchor::Start, Anchor::Whole] {
                let compiled = |form: Form| {
                    pattern
                        .compile(Form { anchor, ..form }, usize::MAX)
                        .map_err(|error| TestCaseError::fail(error.to_string()))
                };
                let (fitted, exact) = (compiled(fitted)?, compiled(Form::EXACT)?);
                let starts = match anchor {
                    Anchor::Search => text.char_indices().map(|(at, _)| at).chain([text.len()]).collect(),
                    Anchor::Start | Anchor::Whole => vec![0],
                };
                for at in starts {
                    let search = |engine: &Engine| {
                        engine
                            .search(&text, at, pattern.groups(), anchor)
                            .map_err(|error| TestCaseError::fail(error.to_string()))
                    };
                    prop_assert_eq!(search(&fitted)?, search(&exact)?, "from {}", at);
                }
            }
        }
    }
}
