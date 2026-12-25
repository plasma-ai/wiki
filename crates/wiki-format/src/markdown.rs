//! Markdown text: the masks that blank what a check of a page must not read,
//! and the first heading of a page.
//!
//! A mask keeps the lines of the text it masks: it blanks a region to the
//! line breaks inside it, so a line a check finds in the masked text is the
//! line of the page.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::ops::Range;

use wiki_pytext::text;

use crate::patterns;

/// The heading of the first level that [`find_heading`] finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heading<'t> {
    /// The index of its line in the text, from 0.
    pub line: usize,
    /// Its text, after the `# ` that opens it.
    pub title: &'t str,
}

/// An HTML comment block encountered while reading Markdown line by line.
#[derive(Debug, Default)]
pub struct CommentBlock {
    open: bool,
}

impl CommentBlock {
    /// Checks unfenced lines by zero-based index, ignoring unfinished
    /// comments just as [`mask_comments`] does.
    pub fn for_mask(text: &str) -> impl FnMut(usize, &str) -> bool {
        // Only a block spanning several lines needs a look ahead.
        let last_close = LazyCell::new(move || {
            text.rfind("-->")
                .map_or(0, |at| text[..at].matches('\n').count())
        });
        let mut comment = Self::default();
        move |index, line| comment.visit(line) && (!comment.is_open() || index < *last_close)
    }

    /// Returns whether the comment continues onto the next line.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Reads one unfenced line and returns whether it belongs to a comment
    /// block, including its opening and closing lines.
    pub fn visit(&mut self, line: &str) -> bool {
        if !self.open {
            let start = text::lstrip_chars(line, " ");
            if line.len() - start.len() > 3 || !start.starts_with("<!--") {
                return false;
            }
        }
        // In <!--> and <!---> the opener and closer share dashes.
        self.open = !line.contains("-->");
        true
    }
}

/// Blanks the fenced code blocks and the inline code spans of `text`.
///
/// A fence is a run of three or more backticks or tildes after at most
/// three spaces, and a fence of backticks has no backtick after it on its
/// line. Every line from a fence to the fence that closes it is blanked,
/// both fences included. A block closes on a run of the fence's character at
/// least as long as the fence, after at most three spaces and with only
/// blanks after it, and a block that never closes runs to the end of the
/// text. Then each code span, from a run of backticks to the next run of the
/// same length with no blank line between them, is replaced by the line
/// breaks inside it.
pub fn mask_code(text: &str) -> Cow<'_, str> {
    // With no backtick and no run of three tildes there is no span and no
    // fence, and the text is its own mask.
    if !text.contains('`') && !text.contains("~~~") {
        return Cow::Borrowed(text);
    }
    let fenced = mask_fences(text);
    Cow::Owned(mask_spans(&fenced))
}

