//! Markdown masks and heading detection.
//!
//! Each mask removes text but keeps line breaks. Use [`prose_columns`] to
//! recover byte columns where a mask shortens a line.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::ops::Range;

use wiki_pytext::text;

use crate::patterns;

/// Four columns start indented code and set the tab stops for indentation.
const CODE_INDENT: &str = "    ";

/// The first top-level heading found by [`find_heading`].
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
        if !self.open
            && (line.starts_with(CODE_INDENT) || !line.trim_start_matches(' ').starts_with("<!--"))
        {
            return false;
        }
        // In <!--> and <!---> the opener and closer share dashes.
        self.open = !line.contains("-->");
        true
    }
}

/// Blanks fenced code blocks and inline code spans, keeping line breaks.
///
/// A fence starts with at least three backticks or tildes, indented by at
/// most three spaces. A backtick opener allows no later backtick on its
/// line. A closing fence repeats the character at least as many times with
/// only blanks after it. Both fences are masked. An unclosed block runs to
/// the end of the text.
///
/// In the remaining text, equal-length runs of backticks delimit inline
/// code unless a blank line separates them.
pub fn mask_code(text: &str) -> Cow<'_, str> {
    if !text.contains('`') && !text.contains("~~~") {
        return Cow::Borrowed(text);
    }
    let fenced = mask_fences(text);
    Cow::Owned(mask_spans(&fenced))
}

fn mask_fences(text: &str) -> String {
    // Keep comments intact for region directives and the comment mask.
    block_lines(text, CommentBlock::for_mask(text))
        .map(|line| match line {
            BlockLine::Fenced => "",
            BlockLine::Comment(line) | BlockLine::Prose(line) => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

enum BlockLine<'t> {
    Fenced,
    Comment(&'t str),
    Prose(&'t str),
}

/// A comment inside a fence is literal, as is a fence inside a comment.
/// Only masking ignores unfinished comments. Heading edits protect them.
fn block_lines<'t>(
    text: &'t str,
    mut in_comment: impl FnMut(usize, &str) -> bool,
) -> impl Iterator<Item = BlockLine<'t>> {
    let mut fence: Option<&str> = None;
    text.split('\n').enumerate().map(move |(index, line)| {
        if let Some(opened) = fence {
            if patterns::FENCE_CLOSE
                .match_start(line)
                .and_then(|close| close.get(1))
                .is_some_and(|run| run.starts_with(opened))
            {
                fence = None;
            }
            BlockLine::Fenced
        } else if in_comment(index, line) {
            BlockLine::Comment(line)
        } else if let Some(span) = patterns::FENCE_OPEN.match_start(line) {
            fence = Some(&line[span]);
            BlockLine::Fenced
        } else {
            BlockLine::Prose(line)
        }
    })
}

fn mask_spans(fenced: &str) -> String {
    let mut masked = String::with_capacity(fenced.len());
    let mut last = 0;
    for span in patterns::CODE_SPAN.finditer(fenced) {
        masked.push_str(&fenced[last..span.start]);
        last = span.end;
        masked.extend(fenced[span].matches('\n'));
    }
    masked.push_str(&fenced[last..]);
    masked
}

/// Blanks HTML comments from `<!--` to the next `-->`, keeping line breaks.
///
/// Run [`crate::parse_regions`] first if needed. It reads HTML comments.
pub fn mask_comments(text: &str) -> Cow<'_, str> {
    patterns::HTML_COMMENT.sub_with(text, |comment| {
        "\n".repeat(comment.as_str().matches('\n').count())
    })
}

/// Maps a zero-based line and byte column in prose back to the source column.
///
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

/// Records the cumulative bytes removed at each gap in a visible line.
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

/// Blanks indented code blocks outside lists, with four-column tab stops.
///
/// Indentation of at least four columns starts a block after a blank line
/// or at the start of the text. Blank lines keep their original whitespace.
/// A block ends at the next nonblank line with less indentation. A list
/// marker at that level makes indented lines part of the item instead.
pub fn mask_indented_code(text: &str) -> Cow<'_, str> {
    if !text.contains(CODE_INDENT) && !text.contains('\t') {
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
        // A tab in the leading spaces reaches at least the first tab stop.
        let indented =
            line.starts_with(CODE_INDENT) || line.trim_start_matches(' ').starts_with('\t');
        if !indented {
            in_code = false;
            in_list = patterns::LIST_MARKER_LINE.match_start(line).is_some();
        } else if after_blank && !in_list {
            in_code = true;
        }
        lines.push(if in_code { "" } else { line });
        after_blank = false;
    }
    Cow::Owned(lines.join("\n"))
}

/// Finds the first top-level heading outside fenced code and HTML comments.
///
/// A heading has at most three leading spaces, `# ` and some text. The
/// fences follow [`mask_code`]. Inline code counts as heading text, and
/// unfinished comment blocks hide headings through the end of the page.
pub fn find_heading(text: &str) -> Option<Heading<'_>> {
    heading_line(text).map(|(heading, _)| heading)
}

/// Keeps the original line, including its indentation, for replacement.
pub(crate) fn heading_line(text: &str) -> Option<(Heading<'_>, &str)> {
    let mut comment = CommentBlock::default();
    let lines = block_lines(text, |_, line| comment.visit(line));
    lines.enumerate().find_map(|(index, line)| {
        let BlockLine::Prose(line) = line else {
            return None;
        };
        let heading = patterns::HEADING.match_start(line)?;
        let title = heading.get(1).expect("each heading captures its title");
        Some((Heading { line: index, title }, line))
    })
}
