//! Physical line and heading boundaries in the decoded page and original file.

use std::borrow::Cow;
use std::ops::Range;

use wiki_format::CommentBlock;
use wiki_format::patterns;
use wiki_pytext::codec;
use wiki_pytext::text;

use crate::evidence::SourceSpan;
use crate::temporal::extract_inline_date;

/// A heading discovered during line mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeadingRecord {
    /// 1-based line number of the heading.
    pub(crate) line_number: usize,
    /// Heading level (`1..=6`).
    level: u8,
    /// Full trimmed heading line (e.g. `## [2023-03-17] (msg 184)`).
    pub(crate) text: String,
    /// The nearest date on this heading or a parent heading.
    pub(crate) date: Option<(String, i64)>,
}

impl HeadingRecord {
    pub(crate) fn timestamp(&self) -> Option<i64> {
        self.date.as_ref().map(|(_, time)| *time)
    }
}

/// Tracks headings and their dates while walking a Markdown body.
#[derive(Debug, Default)]
pub(crate) struct HeadingTracker {
    fence: Option<(u8, usize)>,
    comment: CommentBlock,
    /// Dated ancestors, from the outermost to the innermost heading.
    dates: Vec<(u8, String, i64)>,
}

impl HeadingTracker {
    /// Returns any heading outside fenced code and HTML comment blocks.
    pub(crate) fn visit(&mut self, line_number: usize, line: &str) -> Option<HeadingRecord> {
        if let Some((marker, length)) = self.fence {
            if is_closing_fence(line, marker, length) {
                self.fence = None;
            }
            return None;
        }
        // Fences inside comments and comments inside fences are literal text.
        if self.comment.visit(line) {
            return None;
        }
        if let Some(opened) = opening_fence(line) {
            self.fence = Some(opened);
            return None;
        }
        let (level, text) = parse_atx_heading(line)?;
        // An undated subheading belongs to its parent's session.
        while self.dates.last().is_some_and(|record| record.0 >= level) {
            self.dates.pop();
        }
        if let Some((date, time)) = extract_inline_date(&text) {
            self.dates.push((level, date, time));
        }
        let date = self
            .dates
            .last()
            .map(|(_, date, time)| (date.clone(), *time));
        Some(HeadingRecord {
            line_number,
            level,
            text,
            date,
        })
    }

    fn is_in_block(&self) -> bool {
        self.fence.is_some() || self.comment.is_open()
    }
}

/// One physical line mapped between decoded LF text and raw on-disk bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineRecord {
    /// 1-based physical line number.
    pub(crate) number: usize,
    /// Start byte offset inside the decoded LF text.
    pub(crate) decoded_start: usize,
    /// End byte offset inside the decoded LF text (excluding `\n`).
    pub(crate) decoded_end: usize,
    /// Start byte offset inside the original file on disk.
    pub(crate) raw_start: u64,
    /// End byte offset inside the original file on disk (excluding line ending).
    pub(crate) raw_end: u64,
    /// Index into [`LineMap::headings`] of the enclosing heading at this line.
    enclosing_heading: Option<usize>,
    /// A speaker label may only start a turn outside frontmatter, fences and comments.
    pub(super) prose: bool,
}

/// Inclusive, zero-based indices into [`LineMap::lines`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct LineRange {
    pub(super) first: usize,
    pub(super) last: usize,
}

/// Decoded page text paired with exact original-file byte and heading maps.
#[derive(Debug, Clone)]
pub(crate) struct LineMap<'a> {
    /// Decoded UTF-8 text with CRLF and lone CR normalized to `\n`.
    pub(crate) text: Cow<'a, str>,
    /// One record per physical line. Indices start at zero and numbers at one.
    pub(crate) lines: Vec<LineRecord>,
    /// ATX headings discovered outside fenced code blocks.
    pub(crate) headings: Vec<HeadingRecord>,
}

impl<'a> LineMap<'a> {
    /// Maps normalized lines and headings to their original byte offsets.
    ///
    /// # Errors
    ///
    /// Returns the byte offset of the first invalid UTF-8 sequence on decode
    /// failure.
    pub(crate) fn from_raw_bytes(raw: &'a [u8]) -> Result<Self, usize> {
        let text = codec::read_text(raw).map_err(|error| error.valid_up_to())?;
        let (block, _) = wiki_format::split_page(&text);
        let skip = block.map_or(0, |(_, count)| count);
        let mut lines = Vec::new();
        let mut headings = Vec::new();
        let mut tracker = HeadingTracker::default();
        let mut raw_start = 0;
        let mut decoded_start = 0;

        for (idx, line) in text::split_lines(&text).enumerate() {
            let raw_end = raw_start + line.len();
            let decoded_end = decoded_start + line.len();
            // Check both sides of the line to exclude opening and closing fences.
            let prose = idx >= skip && !tracker.is_in_block();
            if idx >= skip
                && let Some(heading) = tracker.visit(idx + 1, line)
            {
                headings.push(heading);
            }
            lines.push(LineRecord {
                number: idx + 1,
                decoded_start,
                decoded_end,
                raw_start: raw_start as u64,
                raw_end: raw_end as u64,
                enclosing_heading: headings.len().checked_sub(1),
                prose: prose && !tracker.is_in_block(),
            });

            // Only CRLF consumes two raw bytes for one decoded newline.
            raw_start = raw_end + 1 + usize::from(raw[raw_end..].starts_with(b"\r\n"));
            decoded_start = decoded_end + 1;
        }
        Ok(Self {
            text,
            lines,
            headings,
        })
    }

