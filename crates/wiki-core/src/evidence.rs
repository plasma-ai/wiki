//! Evidence extraction, original-file source coordinates, and output budgeting
//! for rich search and contextual match results.

use std::collections::BTreeSet;
use std::str;

use wiki_pytext::text;

use crate::temporal::PageDates;
use crate::temporal::extract_inline_date;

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
    /// Metadata field name (`"title"`, `"desc"`, `"headings"`, `"tags"`) when
    /// the query matched metadata rather than body text.
    pub match_field: Option<String>,
}

/// A ranked page hit carrying metadata and one or more evidence passages.
#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceHit {
    /// Page path below the wiki root, in NFC.
    pub path: String,
    /// Positive BM25 score (`-bm25`), comparable within one query.
    pub score: f64,
    /// Normalized relevance score in `[0.0, 1.0]` combining relative BM25 and
    /// query-term coverage.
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
    /// Inline date parsed from the heading, if any.
    pub(crate) date: Option<(String, i64)>,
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
}

/// Decoded page text paired with exact original-file byte and heading maps.
#[derive(Debug, Clone)]
pub(crate) struct LineMap {
    /// Decoded UTF-8 text with CRLF and lone CR normalized to `\n`.
    pub(crate) text: String,
    /// One record per physical line (0-indexed; `lines[i].number == i + 1`).
    pub(crate) lines: Vec<LineRecord>,
    /// ATX headings discovered outside fenced code blocks.
    pub(crate) headings: Vec<HeadingRecord>,
}

impl LineMap {
    /// Decodes UTF-8 `raw` bytes while preserving exact original-file byte
    /// offsets for every physical line and tracking enclosing Markdown headings.
    ///
    /// # Errors
    ///
    /// Returns the byte offset of the first invalid UTF-8 sequence on decode
    /// failure.
    pub(crate) fn from_raw_bytes(raw: &[u8]) -> Result<Self, usize> {
        let raw_str = str::from_utf8(raw).map_err(|error| error.valid_up_to())?;
        let mut decoded = String::with_capacity(raw.len());
        let mut lines = Vec::new();
        let mut headings: Vec<HeadingRecord> = Vec::new();

        let bytes = raw_str.as_bytes();
        let mut raw_pos = 0_usize;
        let mut line_number = 0_usize;
        let mut fence: Option<(u8, usize)> = None;
        let mut current_heading: Option<usize> = None;

        // Track frontmatter so `---` / YAML lines do not count as headings.
        let mut in_frontmatter = false;
        let mut past_frontmatter = false;

        while raw_pos < bytes.len() {
            line_number += 1;
            let raw_start = raw_pos;
            let decoded_start = decoded.len();
            let mut line_end = raw_pos;
            while line_end < bytes.len() && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
                line_end += 1;
            }
            let slice = &raw_str[raw_start..line_end];
            decoded.push_str(slice);
            let decoded_end = decoded.len();

            if line_number == 1 && slice == "---" {
                in_frontmatter = true;
            } else if in_frontmatter {
                if slice == "---" || slice == "..." {
                    in_frontmatter = false;
                    past_frontmatter = true;
                }
            } else {
                past_frontmatter = true;
            }

            if past_frontmatter && !in_frontmatter {
                if let Some((fence_char, fence_len)) = fence {
                    if is_closing_fence(slice, fence_char, fence_len) {
                        fence = None;
                    }
                } else if let Some(opened) = opening_fence(slice) {
                    fence = Some(opened);
                } else if let Some((level, heading_text)) = parse_atx_heading(slice) {
                    let date = extract_inline_date(&heading_text);
                    let idx = headings.len();
                    headings.push(HeadingRecord {
                        line_number,
                        level,
                        text: heading_text,
                        date,
                    });
                    current_heading = Some(idx);
                }
            }

            lines.push(LineRecord {
                number: line_number,
                decoded_start,
                decoded_end,
                raw_start: raw_start as u64,
                raw_end: line_end as u64,
                enclosing_heading: current_heading,
            });

            if line_end < bytes.len() {
                if bytes[line_end] == b'\r' {
                    if line_end + 1 < bytes.len() && bytes[line_end + 1] == b'\n' {
                        raw_pos = line_end + 2;
                    } else {
                        raw_pos = line_end + 1;
                    }
                } else {
                    raw_pos = line_end + 1;
                }
                decoded.push('\n');
            } else {
                raw_pos = line_end;
            }
        }

