//! A frontmatter block as one value.

use std::sync::Arc;

use wiki_pytext::text;

mod block;
mod grammar;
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
pub use crate::frontmatter::grammar::flow_depth_bounded;
pub use crate::frontmatter::grammar::fold_lines;
pub use crate::frontmatter::grammar::is_valueless;
pub use crate::frontmatter::grammar::key_of;
pub use crate::frontmatter::grammar::line_value;
pub use crate::frontmatter::grammar::properties;
pub use crate::frontmatter::grammar::quote_close;
pub use crate::frontmatter::grammar::uncommented;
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
        Frontmatter::new(&lines[..line_number].join("\n")),
        line_number,
    ))
}
