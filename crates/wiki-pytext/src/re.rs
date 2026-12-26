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
mod token;
mod translate;
mod tree;

pub use crate::re::engine::SearchError;
pub use crate::re::line::LineSearch;
pub use crate::re::parse::Hints;
pub use crate::re::parse::Parsed;
pub use crate::re::pattern::CompileError;
pub use crate::re::pattern::Construct;
pub use crate::re::pattern::Flags;
pub use crate::re::pattern::Match;
pub use crate::re::pattern::Matches;
pub use crate::re::pattern::Pattern;
pub use crate::re::pattern::SyntaxError;
pub use crate::re::pattern::TryMatches;
pub use crate::re::pattern::escape;
