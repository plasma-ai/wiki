//! The readers of a frontmatter block.

use crate::frontmatter::Frontmatter;
use crate::frontmatter::block::BlockIssue;
use crate::frontmatter::block::BlockKind;

impl Frontmatter {
    /// Returns whether the block is valid YAML that is no mapping of keys to
    /// values.
    ///
    /// A sentence or a list between the fences has no field to read or to
    /// repair, so a planner keeps such a page as it is written and reports
    /// it.
    pub fn is_nonmapping(&self) -> bool {
        self.block().kind == BlockKind::NonMapping
    }

    /// Returns whether the block is a mapping whose keys no byte-level
    /// writer can reach.
    ///
    /// A flow mapping (`{name: x}`), or a mapping indented as a whole, has
    /// no key line at column 0 for a repair to refresh, fill or reorder, so
    /// a planner keeps such a page as it is written and reports it. A reader
    /// still reads its fields through the composed block.
    pub fn is_unaddressable(&self) -> bool {
        let block = self.block();
        block.kind == BlockKind::Mapping && block.keys.is_empty()
    }

    /// Returns the findings a strict YAML reader raises on the block, in
    /// line order.
    ///
    /// A block with none is a mapping with scalar keys, each named once,
    /// that the reader accepts.
    pub fn issues(&self) -> &[BlockIssue] {
        &self.block().issues
    }
}
