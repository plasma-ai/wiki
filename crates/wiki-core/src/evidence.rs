//! Evidence extraction, original-file source coordinates, and output budgeting
//! for rich search and contextual match results.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ops::Range;

use wiki_format::CommentBlock;
use wiki_format::patterns;
use wiki_pytext::codec;
use wiki_pytext::text;

use crate::search::MAX_SNIPPET_TOKENS;
use crate::search::SearchOptions;
use crate::temporal::PageDates;
use crate::temporal::ResolvedDate;
use crate::temporal::extract_inline_date;

mod conversation;

pub(crate) use conversation::ConversationEvidence;
pub(crate) use conversation::ConversationOptions;
pub(crate) use conversation::ConversationTerm;
pub(crate) use conversation::build_conversation_passages;

/// Original-file byte and physical-line coordinates of an evidence passage.
///
/// Byte offsets are half-open (`[byte_start, byte_end)`) against the original
/// UTF-8 file on disk (before CRLF normalization). Line numbers are 1-based
/// and inclusive (`line_start..=line_end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceSpan {
    /// Start byte offset in the original file (inclusive).
    pub byte_start: u64,
    /// End byte offset in the original file (exclusive).
    pub byte_end: u64,
    /// First physical line number (1-based, inclusive).
    pub line_start: usize,
    /// Last physical line number (1-based, inclusive).
    pub line_end: usize,
}

/// Structured page metadata surfaced alongside retrieval evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageMeta {
    /// Display title (frontmatter `title`/`name` or page stem).
    pub title: String,
    /// Normalized event date (`YYYY-MM-DD`) when present.
    pub event_date: Option<String>,
    /// Event timestamp in UTC microseconds when present.
    pub event_at: Option<i64>,
    /// Document `created` timestamp in UTC microseconds when present.
    pub created_at: Option<i64>,
    /// Document `updated` timestamp in UTC microseconds when present.
    pub updated_at: Option<i64>,
}

/// One extracted evidence passage within a matching page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    /// Source coordinates in the original file.
    pub span: SourceSpan,
    /// Nearest enclosing Markdown heading text (with leading `#` marks kept).
    pub heading: Option<String>,
    /// 1-based line number of [`Self::heading`].
    pub heading_line: Option<usize>,
    /// Event date associated with this passage (heading date, else page date).
    pub event_date: Option<String>,
    /// Event timestamp in UTC microseconds associated with this passage.
    pub event_at: Option<i64>,
    /// Passage text (verbatim lines for body passages, or field text when
    /// matched only in metadata).
    pub text: String,
    /// Byte range of the match in the displayed text, empty for context.
    pub(crate) anchor: Range<usize>,
    /// Indexed field name for a metadata match. The page index calls its
    /// heading column `"headings"`, the passage index `"heading"`.
    pub match_field: Option<String>,
    /// Speaker attribution (`"user"`, `"assistant"`, `"mixed"`, etc.) when
    /// opt-in `--conversation` turn reconstruction is enabled.
    pub role: Option<String>,
    /// Deterministic relative temporal anchors resolved against this passage's
    /// timestamp when `--resolve-dates` is enabled.
    pub resolved_dates: Vec<ResolvedDate>,
}

/// A ranked page hit carrying metadata and one or more evidence passages.
#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceHit {
    /// Page path below the wiki root, as spelled on disk.
    pub path: String,
    /// Page BM25 or the combined relevance of the best passage, comparable
    /// within one query.
    pub score: f64,
    /// Relevance in `[0.0, 1.0]`. Pages use relative BM25 and term coverage.
    /// Passages use the strongest available score before support penalties.
    pub normalized_score: f64,
    /// Page metadata.
    pub meta: PageMeta,
    /// Extracted evidence passages, best first.
    pub passages: Vec<Passage>,
}

/// A heading discovered during line mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeadingRecord {
    /// 1-based line number of the heading.
    pub(crate) line_number: usize,
    /// Heading level (`1..=6`).
    pub(crate) level: u8,
    /// Full trimmed heading line (e.g. `## [2023-03-17] (msg 184)`).
    pub(crate) text: String,
    /// The nearest date on this heading or a parent heading.
    pub(crate) date: Option<(String, i64)>,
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
        // As in wiki_format::find_heading, a fence inside a comment is
        // text, and so is a comment inside a fence.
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
    pub(crate) enclosing_heading: Option<usize>,
    /// A speaker label may only start a turn outside frontmatter, fences and comments.
    prose: bool,
}