    /// Translates the raw start of an indexed chunk to a decoded byte offset.
    ///
    /// A long line can contribute several chunks.
    pub(crate) fn decoded_offset(&self, raw: u64) -> Option<usize> {
        let index = self.lines.partition_point(|line| line.raw_start <= raw);
        let line = self.lines[index.checked_sub(1)?];
        let delta = usize::try_from(raw - line.raw_start).ok()?;
        let offset = line.decoded_start.checked_add(delta)?;
        (offset <= line.decoded_end && self.text.is_char_boundary(offset)).then_some(offset)
    }

    /// Returns the 0-based line index containing decoded byte offset `offset`.
    pub(crate) fn line_index_for_decoded_offset(&self, offset: usize) -> Option<usize> {
        self.lines
            .partition_point(|line| line.decoded_start <= offset)
            .checked_sub(1)
    }

    pub(super) fn is_blank(&self, line: usize) -> bool {
        text::strip(self.slice_lines(line, line)).is_empty()
    }

    /// Returns the decoded text slice of physical lines `first_idx..=last_idx`
    /// (0-based indices into `self.lines`).
    pub(crate) fn slice_lines(&self, first_idx: usize, last_idx: usize) -> &str {
        let start = self.lines[first_idx].decoded_start;
        let end = self.lines[last_idx].decoded_end;
        &self.text[start..end]
    }

    /// Returns the [`SourceSpan`] covering physical lines `first_idx..=last_idx`
    /// (0-based indices into `self.lines`).
    pub(crate) fn span_for_lines(&self, first_idx: usize, last_idx: usize) -> SourceSpan {
        let first = self.lines[first_idx];
        let last = self.lines[last_idx];
        SourceSpan {
            byte_start: first.raw_start,
            byte_end: last.raw_end,
            line_start: first.number,
            line_end: last.number,
        }
    }

    /// Expands a nonempty decoded field range to its complete physical lines.
    pub(crate) fn span_for_field(&self, range: Range<usize>) -> Option<SourceSpan> {
        let first = self.line_index_for_decoded_offset(range.start)?;
        let last = self.line_index_for_decoded_offset(range.end - 1)?;
        Some(self.span_for_lines(first, last))
    }

    pub(crate) fn heading_for_line(&self, index: usize) -> Option<&HeadingRecord> {
        self.headings.get(self.lines.get(index)?.enclosing_heading?)
    }

    pub(crate) fn same_section(&self, a: usize, b: usize) -> bool {
        self.lines[a].enclosing_heading == self.lines[b].enclosing_heading
    }

    /// A dated section takes precedence over the page date.
    pub(crate) fn line_date(&self, line: usize, page_date: Option<i64>) -> Option<i64> {
        self.heading_for_line(line)
            .and_then(HeadingRecord::timestamp)
            .or(page_date)
    }

    /// A section ends at the next heading, or the next peer or ancestor
    /// when child sections are included. The preamble ends at any heading.
    pub(super) fn section(
        &self,
        line: usize,
        body_start: usize,
        include_children: bool,
    ) -> LineRange {
        let (first, level, following) = match self.lines[line].enclosing_heading {
            Some(i) => {
                let current = &self.headings[i];
                (
                    current.line_number - 1,
                    current.level,
                    &self.headings[i + 1..],
                )
            }
            None => (body_start, u8::MAX, self.headings.as_slice()),
        };
        let end = following
            .iter()
            .find(|next| !include_children || next.level <= level)
            .map_or(self.lines.len(), |next| next.line_number - 1);
        LineRange {
            first,
            last: end - 1,
        }
    }
}

/// Parses an ATX Markdown heading (`^ {0,3}#{1,6}[ \t]+...`), returning its
/// level and trimmed heading line.
pub(crate) fn parse_atx_heading(line: &str) -> Option<(u8, String)> {
    let trimmed_start = line.trim_start_matches(' ');
    let leading_spaces = line.len() - trimmed_start.len();
    if leading_spaces > 3 {
        return None;
    }
    let hashes = trimmed_start
        .bytes()
        .take_while(|&byte| byte == b'#')
        .count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = &trimmed_start[hashes..];
    if !after.starts_with([' ', '\t']) {
        return None;
    }
    let content = text::strip(after);
    if content.is_empty() {
        return None;
    }
    let level = u8::try_from(hashes).expect("heading level 1..=6 fits u8");
    Some((level, format!("{} {content}", &trimmed_start[..hashes])))
}

/// Returns the marker and run length of a Markdown code fence.
pub(crate) fn opening_fence(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take(4).take_while(|&&b| b == b' ').count();
    if indent > 3 || !matches!(bytes.get(indent), Some(b'`' | b'~')) {
        return None;
    }
    // CommonMark forbids backticks in the info string of a backtick fence.
    let span = patterns::FENCE_OPEN.match_start(line)?;
    Some((line.as_bytes()[span.start], span.len()))
}

/// Detects a closing fence matching `(fence_char, fence_len)`.
pub(crate) fn is_closing_fence(line: &str, fence_char: u8, fence_len: usize) -> bool {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take(4).take_while(|&&b| b == b' ').count();
    if indent > 3 || bytes.get(indent) != Some(&fence_char) {
        return false;
    }
    patterns::FENCE_CLOSE
        .match_start(line)
        .and_then(|close| close.get(1))
        .is_some_and(|run| run.len() >= fence_len && run.as_bytes()[0] == fence_char)
}
