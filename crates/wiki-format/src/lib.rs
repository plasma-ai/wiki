//! The on-disk page format of `wiki`: frontmatter, index rows and page text.
//!
//! The crate ports two modules of the Python tool, `wiki.core.format` and
//! `wiki.util.markdown`. `parity/format_map.toml` names the home of each of
//! their functions and of every pattern text the Python tool holds.

#![forbid(unsafe_code)]

mod frontmatter;
mod index;
pub mod patterns;

pub use crate::frontmatter::Block;
pub use crate::frontmatter::BlockIssue;
pub use crate::frontmatter::BlockKind;
pub use crate::frontmatter::ConstructError;
pub use crate::frontmatter::Field;
pub use crate::frontmatter::FieldValue;
pub use crate::frontmatter::Frontmatter;
pub use crate::frontmatter::IssueCause;
pub use crate::frontmatter::KeyLine;
pub use crate::frontmatter::Scalar;
pub use crate::frontmatter::ScalarStyle;
pub use crate::frontmatter::ScalarTag;
pub use crate::frontmatter::is_plain_safe;
pub use crate::frontmatter::quote;
pub use crate::frontmatter::unquote;
pub use crate::index::Link;
pub use crate::index::format_link;
