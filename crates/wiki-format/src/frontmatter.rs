//! A frontmatter block as one value.

use std::sync::Arc;

mod block;
mod resolve;
mod scalar;

pub use crate::frontmatter::block::Block;
pub use crate::frontmatter::block::BlockIssue;
pub use crate::frontmatter::block::BlockKind;
pub use crate::frontmatter::block::Field;
pub use crate::frontmatter::block::FieldValue;
pub use crate::frontmatter::block::IssueCause;
pub use crate::frontmatter::block::KeyLine;
pub use crate::frontmatter::block::Scalar;
pub use crate::frontmatter::block::ScalarStyle;
pub use crate::frontmatter::resolve::ConstructError;
pub use crate::frontmatter::resolve::ScalarTag;
pub use crate::frontmatter::scalar::is_plain_safe;
pub use crate::frontmatter::scalar::quote;
pub use crate::frontmatter::scalar::unquote;

/// A frontmatter block: the text a file holds from its opening fence through
/// its closing one.
///
/// The value holds the text byte for byte and never changes. Clones share the
/// one text, so a planner keeps a block as it read it beside every candidate
/// it derives from it.
///
/// Any text is a block: the value checks nothing about it. Two blocks are
/// equal when their texts are, whatever has been read from either.
#[derive(Debug, Clone)]
pub struct Frontmatter {
    text: Arc<str>,
}

impl Frontmatter {
    /// Wraps the text of a block.
    pub fn new(text: &str) -> Self {
        Self { text: text.into() }
    }

    /// Returns the text of the block.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl PartialEq for Frontmatter {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Frontmatter {}
