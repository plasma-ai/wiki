//! Python `re` operations for Unicode strings.
//!
//! [`Pattern`] parses CPython 3.14 syntax and translates it for `regex` or
//! `fancy-regex`. Match ranges are UTF-8 byte offsets. Diagnostics count
//! code points, as Python does.
//!
//! Supported syntax includes literals and escapes, the dot, character
//! classes, `\d`, `\w`, `\s` and `\b` and their negations, `^`, `$`, `\A`,
//! `\Z` and `\z`, capturing, non-capturing and named groups, alternation,
//! greedy and lazy quantifiers, lookahead, look-behind, backreferences,
//! and the flags `i`, `m`, `s` and `x`. Compilation rejects unsupported
//! [constructs](Construct) and patterns the native engines cannot run.

mod engine;
mod line;
mod parse;
mod pattern;
mod template;
mod token;
mod translate;
mod tree;

pub use crate::re::engine::SearchError;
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
pub use crate::re::pattern::TryMatches;
pub use crate::re::pattern::escape;

/// A class syntax warning to show once per pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// An unescaped `[[`, which opens a class whose first member is `[`.
    NestedSet,
    /// A doubled `-`, `&`, `~` or `|` inside a class, which reads as the
    /// character twice.
    SetOperation,
}

/// Returns Python's warnings in source order, including any warnings
/// before a parse error.
pub fn warnings(text: &str, flags: Flags) -> Vec<ParseWarning> {
    parse::parse(text, flags).warnings
}

/// Groups warnings from the default flags into distinct hints.
///
/// [`Hint::NestedSet`] precedes [`Hint::SetOperation`]. Syntax errors
/// preserve any hints from the part of the pattern already parsed.
///
/// # Errors
///
/// Returns [`CompileError::Digits`] before any hints when an integer
/// exceeds Python's digit limit.
pub fn hints(text: &str) -> Result<Vec<Hint>, CompileError> {
    let parsed = parse::parse(text, Flags::default());
    if let Err(error @ CompileError::Digits(_)) = parsed.tree {
        return Err(error);
    }
    let mut nested = false;
    let mut operation = false;
    for warning in parsed.warnings {
        match warning.kind {
            ParseWarningKind::NestedSet => nested = true,
            ParseWarningKind::SetDifference
            | ParseWarningKind::SetIntersection
            | ParseWarningKind::SetSymmetricDifference
            | ParseWarningKind::SetUnion => operation = true,
        }
    }
    let mut hints = Vec::new();
    if nested {
        hints.push(Hint::NestedSet);
    }
    if operation {
        hints.push(Hint::SetOperation);
    }
    Ok(hints)
}
