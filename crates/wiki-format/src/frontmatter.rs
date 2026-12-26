//! Frontmatter source text, YAML composition and edits to whole fields.

use std::borrow::Cow;
use std::iter;
use std::ops::Range;
use std::sync::Arc;
use std::sync::OnceLock;

use wiki_pytext::text;

use crate::patterns;

mod block;
mod compose;
mod fallback;
mod grammar;
mod issue;
mod layout;
mod read;
mod resolve;
mod scalar;
mod span;
mod write;

pub use crate::frontmatter::block::Block;
pub use crate::frontmatter::block::BlockKind;
pub use crate::frontmatter::block::Field;
pub use crate::frontmatter::block::FieldValue;
pub use crate::frontmatter::block::KeyLine;
pub use crate::frontmatter::block::Scalar;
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
pub use crate::frontmatter::issue::BlockIssue;
pub use crate::frontmatter::issue::IssueCause;
pub use crate::frontmatter::issue::continues_a_scalar;
pub use crate::frontmatter::read::LineKey;
pub use crate::frontmatter::read::field_value;
pub use crate::frontmatter::read::join_lines;
pub use crate::frontmatter::resolve::ScalarTag;
pub use crate::frontmatter::scalar::quote;
pub use crate::frontmatter::scalar::short_escape;
pub use crate::frontmatter::scalar::unquote;
pub use crate::frontmatter::write::RepairOptions;
pub use crate::frontmatter::write::build_frontmatter;
pub use crate::frontmatter::write::folds_structure;
pub use crate::frontmatter::write::repair_breaks_frontmatter;

const FENCE: &str = "---";
const BYTE_ORDER_MARK: char = '\u{feff}';

/// A field was found, but its source has no complete key line.
/// This can happen when the field ends an unclosed block.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cannot find a complete key line for frontmatter field {key:?}")]
pub struct FieldError {
    /// The field being read or edited.
    pub key: String,
}

/// The original text of a frontmatter block, including both fences.
///
/// Clones share the immutable bytes and the result of [`Self::block`]. Edits
/// return a new value and keep the cached parse when no bytes change.
///
/// Construction accepts any text. Equality compares only the text.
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
    /// Byte offset of the start of each `\n`-delimited line, computed lazily
    /// once per immutable block.
    line_starts: OnceLock<Box<[usize]>>,
}

impl Frontmatter {
    /// Takes ownership of the block text without parsing it.
    pub fn new(text: impl Into<Box<str>>) -> Self {
        Self {
            shared: Arc::new(Shared {
                text: text.into(),
                block: OnceLock::new(),
                line_starts: OnceLock::new(),
            }),
        }
    }

    /// Returns the text of the block.
    pub fn as_str(&self) -> &str {
        &self.shared.text
    }

    /// Gives the line grammar the composer's view. Edit spans still refer
    /// to the original bytes.
    fn unmarked(&self) -> Cow<'_, Self> {
        match without_line_marks(self.as_str()) {
            Cow::Borrowed(_) => Cow::Borrowed(self),
            Cow::Owned(text) => Cow::Owned(Self::new(text)),
        }
    }

    /// Returns the cached byte offsets of every `\n`-separated line in this
    /// block.
    fn line_starts(&self) -> &[usize] {
        self.shared
            .line_starts
            .get_or_init(|| line_starts(self.as_str()).collect())
    }

    /// Finds the end of the fields without splitting the whole block again.
    fn end_line_index(&self) -> usize {
        let starts = self.line_starts();
        grammar::end_line_by(starts.len(), |index| {
            let end = starts
                .get(index + 1)
                .map_or(self.as_str().len(), |&next| next - 1);
            &self.as_str()[starts[index]..end]
        })
    }

    /// Returns the strict YAML parse, computing it once across all clones.
    pub fn block(&self) -> &Block {
        self.shared
            .block
            .get_or_init(|| Block::compose(&self.shared.text))
    }

    /// Returns the block with the bytes of `range` replaced by `text`.
    ///
    /// A no-op edit shares both caches with the original block.
    #[must_use = "an edit returns the edited block and leaves this one as it is"]
    fn splice(&self, range: Range<usize>, text: &str) -> Self {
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

/// Returns the frontmatter block and the index of the first body line.
///
/// The first line must contain `---` with optional surrounding whitespace
/// after any leading byte order marks. The next `---` at column zero with
/// only trailing whitespace closes the block. Indented fences can be scalar
/// content. The block includes both fences, with lines joined by `\n`.
/// Without both fences the whole file is body and this returns `None`.
pub fn extract_frontmatter(lines: &[&str]) -> Option<(Frontmatter, usize)> {
    let (line_number, _) = block_size(lines.iter().copied())?;
    Some((
        Frontmatter::new(lines[..line_number].join("\n")),
        line_number,
    ))
}

/// Returns the line and byte counts through the closing fence, excluding
/// the newline that separates it from the body.
pub(crate) fn block_size<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<(usize, usize)> {
    let first = lines.next()?;
    if !is_opening_fence(first) {
        return None;
    }
    let mut bytes = first.len();
    for (index, line) in lines.enumerate() {
        bytes += 1 + line.len();
        if is_closing_fence(line) {
            return Some((index + 2, bytes));
        }
    }
    None
}

/// Recognizes a frontmatter opener after leading byte order marks.
/// The caller chooses the line to inspect.
pub fn is_opening_fence(line: &str) -> bool {
    text::strip(line.trim_start_matches(BYTE_ORDER_MARK)) == FENCE
}

// An indented fence can be part of a block scalar.
fn is_closing_fence(line: &str) -> bool {
    text::rstrip(line) == FENCE
}

fn without_line_marks(text: &str) -> Cow<'_, str> {
    if text.contains(BYTE_ORDER_MARK) {
        patterns::LINE_BOM.sub_with(text, |_| "")
    } else {
        Cow::Borrowed(text)
    }
}

/// Byte offsets of line starts in the supplied text, including the first line.
fn line_starts(text: &str) -> impl Iterator<Item = usize> {
    let breaks = text.match_indices('\n').map(|(at, _)| at + 1);
    iter::once(0).chain(breaks)
}