/// Decoded page text paired with exact original-file byte and heading maps.
#[derive(Debug, Clone)]
pub(crate) struct LineMap<'a> {
    /// Decoded UTF-8 text with CRLF and lone CR normalized to `\n`.
    pub(crate) text: Cow<'a, str>,
    /// One record per physical line (0-indexed; `lines[i].number == i + 1`).
    pub(crate) lines: Vec<LineRecord>,
    /// ATX headings discovered outside fenced code blocks.
    pub(crate) headings: Vec<HeadingRecord>,
}

impl<'a> LineMap<'a> {
    /// Decodes UTF-8 `raw` bytes while preserving exact original-file byte
    /// offsets for every physical line and tracking enclosing Markdown headings.
    ///
    /// # Errors
    ///
    /// Returns the byte offset of the first invalid UTF-8 sequence on decode
    /// failure.
    pub(crate) fn from_raw_bytes(raw: &'a [u8]) -> Result<Self, usize> {
        let text = codec::read_text(raw).map_err(|error| error.start())?;
        let (block, _) = wiki_format::split_page(&text);
        let skip = block.map_or(0, |(_, count)| count);
        let mut lines = Vec::new();
        let mut headings: Vec<HeadingRecord> = Vec::new();
        let mut tracker = HeadingTracker::default();
        let mut raw_start = 0;
        let mut decoded_start = 0;

        for (idx, line) in text::split_lines(&text).enumerate() {
            let raw_end = raw_start + line.len();
            let decoded_end = decoded_start + line.len();
            let prose = idx >= skip && tracker.fence.is_none() && !tracker.comment.is_open();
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
                prose: prose && tracker.fence.is_none() && !tracker.comment.is_open(),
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

    /// Translate the raw start of an indexed chunk to a decoded byte offset.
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
        if self.lines.is_empty() {
            return None;
        }
        match self
            .lines
            .binary_search_by_key(&offset, |line| line.decoded_start)
        {
            Ok(index) => Some(index),
            Err(0) => Some(0),
            Err(index) => Some(index - 1),
        }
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

    /// Returns the enclosing heading record for 0-based line index `line_idx`.
    pub(crate) fn heading_for_line(&self, line_idx: usize) -> Option<&HeadingRecord> {
        self.lines
            .get(line_idx)
            .and_then(|line| line.enclosing_heading)
            .and_then(|idx| self.headings.get(idx))
    }

    /// Returns the lines belonging to the enclosing heading. A section can
    /// include its children unless a time filter separates dated sessions.
    fn section_bounds(
        &self,
        line_idx: usize,
        body_first_line: usize,
        children: bool,
    ) -> (usize, usize) {
        let (start, level, following) = match self.lines[line_idx].enclosing_heading {
            Some(i) => {
                let current = &self.headings[i];
                (
                    current.line_number - 1,
                    current.level,
                    &self.headings[i + 1..],
                )
            }
            None => (body_first_line, u8::MAX, self.headings.as_slice()),
        };
        let end = following
            .iter()
            .find(|next| !children || next.level <= level)
            .map_or(self.lines.len() - 1, |next| next.line_number - 2);
        (start, end)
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
    if !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let content = text::strip(after);
    if content.is_empty() {
        return None;
    }
    let level = u8::try_from(hashes).expect("heading level 1..=6 fits u8");
    Some((level, format!("{} {content}", &trimmed_start[..hashes])))
}

/// Detects an opening fenced code block (` ``` ` or `~~~`, 3+ repeated chars).
pub(crate) fn opening_fence(line: &str) -> Option<(u8, usize)> {
    // CommonMark forbids backticks in the info string of a backtick fence.
    let span = patterns::FENCE_OPEN.match_start(line)?;
    Some((line.as_bytes()[span.start], span.len()))
}

/// Detects a closing fence matching `(fence_char, fence_len)`.
pub(crate) fn is_closing_fence(line: &str, fence_char: u8, fence_len: usize) -> bool {
    patterns::FENCE_CLOSE
        .match_start(line)
        .and_then(|close| close.get(1))
        .is_some_and(|run| run.len() >= fence_len && run.as_bytes()[0] == fence_char)
}

/// FTS5 tokenizes past NUL, but `highlight()` and `snippet()` stop copying at
/// that byte. Use a one-byte separator in the index and cite the original text.
pub(crate) fn fts_text(source: &str) -> Cow<'_, str> {
    if source.contains('\0') {
        Cow::Owned(source.replace('\0', " "))
    } else {
        Cow::Borrowed(source)
    }
}

/// Chooses highlight markers absent from all the columns being highlighted.
#[must_use]
pub(crate) fn choose_sentinels(columns: &[&str]) -> (String, String) {
    for suffix in 0_u32.. {
        let start = if suffix == 0 {
            "\u{E000}\u{00AB}".to_owned()
        } else {
            format!("\u{E000}S{suffix}\u{00AB}")
        };
        let end = if suffix == 0 {
            "\u{00BB}\u{E001}".to_owned()
        } else {
            format!("\u{00BB}E{suffix}\u{E001}")
        };
        if columns
            .iter()
            .all(|text| !text.contains(&start) && !text.contains(&end))
        {
            return (start, end);
        }
    }
    unreachable!("unbounded sentinel counter should find a collision-free marker")
}

/// Extracts matched `(start, end)` byte offsets (relative to the stripped
/// original text) from an FTS5 `highlight()` string using `start_sentinel` and
/// `end_sentinel`.
#[must_use]
pub(crate) fn locate_highlighted_spans(
    highlighted: &str,
    start_sentinel: &str,
    end_sentinel: &str,
) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut cursor = 0_usize;
    let mut plain_offset = 0_usize;

    while let Some(rel_start) = highlighted[cursor..].find(start_sentinel) {
        plain_offset += rel_start;
        let content_start = cursor + rel_start + start_sentinel.len();
        let Some(rel_end) = highlighted[content_start..].find(end_sentinel) else {
            break;
        };
        let span_start = plain_offset;
        plain_offset += rel_end;
        let span_end = plain_offset;
        spans.push((span_start, span_end));
        cursor = content_start + rel_end + end_sentinel.len();
    }
    spans
}

/// When only a few words fit, center the excerpt on the least repeated
/// match. A frequent subject can otherwise displace the requested detail.
pub(crate) fn match_anchor(source: &str, matches: &[(usize, usize)]) -> Range<usize> {
    let terms = matches.iter().filter_map(|&(start, end)| {
        let span = start..end;
        Some((source.get(span.clone())?, span))
    });
    let mut counts = BTreeMap::new();
    for (term, _) in terms.clone() {
        *counts.entry(term).or_insert(0_usize) += 1;
    }
    terms
        .min_by_key(|(term, _)| counts[term])
        .map_or(0..0, |(_, span)| span)
}

/// A match from SQLite's highlighted body, in source order.
struct BodyHit {
    line: usize,
    span: Range<usize>,
    term: String,
}

/// Extracts the highest-scoring disjoint passages. Apply date bounds before
/// ranking so a later session cannot displace an eligible hit.
pub(crate) fn extract_body_passages(
    line_map: &LineMap<'_>,
    body_offset: usize,
    highlighted_body: &str,
    (start_sentinel, end_sentinel): (&str, &str),
    max_passages: usize,
    options: &SearchOptions,
    page_dates: &PageDates,
) -> Vec<Passage> {
    let Some(body_start) = line_map.line_index_for_decoded_offset(body_offset) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for (start, end) in locate_highlighted_spans(highlighted_body, start_sentinel, end_sentinel) {
        let offset = body_offset + start;
        let Some(term) = line_map.text.get(offset..body_offset + end) else {
            continue;
        };
        let Some(line) = line_map.line_index_for_decoded_offset(offset) else {
            continue;
        };
        let timestamp = line_map
            .heading_for_line(line)
            .and_then(|h| h.date.as_ref().map(|(_, time)| *time))
            .or(page_dates.event_at)
            .or(page_dates.created_at);
        if options.time.matches(timestamp) {
            hits.push(BodyHit {
                line,
                span: offset..body_offset + end,
                term: text::lower(term),
            });
        }
    }

    let tokens = options.snippet_tokens.clamp(1, MAX_SNIPPET_TOKENS) as usize;
    let windows = if options.section {
        let mut sections: Vec<_> = hits
            .iter()
            .map(|hit| line_map.section_bounds(hit.line, body_start, options.time.is_empty()))
            .collect();
        sections.dedup();
        sections
    } else {
        build_token_windows(line_map, &hits, body_start, tokens)
    };

    // Rank by distinct terms, then total hits, then the first line.
    let mut scored = Vec::with_capacity(windows.len());
    for (start, mut end) in windows {
        let first = hits.partition_point(|hit| hit.line < start);
        let after = hits.partition_point(|hit| hit.line <= end);
        // FTS5 highlights a phrase once, even across line breaks. Keep the
        // rest of the last match counted here within its section.
        let last = hits[after - 1].span.end;
        while let Some(next) = line_map.lines.get(end + 1)
            && next.decoded_start < last
            && next.enclosing_heading == line_map.lines[end].enclosing_heading
        {
            end += 1;
        }
        let distinct: BTreeSet<_> = hits[first..after].iter().map(|hit| &hit.term).collect();
        scored.push((
            distinct.len(),
            after - first,
            start,
            end,
            hits[first].span.clone(),
        ));
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut chosen = Vec::new();
    for (_, _, start, end, span) in scored {
        if chosen.len() >= max_passages {
            break;
        }
        if chosen
            .iter()
            .any(|&(left, right, _)| start <= right && end >= left)
        {
            continue;
        }
        chosen.push((start, end, span));
    }
    chosen
        .into_iter()
        .map(|(start, end, span)| {
            let heading = line_map.heading_for_line(start);
            let (event_date, event_at) = heading.and_then(|h| h.date.as_ref()).map_or_else(
                || (page_dates.event_date.clone(), page_dates.event_at),
                |(date, time)| (Some(date.clone()), Some(*time)),
            );
            let source = line_map.slice_lines(start, end);
            let base = line_map.lines[start].decoded_start;
            let anchor = span.start - base..(span.end - base).min(source.len());
            let (text, anchor) = if options.section {
                (source.to_owned(), anchor)
            } else {
                let clip = clip_around(source, anchor, (tokens * 16).max(320));
                (clip.text, clip.anchor)
            };
            Passage {
                span: line_map.span_for_lines(start, end),
                heading: heading.map(|h| h.text.clone()),
                heading_line: heading.map(|h| h.line_number),
                event_date,
                event_at,
                text,
                anchor,
                match_field: None,
                role: None,
                resolved_dates: Vec::new(),
            }
        })
        .collect()
}

/// Builds merged line windows centered around hit lines up to `target_tokens`
/// without crossing enclosing heading boundaries.
fn build_token_windows(
    line_map: &LineMap<'_>,
    line_hits: &[BodyHit],
    body_first_line: usize,
    target_tokens: usize,
) -> Vec<(usize, usize)> {
    let mut windows = Vec::new();
    for group in line_hits.chunk_by(|a, b| a.line == b.line) {
        let anchor = group[0].line;
        let (min_line, max_line) = line_map.section_bounds(anchor, body_first_line, false);

        let mut start = anchor;
        let mut end = anchor;
        let mut tokens = count_tokens(line_map.slice_lines(anchor, anchor));

        // Expand symmetrically one line at a time until token budget is reached.
        loop {
            let mut grew = false;
            if start > min_line {
                let candidate = start - 1;
                let extra = count_tokens(line_map.slice_lines(candidate, candidate));
                if tokens + extra <= target_tokens || end - start < 2 {
                    start = candidate;
                    tokens += extra;
                    grew = true;
                }
            }
            if end < max_line {
                let candidate = end + 1;
                let extra = count_tokens(line_map.slice_lines(candidate, candidate));
                if tokens + extra <= target_tokens || end - start < 2 {
                    end = candidate;
                    tokens += extra;
                    grew = true;
                }
            }
            if !grew || tokens >= target_tokens {
                break;
            }
        }
        // Trim leading/trailing blank lines inside the window.
        while start < anchor && text::strip(line_map.slice_lines(start, start)).is_empty() {
            start += 1;
        }
        while end > anchor && text::strip(line_map.slice_lines(end, end)).is_empty() {
            end -= 1;
        }
        windows.push((start, end));
    }

    // Merge overlapping windows only if their combined token count stays
    // within 1.5x of target_tokens and they share an enclosing heading.
    windows.sort_unstable();
    let merge_cap = target_tokens.saturating_mul(3) / 2;
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(windows.len());
    for (start, end) in windows {
        if let Some(prev) = merged.last_mut()
            && start <= prev.1 + 1
            && line_map.lines[prev.0].enclosing_heading == line_map.lines[start].enclosing_heading
        {
            let combined_end = prev.1.max(end);
            if count_tokens(line_map.slice_lines(prev.0, combined_end)) <= merge_cap {
                prev.1 = combined_end;
                continue;
            }
        }
        merged.push((start, end));
    }
    merged
}

/// Counts whitespace-delimited tokens in `value`.
fn count_tokens(value: &str) -> usize {
    text::split(value).count()
}

/// A single window, with the match in display bytes and the verbatim
/// range in source bytes (excluding any added ellipses).
pub(crate) struct Clip {
    pub(crate) text: String,
    pub(crate) anchor: Range<usize>,
    pub(crate) source: Range<usize>,
}

/// Keeps the match in view even if a single line consumes the entire budget.
/// Both the anchor and each cut are UTF-8 boundaries.
pub(crate) fn clip_around(value: &str, anchor: Range<usize>, max_chars: usize) -> Clip {
    if value.chars().nth(max_chars).is_none() {
        return Clip {
            text: value.to_owned(),
            anchor,
            source: 0..value.len(),
        };
    }
    let width = value[anchor.clone()].chars().count();
    if width > max_chars {
        let text: String = value[anchor.start..].chars().take(max_chars).collect();
        let end = text.len();
        return Clip {
            text,
            anchor: 0..end,
            source: anchor.start..anchor.start + end,
        };
    }
    // Leave space for both gap markers when the match itself permits it.
    let markers = max_chars >= width.max(1) + 6;
    let room = max_chars - if markers { 6 } else { 0 };
    let mut start = value[..anchor.start]
        .char_indices()
        .rev()
        .take((room - width) / 2)
        .last()
        .map_or(anchor.start, |(at, _)| at);
    let end = match value[start..].char_indices().nth(room) {
        Some((offset, _)) => start + offset,
        None => {
            start = value
                .char_indices()
                .rev()
                .nth(room - 1)
                .map_or(0, |(at, _)| at);
            value.len()
        }
    };
    let mut result = String::new();
    if markers && start != 0 {
        result.push_str("...");
    }
    let kept = anchor.start - start + result.len()..anchor.end - start + result.len();
    result.push_str(&value[start..end]);
    if markers && end != value.len() {
        result.push_str("...");
    }
    Clip {
        text: result,
        anchor: kept,
        source: start..end,
    }
}

/// Fits a ranked result to a byte limit, giving each page one passage before
/// adding more from any page. The caller measures the entire serialized
/// response, including the truncation flag and any final newline. Adding a
/// page must never reduce the size. The extra bytes for another passage on
/// a page must be independent of the other pages.
///
/// Returns the retained hits and whether the limit cut the result, or
/// `None` if even the empty response would exceed the limit.
pub fn enforce_byte_budget(
    mut hits: Vec<EvidenceHit>,
    max_bytes: usize,
    measure: impl Fn(&[EvidenceHit], bool) -> usize,
) -> Option<(Vec<EvidenceHit>, bool)> {
    if measure(&hits, false) <= max_bytes {
        return Some((hits, false));
    }
    if hits.is_empty() || measure(&[], true) > max_bytes {
        return None;
    }

    // Find the longest ranked prefix that fits, including any change in
    // the width of the result count in the summary.
    let mut remaining = Vec::with_capacity(hits.len());
    for (i, hit) in hits.iter_mut().enumerate() {
        let tail = hit.passages.split_off(hit.passages.len().min(1));
        remaining.push((i + 1, tail.into_iter()));
    }
    let keep = remaining.partition_point(|&(end, _)| measure(&hits[..end], true) <= max_bytes);
    if keep == 0 {
        let first = clip_first_hit(hits.swap_remove(0), max_bytes, &measure);
        return Some((first.into_iter().collect(), true));
    }
    hits.truncate(keep);

    // The page count is fixed. Only the page gaining a passage changes
    // size, so its byte difference is the same in a one-page response.
    let mut available = max_bytes - measure(&hits, true);
    loop {
        let mut added = false;
        for (hit, (_, tail)) in hits.iter_mut().zip(&mut remaining) {
            let Some(passage) = tail.next() else {
                continue;
            };
            let before = measure(std::slice::from_ref(hit), true);
            hit.passages.push(passage);
            let extra = measure(std::slice::from_ref(hit), true) - before;
            if extra > available {
                hit.passages.pop();
            } else {
                available -= extra;
                added = true;
            }
        }
        if !added {
            return Some((hits, true));
        }
    }
}

/// Fits an excerpt around the match. Escaping depends on the actual
/// string, so measure each candidate in the final output format.
fn clip_first_hit(
    mut hit: EvidenceHit,
    max_bytes: usize,
    measure: impl Fn(&[EvidenceHit], bool) -> usize,
) -> Option<EvidenceHit> {
    let passage = hit.passages.first_mut()?;
    // Drop derived dates before cutting their source text. This alone
    // can free enough space to retain the complete excerpt.
    if !passage.resolved_dates.is_empty() {
        passage.resolved_dates.clear();
        if measure(std::slice::from_ref(&hit), true) <= max_bytes {
            return Some(hit);
        }
    }
    let passage = &mut hit.passages[0];
    let original = std::mem::take(&mut passage.text);
    let anchor = passage.anchor.clone();
    // A long identifier may only fit as a prefix of the match.
    let mut low = 1;
    let mut high = original.len().min(max_bytes);
    let mut best = None;
    while low <= high {
        let mid = low + (high - low) / 2;
        let clip = clip_around(&original, anchor.clone(), mid);
        hit.passages[0].text = clip.text;
        if measure(std::slice::from_ref(&hit), true) <= max_bytes {
            best = Some((std::mem::take(&mut hit.passages[0].text), clip.anchor));
            low = mid + 1;
        } else {
            high = mid - 1;
        }
    }
    let (text, anchor) = best?;
    hit.passages[0].text = text;
    hit.passages[0].anchor = anchor;
    Some(hit)
}

#[cfg(test)]
mod tests {
    use super::EvidenceHit;
    use super::LineMap;
    use super::PageMeta;
    use super::enforce_byte_budget;
    use super::extract_body_passages;
    use crate::search::SearchOptions;
    use crate::temporal::PageDates;

    /// Checks that clipping a wide line keeps the hit and its full source span.
    #[test]
    fn oversized_line_keeps_the_match_in_view() {
        let padding = "雪".repeat(1200);
        let source = format!("{padding} ferry {padding}\r\n## Unrelated\r\nMore notes");
        let map = LineMap::from_raw_bytes(source.as_bytes()).expect("valid UTF-8");
        let highlighted = map.text.replace("ferry", "<ferry>");
        let passages = extract_body_passages(
            &map,
            0,
            &highlighted,
            ("<", ">"),
            1,
            &SearchOptions::default(),
            &PageDates::default(),
        );
        let hit = &passages[0];
        assert!(hit.text.contains("雪 ferry 雪"));
        assert!(hit.text.starts_with("...") && hit.text.ends_with("..."));
        assert_eq!(hit.span.line_end, 1);
        assert_eq!(
            hit.span.byte_end,
            source.find('\r').expect("line break") as u64
        );
    }

    /// Checks that the byte limit leaves room for a second page before
    /// returning a second passage from the best page.
    #[test]
    fn byte_budget_preserves_page_diversity() {
        let map = LineMap::from_raw_bytes(b"# A\nferry\n# B\nferry").expect("valid UTF-8");
        let passages = extract_body_passages(
            &map,
            0,
            "# A\n<ferry>\n# B\n<ferry>",
            ("<", ">"),
            2,
            &SearchOptions::default(),
            &PageDates::default(),
        );
        let hits = ["a.md", "b.md"].map(|path| EvidenceHit {
            path: path.to_owned(),
            score: 1.0,
            normalized_score: 1.0,
            meta: PageMeta::default(),
            passages: passages.clone(),
        });
        let bytes = |hits: &[EvidenceHit], _: bool| {
            hits.iter()
                .flat_map(|hit| &hit.passages)
                .map(|p| p.text.len())
                .sum()
        };
        for (count, expected) in [(1, &[1][..]), (2, &[1, 1]), (3, &[2, 1])] {
            let budget = "# A\nferry".len() * count;
            let (kept, truncated) =
                enforce_byte_budget(hits.to_vec(), budget, bytes).expect("a passage fits");
            assert!(truncated);
            let counts: Vec<_> = kept.iter().map(|hit| hit.passages.len()).collect();
            assert_eq!(counts, expected);
        }
    }
}
