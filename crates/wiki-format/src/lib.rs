//! The on-disk page format of `wiki`: frontmatter, index rows and page text.
//!
//! The crate ports two modules of the Python tool, `wiki.core.format` and
//! `wiki.util.markdown`. `parity/format_map.toml` names the home of each of
//! their functions and of every pattern text the Python tool holds.

#![forbid(unsafe_code)]

mod frontmatter;
mod index;

pub use frontmatter::Block;
pub use frontmatter::BlockIssue;
pub use frontmatter::BlockKind;
pub use frontmatter::Field;
pub use frontmatter::FieldValue;
pub use frontmatter::Frontmatter;
pub use frontmatter::IssueCause;
pub use frontmatter::KeyLine;
pub use frontmatter::Scalar;
pub use frontmatter::ScalarStyle;
pub use index::Link;
pub use index::format_link;