        Ok(Self {
            text: decoded,
            lines,
            headings,
        })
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

    /// Returns the inclusive 0-based line range of the enclosing section for
    /// `line_idx` (from its enclosing heading down to the line before the next
    /// heading of equal or higher level, or end of file).
    pub(crate) fn section_bounds(&self, line_idx: usize, body_first_line: usize) -> (usize, usize) {
        if self.lines.is_empty() {
            return (0, 0);
        }
        let Some(heading_idx) = self.lines[line_idx].enclosing_heading else {
            let start = body_first_line.min(self.lines.len() - 1);
            let end = self
                .headings
                .first()
                .map_or(self.lines.len() - 1, |h| h.line_number.saturating_sub(2))
                .max(start);
            return (start, end);
        };
        let heading = &self.headings[heading_idx];
        let start = heading.line_number.saturating_sub(1);
        let mut end = self.lines.len() - 1;
        for next in &self.headings[heading_idx + 1..] {
            if next.level <= heading.level {
                end = next.line_number.saturating_sub(2).max(start);
                break;
            }
        }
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
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&byte| byte == first).count();
    if count < 3 {
        return None;
    }
    // CommonMark forbids backticks in the info string of a backtick fence.
    if first == b'`' && trimmed[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

/// Detects a closing fence matching `(fence_char, fence_len)`.
pub(crate) fn is_closing_fence(line: &str, fence_char: u8, fence_len: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let count = trimmed
        .bytes()
        .take_while(|&byte| byte == fence_char)
        .count();
    count >= fence_len && text::strip(&trimmed[count..]).is_empty()
}

/// Chooses collision-free start/end highlight sentinel strings guaranteed not
/// to occur inside `text`.
#[must_use]
pub(crate) fn choose_sentinels(text_haystack: &str) -> (String, String) {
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
        if !text_haystack.contains(&start) && !text_haystack.contains(&end) {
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

/// Extracts up to `max_passages` distinct non-overlapping passages from a page
/// using FTS5-highlighted body spans.
#[expect(
    clippy::too_many_arguments,
    reason = "passage extractor coordinates line map, highlight markers, budgets, and page metadata"
)]
pub(crate) fn extract_body_passages(
    line_map: &LineMap,
    body_offset: usize,
    highlighted_body: &str,
    start_sentinel: &str,
    end_sentinel: &str,
    max_passages: usize,
    snippet_tokens: u32,
    section_mode: bool,
    page_dates: &PageDates,
) -> Vec<Passage> {
    if line_map.lines.is_empty() || max_passages == 0 {
        return Vec::new();
    }
    let spans = locate_highlighted_spans(highlighted_body, start_sentinel, end_sentinel);
    if spans.is_empty() {
        return Vec::new();
    }

    let body_first_line = line_map
        .line_index_for_decoded_offset(body_offset)
        .unwrap_or(0);

    // Map each highlighted byte span to its 0-based line index and lowercase term.
    let mut line_hits: Vec<(usize, String)> = Vec::with_capacity(spans.len());
    for (span_start, span_end) in spans {
        let abs_start = body_offset + span_start;
        let abs_end = (body_offset + span_end).min(line_map.text.len());
        if let Some(line_idx) = line_map.line_index_for_decoded_offset(abs_start) {
            let term = text::lower(line_map.text.get(abs_start..abs_end).unwrap_or_default());
            line_hits.push((line_idx, term));
        }
    }
    if line_hits.is_empty() {
        return Vec::new();
    }

    let target_tokens = usize::try_from(snippet_tokens.max(1)).unwrap_or(12);
    let candidate_windows: Vec<(usize, usize)> = if section_mode {
        let mut sections: Vec<(usize, usize)> = line_hits
            .iter()
            .map(|(idx, _)| line_map.section_bounds(*idx, body_first_line))
            .collect();
        sections.sort_unstable();
        sections.dedup();
        sections
    } else {
        build_token_windows(line_map, &line_hits, body_first_line, target_tokens)
    };

    // Score each candidate window by (distinct matched terms, total hits, earliest line).
    let mut scored: Vec<(usize, usize, usize, usize)> = candidate_windows
        .into_iter()
        .map(|(start, end)| {
            let mut distinct = BTreeSet::new();
            let mut total = 0_usize;
            for (line_idx, term) in &line_hits {
                if *line_idx >= start && *line_idx <= end {
                    total += 1;
                    distinct.insert(term.as_str());
                }
            }
            (distinct.len(), total, start, end)
        })
        .collect();

    scored.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| left.2.cmp(&right.2))
    });

    let mut chosen = Vec::new();
    for (_, _, start, end) in scored {
        if chosen.len() >= max_passages {
            break;
        }
        // Skip windows that overlap an already chosen higher-scoring window.
        if chosen
            .iter()
            .any(|&(c_start, c_end)| start <= c_end && end >= c_start)
        {
            continue;
        }
        chosen.push((start, end));
    }

    chosen
        .into_iter()
        .map(|(start, end)| {
            let heading = line_map.heading_for_line(start);
            let (event_date, event_at) = heading
                .and_then(|h| h.date.clone())
                .map(|(d, ts)| (Some(d), Some(ts)))
                .unwrap_or_else(|| (page_dates.event_date.clone(), page_dates.event_at));
            let mut passage_text = line_map.slice_lines(start, end).to_owned();
            // Cap oversized single-line passages in non-section mode so one giant
            // minified line cannot blow out the context budget.
            if !section_mode {
                let max_chars = target_tokens.saturating_mul(16).max(320);
                if passage_text.chars().count() > max_chars {
                    passage_text = trim_around_hit(&passage_text, max_chars);
                }
            }
            Passage {
                span: line_map.span_for_lines(start, end),
                heading: heading.map(|h| h.text.clone()),
                heading_line: heading.map(|h| h.line_number),
                event_date,
                event_at,
                text: passage_text,
                match_field: None,
            }
        })
        .collect()
}

