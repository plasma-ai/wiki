//! Per-line regex searches, whole-file filters and cancellation.

use std::convert::Infallible;
use std::ops::Range;
use std::sync::OnceLock;

use crate::re::Pattern;
use crate::re::SearchError;
use crate::re::engine;
use crate::re::engine::Anchor;
use crate::re::engine::DFA_LIMIT;
use crate::re::engine::Engine;
use crate::re::engine::SIZE_LIMIT;
use crate::re::translate;
use crate::re::translate::Assertions;
use crate::re::tree::Tree;

/// The first retry point is 2^20 backtracks. Each bounded round doubles
/// the limit. Leave the top bit clear before the final unbounded search.
const ROUND_POWERS: Range<u32> = 20..usize::BITS - 1;

/// A pattern searched one line at a time, as in `wiki match`.
///
/// A cheaper automaton can rule out a line before running the full pattern.
/// It omits word boundaries and lookarounds, and treats a non-multiline
/// `$` as the end of the text. Lines with a final newline bypass this
/// filter. So do patterns with backreferences, patterns without assertions
/// to omit and patterns whose filters exceed the compiler's limits.
///
/// For alternatives with gaps, a literal filter can reject a page or line
/// when every alternative lacks at least one of its required literal runs.
/// [`Self::try_is_match_checking`] also supports cancellation between
/// backtracking rounds.
#[derive(Debug)]
pub struct LineSearch {
    pattern: Pattern,
    filter: Option<regex::Regex>,
    text_filter: Option<TextFilter>,
    /// One backtracking engine per limit, compiled when a search first
    /// reaches that round.
    rounds: Box<[OnceLock<Engine>]>,
}

impl LineSearch {
    /// Compiles any applicable line and whole-file filters for `pattern`.
    pub fn new(pattern: Pattern) -> Self {
        let filter = line_filter(&pattern.compiled.tree);
        let text_filter = text_filter(&pattern, filter.as_ref());
        Self {
            pattern,
            filter,
            text_filter,
            rounds: ROUND_POWERS.map(|_| OnceLock::new()).collect(),
        }
    }

    /// Returns the pattern searched for.
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// Returns whether any line of `text` matches, or `None` if the caller
    /// must check the lines individually. Only `\n` ends a line, as in
    /// [`crate::text::split_lines`].
    pub fn text_match(&self, text: &str) -> Option<bool> {
        let filter = match self.text_filter.as_ref()? {
            TextFilter::Exact => return Some(self.pattern.is_match(text)),
            TextFilter::Line => self.filter.as_ref()?,
            TextFilter::Literals(filter) => return (!filter.is_match(text)).then_some(false),
            TextFilter::Candidates(filter) => filter,
        };
        (!filter.is_match(text)).then_some(false)
    }

    /// Returns whether every line uses the infallible automaton.
    ///
    /// A paths-only search can then stop at the first match without
    /// hiding a later backtracking failure.
    pub fn is_infallible_for_text(&self, text: &str) -> bool {
        is_automaton_for_lines(&self.pattern, text)
    }

    /// Returns whether `line` matches the pattern.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] if the backtracking stack fills.
    pub fn try_is_match(&self, line: &str) -> Result<bool, SearchError> {
        let Ok(found) = self.try_is_match_checking(line, || Ok::<(), Infallible>(()));
        found
    }

