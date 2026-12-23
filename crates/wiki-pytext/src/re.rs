//! Python's `re` for `str` patterns: the regex gateway.
//!
//! A [`Pattern`] is compiled from the text and the flags Python's
//! `re.compile` takes, and its operations give what Python's give. The
//! pattern is read as CPython 3.14 parses it and then written out as a
//! native pattern, which the `regex` crate runs where it holds no
//! lookaround and no backreference, and the `fancy-regex` crate otherwise.
//!
//! The supported set is: literals and escapes, the dot, character classes,
//! `\d`, `\w`, `\s` and `\b` with their negations, `^`, `$`, `\A`, `\Z` and
//! `\z`, capturing, non-capturing and named groups, alternation, greedy and
//! lazy quantifiers, lookahead, look-behind, backreferences, and the flags
//! `i`, `m`, `s` and `x`. A pattern that holds a [`Construct`] outside the
//! set is refused, and so is one the native engine does not compile; a
//! pattern is never run under rules that are not Python's.

mod line;
mod parse;
mod pattern;
mod translate;

pub use crate::re::line::LineSearch;
pub use crate::re::parse::ParseWarning;
pub use crate::re::parse::ParseWarningKind;
pub use crate::re::parse::normalize_inline_ignore_case;
pub use crate::re::pattern::CompileError;
pub use crate::re::pattern::Construct;
pub use crate::re::pattern::Flags;
pub use crate::re::pattern::InvalidReplacementError;
pub use crate::re::pattern::LineColumn;
pub use crate::re::pattern::Match;
pub use crate::re::pattern::Matches;
pub use crate::re::pattern::Pattern;
pub use crate::re::pattern::Replacement;
pub use crate::re::pattern::SearchError;
pub use crate::re::pattern::TryMatches;
pub use crate::re::pattern::escape;

/// A construct of a pattern that Python's parser warns may come to mean
/// something else: what one or more of its warnings say, as a reader of the
/// pattern is told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// An unescaped `[[`, which opens a class whose first member is `[`.
    NestedSet,
    /// A doubled `-`, `&`, `~` or `|` inside a class, which reads as the
    /// character twice.
    SetOperation,
}

/// Returns the warnings Python's parser gives for the pattern `text` under
/// `flags`, in the order it gives them. A pattern that does not compile
/// gives the warnings its parse reached.
pub fn warnings(text: &str, flags: Flags) -> Vec<ParseWarning> {
    parse::parse(text, flags).warnings
}

/// Returns the hints of the warnings Python's parser gives for the pattern
/// `text` under no flag: [`Hint::NestedSet`] before [`Hint::SetOperation`],
/// each once. A pattern that does not compile gives the hints of the
/// warnings its parse reached.
///
/// # Errors
///
/// Returns [`CompileError::Digits`] for a pattern with a number longer than
/// Python's `int` reads, whose `ValueError` v1 lets through before it gives
/// any hint.
pub fn hints(text: &str) -> Result<Vec<Hint>, CompileError> {
    let parsed = parse::parse(text, Flags::default());
    if let Err(error @ CompileError::Digits(_)) = parsed.tree {
        return Err(error);
    }
    let warned: Vec<Hint> = parsed
        .warnings
        .iter()
        .map(|warning| match warning.kind {
            ParseWarningKind::NestedSet => Hint::NestedSet,
            ParseWarningKind::SetDifference
            | ParseWarningKind::SetIntersection
            | ParseWarningKind::SetSymmetricDifference
            | ParseWarningKind::SetUnion => Hint::SetOperation,
        })
        .collect();
    Ok([Hint::NestedSet, Hint::SetOperation]
        .into_iter()
        .filter(|hint| warned.contains(hint))
        .collect())
}