fn mask_fences(text: &str) -> String {
    // Keep comments intact for region directives and the comment mask.
    let mut lines = Vec::new();
    let mut fence: Option<&str> = None;
    let mut in_comment = CommentBlock::for_mask(text);
    for (index, line) in text.split('\n').enumerate() {
        if let Some(opened) = fence {
            lines.push("");
            if closes(line, opened) {
                fence = None;
            }
            continue;
        }
        if !in_comment(index, line)
            && let Some(span) = patterns::FENCE_OPEN.match_start(line)
        {
            fence = Some(&line[span]);
            lines.push("");
            continue;
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn mask_spans(fenced: &str) -> String {
    // Blank the code spans, keeping the line breaks inside each.
    let mut masked = String::with_capacity(fenced.len());
    let mut last = 0;
    for span in patterns::CODE_SPAN.finditer(fenced) {
        masked.push_str(&fenced[last..span.start]);
        masked.extend(fenced[span.clone()].matches('\n'));
        last = span.end;
    }
    masked.push_str(&fenced[last..]);
    masked
}

/// Blanks the HTML comments of `text`, from `<!--` to the next `-->`, each to
/// the line breaks inside it.
///
/// A comment that opens a region is blanked with the rest, so a caller that
/// reads the regions of a page reads them before it blanks the comments.
pub fn mask_comments(text: &str) -> Cow<'_, str> {
    patterns::HTML_COMMENT.sub_with(text, |comment| {
        "\n".repeat(comment.as_str().matches('\n').count())
    })
}

/// Maps a zero-based line and byte column in prose back to the source column.
/// Only inline code and comments shorten lines that still contain prose.
pub fn prose_columns(text: &str) -> impl Fn(usize, usize) -> usize {
    let fenced = mask_fences(text);
    let code = source_columns(&fenced, patterns::CODE_SPAN.finditer(&fenced));
    let masked = mask_spans(&fenced);
    let comments = source_columns(
        &masked,
        patterns::HTML_COMMENT.finditer(&masked).map(|m| m.range()),
    );
    move |line, column| {
        let restore = |offsets: &BTreeMap<_, _>, column| {
            let removed = offsets.range((line, 0)..=(line, column)).next_back();
            column + removed.map_or(0, |(_, &bytes)| bytes)
        };
        restore(&code, restore(&comments, column))
    }
}

/// Record a change in byte offset at each gap in a line's visible text.
fn source_columns(
    text: &str,
    hidden: impl Iterator<Item = Range<usize>>,
) -> BTreeMap<(usize, usize), usize> {
    let mut offsets = BTreeMap::new();
    let mut hidden = hidden.peekable();
    let mut start = 0;
    for (index, line) in text.split('\n').enumerate() {
        let end = start + line.len();
        let mut removed = 0;
        while let Some(span) = hidden.peek().filter(|span| span.start < end) {
            let from = start.max(span.start);
            let column = from - start - removed;
            removed += end.min(span.end) - from;
            offsets.insert((index, column), removed);
            if span.end > end {
                break;
            }
            hidden.next();
        }
        start = end + 1;
    }
    offsets
}

/// Blanks the code blocks of `text` that an indentation of four columns
/// makes, with a tab read as four columns.
///
/// A block opens on a line indented four columns or more that follows a
/// blank line or opens the text, and it runs to the next line that is not
/// blank and is indented less. Its blank lines are kept as they are. Inside
/// a list, from a line indented less than four columns that opens with a
/// list marker to the next line indented less that does not, an indented
/// line is the list's and no code: a list indents what goes on with an item
/// as far.
pub fn mask_indented_code(text: &str) -> Cow<'_, str> {
    // A text with no run of four spaces and no tab has no line indented
    // four columns.
    if !text.contains("    ") && !text.contains('\t') {
        return Cow::Borrowed(text);
    }
    let mut lines = Vec::new();
    let mut in_list = false;
    let mut in_code = false;
    let mut after_blank = true;
    for line in text.split('\n') {
        if text::strip(line).is_empty() {
            lines.push(line);
            after_blank = true;
            continue;
        }
        // A tab indents as four spaces do, so the indent is that of the
        // expanded line, whose spaces are each one byte.
        let expanded = text::expandtabs(line, 4);
        let indent = expanded.len() - text::lstrip_chars(&expanded, " ").len();
        // A line indented less closes a block and reads the list again.
        if indent < 4 {
            in_code = false;
            in_list = patterns::LIST_MARKER_LINE.match_start(&expanded).is_some();
        } else if after_blank && !in_list {
            in_code = true;
        }
        lines.push(if in_code { "" } else { line });
        after_blank = false;
    }
    Cow::Owned(lines.join("\n"))
}

/// Finds the first top-level heading outside fenced code and HTML comment
/// blocks: a line of `# ` and some text, after at most three spaces.
///
/// The fences are those of [`mask_code`], and the code spans are not
/// blanked, so a heading whose text is a code span is one.
pub fn find_heading(text: &str) -> Option<Heading<'_>> {
    let mut fence: Option<&str> = None;
    let mut comment = CommentBlock::default();
    for (index, line) in text.split('\n').enumerate() {
        if let Some(opened) = fence {
            if closes(line, opened) {
                fence = None;
            }
            continue;
        }
        // A fence inside a comment is text, as is a comment inside a fence.
        if comment.visit(line) {
            continue;
        }
        if let Some(span) = patterns::FENCE_OPEN.match_start(line) {
            fence = Some(&line[span]);
            continue;
        }
        if let Some(heading) = patterns::HEADING.match_start(line) {
            let title = heading
                .get(1)
                .expect("the text of a heading should take part in every match");
            return Some(Heading { line: index, title });
        }
    }
    None
}

/// Returns whether `line` closes the block that the fence `opened` opens: a
/// run of the fence's character at least as long as the fence.
fn closes(line: &str, opened: &str) -> bool {
    patterns::FENCE_CLOSE
        .match_start(line)
        .and_then(|close| close.get(1))
        .is_some_and(|run| run.starts_with(opened))
}