    /// Searches `line`, calling `check` between backtracking rounds.
    ///
    /// Each retry starts the search over. The backtrack limit doubles
    /// each round until the final search, which has no backtrack limit.
    /// A single round cannot be interrupted. Time between checks depends
    /// on how much work the engine does between backtracks.
    ///
    /// # Errors
    ///
    /// The outer result propagates any error from `check` immediately.
    /// The inner result holds [`SearchError`] if the backtracking stack fills.
    pub fn try_is_match_checking<E>(
        &self,
        line: &str,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Result<bool, SearchError>, E> {
        // The line filter spells `$` as `\z`. A final newline needs the
        // full pattern, which also accepts a match just before it.
        if !line.ends_with('\n') {
            if let Some(TextFilter::Literals(literals)) = &self.text_filter
                && !literals.is_match(line)
            {
                return Ok(Ok(false));
            }
            if let Some(filter) = &self.filter
                && !filter.is_match(line)
            {
                return Ok(Ok(false));
            }
        }
        let engine = self.pattern.compiled.engine(Anchor::Search, line);
        if let Engine::Automaton(_) = engine {
            return Ok(engine.is_match(line));
        }
        for (power, round) in ROUND_POWERS.zip(&self.rounds) {
            let bounded = round.get_or_init(|| self.pattern.compiled.bounded(1 << power));
            match bounded.is_match(line) {
                Err(error) if error.reached_backtrack_limit() => check()?,
                found => return Ok(found),
            }
        }
        Ok(engine.is_match(line))
    }
}

/// What a whole-file search can establish before checking individual lines.
#[derive(Debug)]
enum TextFilter {
    /// The pattern itself decides whether a line matches.
    Exact,
    /// Required literal runs can rule out a whole page or a single line.
    Literals(LiteralFilter),
    /// The line filter also works across newlines.
    Line,
    /// A miss rules out every line. A hit still needs a line search.
    Candidates(regex::Regex),
}

/// Before running a pattern with wide gaps, check that at least one arm
/// has all of its required literals, in any order.
#[derive(Debug)]
struct LiteralFilter {
    words: regex::RegexSet,
    arms: Vec<Range<usize>>,
}

impl LiteralFilter {
    #[expect(
        clippy::disallowed_methods,
        reason = "the filter compiles only translated literal runs"
    )]
    fn new(tree: &Tree) -> Option<Self> {
        let groups = translate::literal_groups(&tree.root)?;
        let words = regex::RegexSetBuilder::new(groups.iter().flatten())
            .size_limit(SIZE_LIMIT)
            .dfa_size_limit(DFA_LIMIT)
            .build()
            .ok()?;
        let mut arms = Vec::with_capacity(groups.len());
        let mut start = 0;
        for group in groups {
            let end = start + group.len();
            arms.push(start..end);
            start = end;
        }
        Some(Self { words, arms })
    }

    fn is_match(&self, text: &str) -> bool {
        let found = self.words.matches(text);
        self.arms
            .iter()
            .any(|arm| arm.clone().all(|i| found.matched(i)))
    }
}

/// Removing lookarounds and word boundaries can only add candidate lines.
/// Backreferences need their captures, so they cannot use this filter.
fn line_filter(tree: &Tree) -> Option<regex::Regex> {
    let uses = tree.uses;
    if uses.backreference || (uses.boundaries == 0 && !uses.lookaround) {
        return None;
    }
    let native = translate::pattern(tree, Assertions::LineFilter).ok()?;
    engine::automaton(&native, SIZE_LIMIT).ok()
}

fn text_filter(pattern: &Pattern, line_filter: Option<&regex::Regex>) -> Option<TextFilter> {
    let tree = &pattern.compiled.tree;
    let uses = tree.uses;
    if uses.backreference || tree.width.lo == 0 {
        return None;
    }
    // If a line can still report a backtracking failure, a whole-file
    // rejection must not hide it.
    if line_filter.is_none() && (uses.boundaries > 0 || !is_automaton_for_lines(pattern, "")) {
        return None;
    }
    if let Some(filter) = LiteralFilter::new(tree) {
        return Some(TextFilter::Literals(filter));
    }
    if translate::within_line(&tree.root) {
        return Some(TextFilter::Exact);
    }
    let native = translate::pattern(tree, Assertions::TextFilter).ok()?;
    if line_filter.is_some_and(|filter| filter.as_str() == native) {
        return Some(TextFilter::Line);
    }
    let filter = engine::automaton(&native, SIZE_LIMIT).ok()?;
    Some(TextFilter::Candidates(filter))
}

/// Newline-free lines use the same form as the empty string unless
/// a non-ASCII word character requires a Unicode boundary.
fn is_automaton_for_lines(pattern: &Pattern, text: &str) -> bool {
    let uses = pattern.compiled.tree.uses;
    !uses.requires_backtracking()
        && (uses.boundaries == 0 || text.is_ascii())
        && matches!(
            pattern.compiled.engine(Anchor::Search, ""),
            Engine::Automaton(_)
        )
}
