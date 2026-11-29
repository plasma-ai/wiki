//! A frontmatter block as one value.

use std::sync::Arc;

mod block;

pub use block::Block;
pub use block::BlockIssue;
pub use block::BlockKind;
pub use block::Field;
pub use block::FieldValue;
pub use block::IssueCause;
pub use block::KeyLine;
pub use block::Scalar;
pub use block::ScalarStyle;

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

impl PartialEq for Frontmatter {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Frontmatter {}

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
