//! The search of a pattern in each line of a text, with a line filter.

use std::convert::Infallible;
use std::ops::Range;
use std::sync::OnceLock;

use crate::re::pattern::Engine;
use crate::re::pattern::Pattern;
use crate::re::pattern::SearchError;
use crate::re::pattern::TextFilter;

/// The exponents of the backtrack limits for the bounded rounds of a search.
const ROUND_POWERS: Range<u32> = 20..usize::BITS - 1;

/// A pattern searched for in one line at a time, as `wiki match` searches
/// each line of a page.
///
/// It answers what [`Pattern::try_is_match`] answers, through a line
/// filter: the pattern with `\b`, `\B` and each lookaround, with what it
/// holds, left out, which the automaton runs on any text. The filter
/// matches every line the pattern matches, so a line it does not match is
/// answered at its cost, and only a line it matches is searched with the
/// pattern itself. The filter reads a `$` outside the multiline flag as the
/// end of the text, so a line that ends in a newline is searched without
/// it. A pattern that holds a backreference, or none of `\b`, `\B` and the
/// lookarounds, or whose filter the automaton does not compile, is searched
/// without one.
///
/// For alternatives with gaps, a cheaper filter can reject a page or line
/// when every alternative lacks at least one of its required literal runs.
///
/// A search on the backtracking engine runs in rounds, so a caller can stop
/// it between them (see [`Self::try_is_match_checking`]).
#[derive(Debug)]
pub struct LineSearch {
    pattern: Pattern,
    filter: Option<Engine>,
    text_filter: Option<TextFilter>,
    /// One backtracking engine per limit, compiled when a search first
    /// reaches that round.
    rounds: Box<[OnceLock<Engine>]>,
}

impl LineSearch {
    /// Builds the search of `pattern`, with its line and whole-text filters
    /// where it has them.
    pub fn new(pattern: Pattern) -> Self {
        let filter = pattern.line_filter();
        let text_filter = pattern.text_filter(filter.as_ref());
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
        match filter.is_match(text) {
            Ok(false) => Some(false),
            Ok(true) | Err(_) => None,
        }
    }

    /// Returns whether every line of `text` runs on the infallible automaton,
    /// so a paths-only caller can stop at the first matching line without
    /// risking hiding a later backtracking failure.
    pub fn is_infallible_for_text(&self, text: &str) -> bool {
        self.pattern.is_automaton_for_lines(text)
    }

    /// Returns whether the pattern finds a match in `line`, as
    /// `Pattern.search` does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_is_match(&self, line: &str) -> Result<bool, SearchError> {
        let Ok(found) = self.try_is_match_checking(line, || Ok::<(), Infallible>(()));
        found
    }

    /// Returns whether the pattern finds a match in `line`, as
    /// [`Self::try_is_match`] does, calling `check` between the rounds of a
    /// search on the backtracking engine, which a single call cannot stop.
    ///
    /// Each retry starts the search over. The backtrack limit doubles
    /// each round until the final search, which has no backtrack limit.
    /// The time between checks can grow with each retry and depends on
    /// how much work the engine does between backtracks.
    ///
    /// # Errors
    ///
    /// Returns the error of `check`, which ends the search. Otherwise
    /// returns the search's result, [`SearchError`] where the backtracking
    /// engine runs out of its stack.
    pub fn try_is_match_checking<E>(
        &self,
        line: &str,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<Result<bool, SearchError>, E> {
        if let Some(TextFilter::Literals(literals)) = &self.text_filter
            && !line.ends_with('\n')
            && !literals.is_match(line)
        {
            return Ok(Ok(false));
        }
        if let Some(filter) = &self.filter
            && !line.ends_with('\n')
        {
            match filter.is_match(line) {
                Ok(true) => {}
                passed => return Ok(passed),
            }
        }
        let engine = self.pattern.search_engine(line);
        if let Engine::Automaton(_) = engine {
            return Ok(engine.is_match(line));
        }
        for (power, round) in ROUND_POWERS.zip(&self.rounds) {
            let bounded = round.get_or_init(|| self.pattern.bounded(1 << power));
            match bounded.is_match(line) {
                Err(error) if error.gave_up() => check()?,
                found => return Ok(found),
            }
        }
        Ok(engine.is_match(line))
    }
}
