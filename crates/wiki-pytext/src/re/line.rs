//! The search of a pattern in each line of a text, with a line filter.

use crate::re::pattern::Engine;
use crate::re::pattern::Pattern;
use crate::re::pattern::SearchError;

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
#[derive(Debug)]
pub struct LineSearch {
    pattern: Pattern,
    filter: Option<Engine>,
}

impl LineSearch {
    /// Builds the search of `pattern`, with its line filter where it has
    /// one.
    pub fn new(pattern: Pattern) -> Self {
        let filter = pattern.line_filter();
        Self { pattern, filter }
    }

    /// Returns the pattern searched for.
    pub fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// Returns whether the pattern finds a match in `line`, as
    /// `Pattern.search` does.
    ///
    /// # Errors
    ///
    /// Returns [`SearchError`] where the backtracking engine runs out of its
    /// stack.
    pub fn try_is_match(&self, line: &str) -> Result<bool, SearchError> {
        if let Some(filter) = &self.filter
            && !line.ends_with('\n')
            && !filter.is_match(line)?
        {
            return Ok(false);
        }
        self.pattern.try_is_match(line)
    }
}
