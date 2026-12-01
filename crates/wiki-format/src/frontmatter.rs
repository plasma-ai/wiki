//! A frontmatter block as one value.

use std::ops::Range;
use std::sync::Arc;
use std::sync::OnceLock;

use wiki_pytext::text;

mod block;
mod compose;
mod grammar;
mod read;
mod resolve;
mod scalar;
mod write;

pub use crate::frontmatter::block::Block;
pub use crate::frontmatter::block::BlockIssue;
pub use crate::frontmatter::block::BlockKind;
pub use crate::frontmatter::block::Field;
pub use crate::frontmatter::block::FieldValue;
pub use crate::frontmatter::block::IssueCause;
pub use crate::frontmatter::block::KeyLine;
pub use crate::frontmatter::block::Scalar;
pub use crate::frontmatter::block::continues_a_scalar;
pub use crate::frontmatter::block::nested_too_deep;
pub use crate::frontmatter::grammar::Comments;
pub use crate::frontmatter::grammar::FlowDepth;
pub use crate::frontmatter::grammar::Nulls;
pub use crate::frontmatter::grammar::Quote;
pub use crate::frontmatter::grammar::closing_quote;
pub use crate::frontmatter::grammar::collection_text;
pub use crate::frontmatter::grammar::comment_lines;
pub use crate::frontmatter::grammar::end_line;
pub use crate::frontmatter::grammar::field_comments;
pub use crate::frontmatter::grammar::flow_close;
pub use crate::frontmatter::grammar::flow_depth;
pub use crate::frontmatter::grammar::fold_lines;
pub use crate::frontmatter::grammar::is_valueless;
pub use crate::frontmatter::grammar::key_of;
pub use crate::frontmatter::grammar::line_value;
pub use crate::frontmatter::grammar::properties;
pub use crate::frontmatter::grammar::quote_close;
pub use crate::frontmatter::grammar::uncommented;
pub use crate::frontmatter::read::LineKey;
pub use crate::frontmatter::read::ReadFieldError;
pub use crate::frontmatter::read::field_value;
pub use crate::frontmatter::read::join_lines;
pub use crate::frontmatter::resolve::ConstructError;
pub use crate::frontmatter::resolve::ScalarTag;
pub use crate::frontmatter::scalar::is_plain_safe;
pub use crate::frontmatter::scalar::quote;
pub use crate::frontmatter::scalar::short_escape;
pub use crate::frontmatter::scalar::unquote;
pub use crate::frontmatter::write::RepairError;
pub use crate::frontmatter::write::RepairOptions;
pub use crate::frontmatter::write::build_frontmatter;
pub use crate::frontmatter::write::folds_structure;
pub use crate::frontmatter::write::repair_breaks_frontmatter;

/// A frontmatter block: the text a file holds from its opening fence through
/// its closing one.
///
/// The value holds the text byte for byte and never changes. What a strict
/// reader composes from the text belongs to the value: [`Self::block`]
/// composes it once, and every clone shares the text and what was composed
/// from it. So a planner keeps a block as it read it beside every candidate
/// it derives from it, and no text is composed twice along a chain of them.
///
/// Any text is a block: the value checks nothing about it. Two blocks are
/// equal when their texts are, whatever has been read from either.
#[derive(Debug, Clone)]
pub struct Frontmatter {
    shared: Arc<Shared>,
}

/// What the clones of a block share.
#[derive(Debug)]
struct Shared {
    text: Box<str>,
    /// What a strict reader composes from the text, once it has been read.
    block: OnceLock<Block>,
}

impl Frontmatter {
    /// Wraps the text of a block, which the value keeps.
    pub fn new(text: impl Into<Box<str>>) -> Self {
        Self {
            shared: Arc::new(Shared {
                text: text.into(),
                block: OnceLock::new(),
            }),
        }
    }

    /// Returns the text of the block.
    pub fn as_str(&self) -> &str {
        &self.shared.text
    }

