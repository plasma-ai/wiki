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

mod parse;
mod pattern;
mod translate;

pub use parse::ParseWarning;
pub use parse::ParseWarningKind;
pub use pattern::CompileError;
pub use pattern::Construct;
pub use pattern::Flags;
pub use pattern::InvalidReplacementError;
pub use pattern::Match;
pub use pattern::Matches;
pub use pattern::Pattern;
pub use pattern::Replacement;
pub use pattern::SearchError;
pub use pattern::escape;

/// Returns the warnings Python's parser gives for the pattern `text` under
/// `flags`, in the order it gives them. A pattern that does not compile
/// gives the warnings its parse reached.
pub fn warnings(text: &str, flags: Flags) -> Vec<ParseWarning> {
    parse::parse(text, flags).warnings
}
