//! The search of a pattern in each line of a text, with a line filter.

use std::convert::Infallible;
use std::sync::OnceLock;

use crate::re::pattern::Engine;
use crate::re::pattern::Pattern;
use crate::re::pattern::SearchError;

/// The power of two that is the count of backtracks the first round of a
/// search may take, some milliseconds of work; each later round may take
/// twice the last's.
const FIRST_ROUND: u32 = 20;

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
/// A search on the backtracking engine runs in rounds, so a caller can stop
/// it between them (see [`Self::try_is_match_checking`]).
#[derive(Debug)]
pub struct LineSearch {
    pattern: Pattern,
    filter: Option<Engine>,
    text_filter: Option<Engine>,
    /// Whether `text_filter` decides line matching on a whole body without
    /// needing per-line splitting.
    exact_text_filter: bool,
    /// The pattern's form for any text on the backtracking engine, by
    /// round: round `k` gives up past `2^(FIRST_ROUND + k)` backtracks. A
    /// round is compiled when a search first reaches it.
    rounds: Box<[OnceLock<Engine>]>,
}

impl LineSearch {
    /// Builds the search of `pattern`, with its line and whole-text filters
    /// where it has them.
    pub fn new(pattern: Pattern) -> Self {
        let filter = pattern.line_filter();
        let text_filter = pattern.text_filter();
        let exact_text_filter = text_filter.is_some() && pattern.is_exact_single_line_text_filter();
        Self {
            pattern,
            filter,
            text_filter,
            exact_text_filter,
            rounds: (FIRST_ROUND..usize::BITS - 1)
                .map(|_| OnceLock::new())
                .collect(),
        }
    }

    /// Returns the pattern searched for.
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// Returns whether `text` may hold a line the pattern matches.
    ///
    /// A `false` answer guarantees no line of `text` matches, checked by a
    /// whole-text automaton with zero-width assertions removed. A `true`
    /// answer asks the caller to test lines with
    /// [`Self::try_is_match_checking`].
    pub fn may_match_text(&self, text: &str) -> bool {
        let Some(filter) = &self.text_filter else {
            return true;
        };
        filter.is_match(text).unwrap_or(true)
    }

    /// Returns `Some(matched)` when the whole-text automaton alone proves
    /// whether any line of `text` matches (for assertion-free patterns that
    /// cannot match line breaks), or `None` when callers must inspect lines.
    pub fn exact_text_match(&self, text: &str) -> Option<bool> {
        if !self.exact_text_filter {
            return None;
        }
        self.text_filter.as_ref()?.is_match(text).ok()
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
    /// Each round gives up past twice the backtracks of the last, and the
    /// next starts over, so a search costs less than twice the round that
    /// answers, and answers as one search does. The last round gives up
    /// past none.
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
        for (power, round) in (FIRST_ROUND..).zip(&self.rounds) {
            let bounded = round.get_or_init(|| self.pattern.bounded(1 << power));
            match bounded.is_match(line) {
                Err(error) if error.gave_up() => check()?,
                found => return Ok(found),
            }
        }
        Ok(engine.is_match(line))
    }
}

#[cfg(test)]
mod tests {
    use super::LineSearch;
    use crate::re::Flags;
    use crate::re::Pattern;

    /// Checks that `may_match_text` rejects bodies that cannot match any line
    /// and never rejects a body that holds a matching line, across anchored,
    /// word-boundary, lookaround, backreference, and empty-matching patterns.
    #[test]
    fn text_prefilter_never_rejects_a_matching_line() {
        let body = "alpha beta\ngamma quarterly delta\nfoobar\n";
        let absent = "one two\nthree four\n";

        for (raw, expected_in_body, expected_in_absent) in [
            ("quarterly", true, false),
            (r"^gamma quarterly delta$", true, false),
            (r"\bquarterly\b", true, false),
            (r"foo(?=bar)", true, false),
            (r"(?<=foo)bar", true, false),
            (r"(a)\1", true, true), // backreference disables prefilter -> conservative true
            (r"^$", true, true),    // empty-matching disables prefilter -> conservative true
        ] {
            let search = LineSearch::new(
                Pattern::new(raw, Flags::default()).expect("test pattern should compile"),
            );
            assert_eq!(search.may_match_text(body), expected_in_body, "{raw}");
            assert_eq!(search.may_match_text(absent), expected_in_absent, "{raw}");
        }
    }
}