/// Builds merged line windows centered around hit lines up to `target_tokens`
/// without crossing enclosing heading boundaries.
fn build_token_windows(
    line_map: &LineMap,
    line_hits: &[(usize, String)],
    body_first_line: usize,
    target_tokens: usize,
) -> Vec<(usize, usize)> {
    let mut unique_lines: Vec<usize> = line_hits.iter().map(|(idx, _)| *idx).collect();
    unique_lines.sort_unstable();
    unique_lines.dedup();

    let last_valid = line_map.lines.len().saturating_sub(1);
    let mut windows: Vec<(usize, usize)> = Vec::with_capacity(unique_lines.len());

    for anchor in unique_lines {
        let heading = line_map.lines[anchor].enclosing_heading;
        let min_line = heading.map_or(body_first_line, |idx| {
            line_map.headings[idx].line_number.saturating_sub(1)
        });
        let max_line = heading.map_or(last_valid, |idx| {
            line_map
                .headings
                .get(idx + 1)
                .map_or(last_valid, |next| next.line_number.saturating_sub(2))
        });
        let min_line = min_line.min(anchor);
        let max_line = max_line.max(anchor).min(last_valid);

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

/// Truncates `text_value` cleanly at a UTF-8 character boundary to at most
/// `max_chars` characters, appending `...`.
fn trim_around_hit(text_value: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in text_value.chars().take(max_chars.saturating_sub(3)) {
        out.push(ch);
    }
    out.push_str("...");
    out
}

/// Enforces a hard serialized byte budget on `hits` while prioritizing page
/// diversity (first passage of every ranked hit before second/third passages).
///
/// Returns `(trimmed_hits, truncated)`. The caller-provided `measure` closure
/// computes the exact serialized byte length for a candidate hit slice (so JSON
/// output is always guaranteed syntactically valid and `<= max_bytes`).
pub fn enforce_byte_budget<F>(
    hits: Vec<EvidenceHit>,
    max_bytes: usize,
    measure: F,
) -> (Vec<EvidenceHit>, bool)
where
    F: Fn(&[EvidenceHit], bool) -> usize,
{
    if measure(&hits, false) <= max_bytes {
        return (hits, false);
    }

    // Pass 1: Add the first passage of each hit in rank order.
    let mut selected: Vec<EvidenceHit> = Vec::with_capacity(hits.len());
    for hit in &hits {
        let mut candidate = hit.clone();
        candidate.passages.truncate(1);
        selected.push(candidate);
        if measure(&selected, true) > max_bytes {
            selected.pop();
            break;
        }
    }

    // If even the first hit's first passage exceeds `max_bytes`, try shrinking
    // its passage text cleanly so we still emit valid output when possible.
    if selected.is_empty()
        && let Some(first) = hits.first()
    {
        let mut candidate = first.clone();
        candidate.passages.truncate(1);
        if !candidate.passages.is_empty() {
            let mut limit = candidate.passages[0].text.len();
            while limit > 16 {
                limit /= 2;
                let cut = candidate.passages[0].text.floor_char_boundary(limit);
                candidate.passages[0].text.truncate(cut);
                candidate.passages[0].text.push_str("...");
                if measure(std::slice::from_ref(&candidate), true) <= max_bytes {
                    selected.push(candidate);
                    return (selected, true);
                }
            }
        }
        return (Vec::new(), true);
    }

    // Pass 2+: Round-robin additional passages across selected hits while budget permits.
    let max_passages = hits
        .iter()
        .take(selected.len())
        .map(|hit| hit.passages.len())
        .max()
        .unwrap_or(0);
    for passage_idx in 1..max_passages {
        let mut added_any = false;
        for hit_idx in 0..selected.len() {
            if let Some(next_passage) = hits[hit_idx].passages.get(passage_idx) {
                selected[hit_idx].passages.push(next_passage.clone());
                if measure(&selected, true) > max_bytes {
                    selected[hit_idx].passages.pop();
                } else {
                    added_any = true;
                }
            }
        }
        if !added_any {
            break;
        }
    }

    (selected, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_map_preserves_crlf_original_byte_offsets_and_headings() {
        let raw = b"---\r\ntitle: Log\r\n---\r\n## [2023-03-17] (msg 1)\r\nHello world\r\n```python\r\n# not a heading\r\n```\r\nAfter fence\r\n";
        let map = LineMap::from_raw_bytes(raw).expect("valid UTF-8");
        assert_eq!(map.lines.len(), 9);
        // Line 1: "---" at bytes 0..3 (followed by \r\n -> next starts at 5)
        assert_eq!(map.lines[0].raw_start, 0);
        assert_eq!(map.lines[0].raw_end, 3);
        assert_eq!(map.lines[1].raw_start, 5);
        // Heading detected on line 4; "# not a heading" inside code fence ignored.
        assert_eq!(map.headings.len(), 1);
        assert_eq!(map.headings[0].line_number, 4);
        assert_eq!(map.headings[0].text, "## [2023-03-17] (msg 1)");
        assert_eq!(
            map.headings[0].date.as_ref().map(|(d, _)| d.as_str()),
            Some("2023-03-17")
        );
        // Line 9 ("After fence") still enclosed by heading 0.
        assert_eq!(map.lines[8].enclosing_heading, Some(0));
    }

    #[test]
    fn sentinels_avoid_collisions_and_locate_exact_spans() {
        let body = "alpha \u{E000}\u{00AB}beta\u{00BB}\u{E001} gamma";
        let (start, end) = choose_sentinels(body);
        assert!(!body.contains(&start));
        assert!(!body.contains(&end));

        let highlighted = format!("foo {start}bar{end} baz {start}qux{end}");
        let spans = locate_highlighted_spans(&highlighted, &start, &end);
        assert_eq!(spans, vec![(4, 7), (12, 15)]);
    }

    #[test]
    fn byte_budget_prioritizes_page_diversity() {
        let make_hit = |path: &str| EvidenceHit {
            path: path.to_owned(),
            score: 1.0,
            normalized_score: 1.0,
            meta: PageMeta::default(),
            passages: vec![
                Passage {
                    span: SourceSpan {
                        byte_start: 0,
                        byte_end: 10,
                        line_start: 1,
                        line_end: 1,
                    },
                    heading: None,
                    heading_line: None,
                    event_date: None,
                    event_at: None,
                    text: "first passage".to_owned(),
                    match_field: None,
                },
                Passage {
                    span: SourceSpan {
                        byte_start: 20,
                        byte_end: 30,
                        line_start: 5,
                        line_end: 5,
                    },
                    heading: None,
                    heading_line: None,
                    event_date: None,
                    event_at: None,
                    text: "second passage".to_owned(),
                    match_field: None,
                },
            ],
        };
        let hits = vec![make_hit("a.md"), make_hit("b.md")];
        // Each passage costs 50 bytes; budget 110 allows 1 passage from each page
        // rather than 2 passages from page A alone.
        let (trimmed, truncated) = enforce_byte_budget(hits, 110, |slice, _| {
            slice.iter().map(|h| h.passages.len() * 50).sum()
        });
        assert!(truncated);
        assert_eq!(trimmed.len(), 2);
        assert_eq!(trimmed[0].passages.len(), 1);
        assert_eq!(trimmed[1].passages.len(), 1);

        // When even one passage exceeds budget, shrink text cleanly or return empty.
        let mut big = vec![make_hit("big.md")];
        big[0].passages[0].text = "a".repeat(60);
        let (shrunk, t2) = enforce_byte_budget(big.clone(), 24, |slice, _| {
            slice.iter().map(|h| h.passages[0].text.len()).sum()
        });
        assert!(t2);
        assert_eq!(shrunk.len(), 1);
        assert!(shrunk[0].passages[0].text.len() <= 24);

        let (empty, t3) = enforce_byte_budget(big, 2, |_, _| 100);
        assert!(t3);
        assert!(empty.is_empty());

        // Round-robin pass 2 adds a second passage when budget allows.
        let (two_each, t4) =
            enforce_byte_budget(vec![make_hit("a.md"), make_hit("b.md")], 160, |slice, _| {
                slice.iter().map(|h| h.passages.len() * 50).sum()
            });
        assert!(t4);
        assert_eq!(two_each[0].passages.len(), 2);
        assert_eq!(two_each[1].passages.len(), 1);

        // CRLF without trailing newline, empty-body / zero-hit guards, window merge, and long-line trim.
        let crlf_no_nl = LineMap::from_raw_bytes(b"first\r\nsecond").expect("valid");
        assert_eq!(crlf_no_nl.lines.len(), 2);
        assert_eq!(crlf_no_nl.line_index_for_decoded_offset(0), Some(0));
        let empty_map = LineMap::from_raw_bytes(b"").expect("empty");
        assert_eq!(empty_map.line_index_for_decoded_offset(0), None);
        assert_eq!(empty_map.section_bounds(0, 0), (0, 0));

        let long_line = format!("{}needle{}", "x ".repeat(80), " y".repeat(80));
        let body = format!(
            "---\ntitle: Merge Test\nevent_date: '2024-05-01'\n---\n## Topic\n\
             alpha needle one\n\
             alpha needle two\n\
             {long_line}\n"
        );
        let m_map = LineMap::from_raw_bytes(body.as_bytes()).expect("valid");
        let (fm, bd) = wiki_format::parse_page(&m_map.text);
        let b_off = m_map.text.len() - bd.len();
        let p_dates = crate::temporal::extract_page_dates(fm.as_ref(), "Merge Test");
        let empty_passages =
            extract_body_passages(&empty_map, 0, "", "<<", ">>", 2, 12, false, &p_dates);
        assert!(empty_passages.is_empty());
        let no_hit_passages =
            extract_body_passages(&m_map, b_off, bd, "<<", ">>", 2, 12, false, &p_dates);
        assert!(no_hit_passages.is_empty());

        let highlighted = bd.replace("needle", "<<needle>>");
        let merged = extract_body_passages(
            &m_map,
            b_off,
            &highlighted,
            "<<",
            ">>",
            3,
            12,
            false,
            &p_dates,
        );
        assert!(!merged.is_empty());
        assert_eq!(merged[0].event_date.as_deref(), Some("2024-05-01"));

        // Lone CR, `...` frontmatter end, section bounds, and long-line trimming.
        let map = LineMap::from_raw_bytes(
            b"---\rtitle: X\r...\rIntro line\r# Top\rBody\r## Sub\rSub body\r# Next\rTail\r",
        )
        .expect("valid");
        assert_eq!(map.section_bounds(3, 3), (3, 3));
        assert_eq!(map.section_bounds(5, 3), (4, 7));
        assert_eq!(
            LineMap::from_raw_bytes(b"")
                .expect("empty")
                .section_bounds(0, 0),
            (0, 0)
        );
        assert_eq!(
            LineMap::from_raw_bytes(b"")
                .expect("empty")
                .line_index_for_decoded_offset(0),
            None
        );
        assert!(parse_atx_heading("    # indented").is_none());
        assert!(parse_atx_heading("##   ").is_none());
        assert!(opening_fence("    ```").is_none());
        assert!(opening_fence("```a`b").is_none());
        assert!(!is_closing_fence("    ```", b'`', 3));
        let long = "word ".repeat(200);
        assert!(trim_around_hit(&long, 40).ends_with("..."));
    }
}
