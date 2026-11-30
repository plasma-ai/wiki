//! The patterns of the page format.
//!
//! Each item stands for one pattern text the Python tool hands to `re`, under
//! the name `parity/format_map.toml` gives the text, and finds what `re` finds
//! with it.

mod scanner;

pub use crate::patterns::scanner::CODE_SPAN;
pub use crate::patterns::scanner::CodeSpan;
pub use crate::patterns::scanner::CodeSpans;
pub use crate::patterns::scanner::ESCAPED_WIKILINK;
pub use crate::patterns::scanner::EscapedWikilink;
pub use crate::patterns::scanner::FENCE_OPEN;
pub use crate::patterns::scanner::FenceOpen;