    /// Returns what a strict reader composes from the block.
    ///
    /// The text is composed when this is first called on the value or on
    /// any clone of it, and never again.
    pub fn block(&self) -> &Block {
        self.shared
            .block
            .get_or_init(|| Block::compose(&self.shared.text))
    }

    /// Returns the block with the bytes of `range` replaced by `text`.
    ///
    /// Every writer of a block edits through this. An edit that changes no
    /// byte returns a clone of the value, so what was composed from it is
    /// kept.
    #[must_use = "an edit returns the edited block and leaves this one as it is"]
    pub(crate) fn splice(&self, range: Range<usize>, text: &str) -> Self {
        let block = self.as_str();
        if &block[range.clone()] == text {
            return self.clone();
        }
        let mut edited = String::with_capacity(block.len() - range.len() + text.len());
        edited.push_str(&block[..range.start]);
        edited.push_str(text);
        edited.push_str(&block[range.end..]);
        Self::new(edited)
    }
}

impl PartialEq for Frontmatter {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Frontmatter {}

/// Finds the frontmatter block of a file, from its lines.
///
/// A block opens at the first line, which is `---` with any white space
/// around it, after any byte order marks. It closes at the next line that is
/// `---` at column 0, with any white space after it: an indented `---` is
/// content of a block scalar. A block that never closes is none, so the body
/// of its file is kept whole. Returns the block, its lines joined with line
/// breaks, and the block line after its closing fence, which is the count of
/// its lines and the index in `lines` of the first line of the body.
pub fn extract_frontmatter(lines: &[&str]) -> Option<(Frontmatter, usize)> {
    let first = lines.first()?;
    if text::strip(text::lstrip_chars(first, "\u{feff}")) != "---" {
        return None;
    }
    let closing = lines[1..]
        .iter()
        .position(|line| text::rstrip(line) == "---")?;
    let line_number = closing + 2;
    Some((
        Frontmatter::new(lines[..line_number].join("\n")),
        line_number,
    ))
}

#[cfg(test)]
mod tests {
    use super::Block;
    use super::Frontmatter;
    use super::RepairError;

    /// Checks that a chain of clones, and of edits that change no byte,
    /// composes its text once, that an edit that changes one composes the
    /// text it makes once more, and that a restamp composes the block it
    /// writes once, and a restamp to the stamp the block holds nothing. The
    /// count is the process's own, so this is the one test of its binary
    /// that composes a block.
    #[test]
    fn chain_of_clones_and_unchanged_edits_composes_each_text_once() -> Result<(), RepairError> {
        let before = Block::compose_count();
        let read = Frontmatter::new("---\nname: page\n---");
        let kept = read.clone();
        let rewritten = read.splice(4..8, "name");
        let untouched = rewritten.splice(0..0, "").clone();
        for block in [&read, &kept, &rewritten, &untouched] {
            assert!(block.issues().is_empty());
            assert!(!block.is_nonmapping());
        }
        assert_eq!(Block::compose_count() - before, 1);

        let edited = untouched.splice(10..14, "note");
        let edited_again = edited.splice(10..14, "note");
        assert_eq!(edited.as_str(), "---\nname: note\n---");
        for block in [&edited, &edited_again, &edited.clone(), &read] {
            assert!(!block.is_unaddressable());
        }
        assert_eq!(Block::compose_count() - before, 2);

        let restamped = edited.restamp_updated("2026-01-02")?;
        let restamped_again = restamped.restamp_updated("2026-01-02")?;
        assert_eq!(
            restamped_again.as_str(),
            "---\nname: note\nupdated: 2026-01-02\n---"
        );
        for block in [&restamped, &restamped_again, &restamped.clone(), &edited] {
            assert!(block.issues().is_empty());
        }
        assert_eq!(Block::compose_count() - before, 3);
        Ok(())
    }
}
