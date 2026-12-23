//! Evidence extraction, original-file source coordinates, and output budgeting
//! for rich search and contextual match results.

use std::collections::BTreeSet;
use std::str;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::temporal::PageDates;
use crate::temporal::ResolvedDate;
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
                role: None,
                resolved_dates: Vec::new(),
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

/// One parsed speaker turn inside a conversational Markdown document, borrowing
/// its verbatim slice directly from `LineMap::text` (zero per-turn allocation).
#[derive(Debug, Clone)]
struct ConversationTurn<'a> {
    /// Normalized speaker role (`"user"`, `"assistant"`, or lowercase speaker).
    role: String,
    /// Inclusive starting index into `LineMap::lines`.
    start_line: usize,
    /// Inclusive ending index into `LineMap::lines`.
    end_line: usize,
    /// Exact original-file span.
    span: SourceSpan,
    /// Full verbatim turn text borrowed from `LineMap::text`.
    text: &'a str,
}

/// Options controlling focused conversational evidence reconstruction,
/// multi-window sentence clipping, facet-preserving turn selection, and
/// deterministic chronological outlines.
#[derive(Debug, Clone, Default)]
pub struct ConversationOptions<'a> {
    /// Pre-weighted `(lowercase_term, idf_weight)` query terms (when non-empty,
    /// overrides heuristic length/case weights).
    pub weighted_terms: &'a [(String, f64)],
    /// Rank-scored matched chunk spans `(byte_start, byte_end, norm_score)`.
    pub scored_spans: &'a [(u64, u64, f64)],
    /// Optional per-term facet bitmasks parallel to `weighted_terms` (for
    /// multi-facet turn reservation when `--facets` is active).
    pub term_facet_masks: &'a [u32],
    /// Optional per-chunk facet bitmasks `(byte_start, byte_end, facet_mask)`.
    pub facet_spans: &'a [(u64, u64, u32)],
    /// Enable focused turn selection (token-boundary matching, IDF weights,
    /// rank-proportional chunk overlap, multi-window clipping).
    pub focused: bool,
    /// Boost turns/sentences carrying numeric/date/currency operands.
    pub prefer_operands: bool,
    /// Balance user/assistant budgets more evenly for historical assistant recall.
    pub prefer_assistant: bool,
    /// Reserve chronological outline buckets across the conversation for
    /// ordering/summarization queries.
    pub outline_buckets: usize,
}

/// Reconstructs complete, speaker-balanced conversational passages from
/// `raw_bytes` using Rust's matched chunk spans (`matched_spans`) and distinct
/// query terms (`query_terms`).
///
/// Returns `Vec::new()` when the document does not contain at least two
/// speaker-labeled turns so non-conversational Markdown pages retain their
/// standard chunk passages.
#[must_use]
pub fn build_conversation_passages(
    raw_bytes: &[u8],
    query_terms: &[String],
    matched_spans: &[(u64, u64)],
    event_date: Option<&str>,
    event_at: Option<i64>,
    max_chars: usize,
) -> Vec<Passage> {
    build_conversation_passages_with_options(
        raw_bytes,
        query_terms,
        matched_spans,
        event_date,
        event_at,
        max_chars,
        &ConversationOptions::default(),
    )
}

/// Reconstructs conversational passages with optional `--focused` IDF turn
/// scoring, multi-window sentence clipping, and budgeted chronological outlines.
#[must_use]
pub fn build_conversation_passages_with_options(
    raw_bytes: &[u8],
    query_terms: &[String],
    matched_spans: &[(u64, u64)],
    event_date: Option<&str>,
    event_at: Option<i64>,
    max_chars: usize,
    opts: &ConversationOptions<'_>,
) -> Vec<Passage> {
    let Ok(line_map) = LineMap::from_raw_bytes(raw_bytes) else {
        return Vec::new();
    };
    let turns = parse_conversation_turns(&line_map);
    if turns.len() < 2 {
        return Vec::new();
    }

    let budget = max_chars.max(256);

    // Precompute weighted distinct query terms (use caller IDF weights when provided).
    let owned_weights: Vec<(String, f64)>;
    let weighted_terms: &[(String, f64)] = if !opts.weighted_terms.is_empty() {
        opts.weighted_terms
    } else {
        owned_weights = query_terms
            .iter()
            .filter(|t| t.len() >= 2)
            .map(|t| {
                let mut w = 1.0_f64;
                if t.len() >= 6 {
                    w += 0.5;
                }
                if t.chars()
                    .any(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
                {
                    w += 0.5;
                }
                (t.to_ascii_lowercase(), w)
            })
            .collect();
        &owned_weights
    };

    // Precompute single-pass token matcher + sorted spans for fast O(N) scoring.
    let term_index = if opts.focused {
        Some(QueryTermIndex::new(weighted_terms, opts.term_facet_masks))
    } else {
        None
    };
    let mut sorted_scored: Vec<(u64, u64, f64)> = opts.scored_spans.to_vec();
    sorted_scored.sort_unstable_by_key(|&(s, e, _)| (s, e));
    let mut sorted_matched: Vec<(u64, u64)> = matched_spans.to_vec();
    sorted_matched.sort_unstable();
    let mut sorted_facet_spans: Vec<(u64, u64, u32)> = opts.facet_spans.to_vec();
    sorted_facet_spans.sort_unstable_by_key(|&(s, e, _)| (s, e));

    // Score each turn via direct FTS5 span intersection + single-pass distinct term coverage.
    let mut base_scores: Vec<f64> = Vec::with_capacity(turns.len());
    let mut lex_scores: Vec<f64> = Vec::with_capacity(turns.len());
    let mut turn_facet_masks: Vec<u32> = vec![0; turns.len()];
    let mut span_matched: Vec<bool> = vec![false; turns.len()];
    let mut word_buf = String::with_capacity(64);
    let mut term_state_buf = vec![0_u8; weighted_terms.len()];
    let mut scratch_lower = String::new();
    for (idx, turn) in turns.iter().enumerate() {
        let (lex, term_fmask, has_digit) = if let Some(ref matcher) = term_index {
            matcher.score_text(turn.text, &mut word_buf, &mut term_state_buf)
        } else {
            scratch_lower.clear();
            scratch_lower.push_str(turn.text);
            scratch_lower.make_ascii_lowercase();
            let mut l = 0.0_f64;
            for (term, weight) in weighted_terms {
                if scratch_lower.contains(term.as_str()) {
                    l += *weight;
                }
            }
            (l, 0_u32, false)
        };
        lex_scores.push(lex);

        let span_fmask = if !sorted_facet_spans.is_empty() {
            overlapping_facet_mask(
                &sorted_facet_spans,
                turn.span.byte_start,
                turn.span.byte_end,
            )
        } else {
            0_u32
        };
        turn_facet_masks[idx] = if lex > 0.0 {
            term_fmask | span_fmask
        } else {
            0_u32
        };

        let mut score = if opts.focused {
            let best_span = if sorted_scored.is_empty() {
                if overlaps_any_sorted(&sorted_matched, turn.span.byte_start, turn.span.byte_end) {
                    1.0
                } else {
                    0.0
                }
            } else {
                max_overlapping_score(&sorted_scored, turn.span.byte_start, turn.span.byte_end)
            };
            if best_span > 0.0 {
                span_matched[idx] = true;
            }
            if lex > 0.0 {
                let operand_bonus = if opts.prefer_operands && has_digit {
                    0.75
                } else {
                    0.0
                };
                lex + best_span * 2.5 + operand_bonus
            } else if best_span > 0.0 {
                // Keep zero-lexical chunk overlap strictly below any real lexical match
                // so unrelated turns inside the same chunk never hijack selection.
                best_span * 0.45
            } else {
                0.0
            }
        } else {
            let mut s = lex;
            if overlaps_any_sorted(&sorted_matched, turn.span.byte_start, turn.span.byte_end) {
                s += 6.0;
                span_matched[idx] = true;
            }
            s
        };
        if opts.focused && opts.prefer_assistant && turn.role == "assistant" && lex > 0.0 {
            score += 0.6;
        }
        base_scores.push(score);
    }

    // Paired-turn context cohesion: in focused mode, only lexically supported
    // turns propagate adjacency so zero-lexical chunk noise never hijacks selection.
    let mut scores = base_scores;
    for (idx, matched) in span_matched.iter().enumerate() {
        let (back_w, fwd_w) = if opts.focused {
            if lex_scores[idx] > 0.0 {
                let fwd = if opts.prefer_assistant
                    && idx + 1 < turns.len()
                    && turns[idx + 1].role == "assistant"
                {
                    2.5
                } else {
                    1.6
                };
                (1.2, fwd)
            } else {
                (0.0, 0.0)
            }
        } else if *matched {
            (2.0, 2.5)
        } else {
            (0.0, 0.0)
        };
        if back_w > 0.0 && idx > 0 {
            scores[idx - 1] += back_w;
        }
        if fwd_w > 0.0 && idx + 1 < scores.len() {
            scores[idx + 1] += fwd_w;
        }
    }

    let mut chosen_text: std::collections::BTreeMap<usize, String> =
        std::collections::BTreeMap::new();
    let mut used_chars = 0_usize;

    let any_positive = scores.iter().any(|&s| s > 0.0);

    // Optional deterministic budgeted outline across chronological turn buckets
    // (for ordering / summarization queries on multi-turn sessions).
    if opts.outline_buckets >= 3 && turns.len() >= 8 {
        let buckets = opts.outline_buckets.min(turns.len() / 2).clamp(3, 12);
        let outline_budget = budget.saturating_mul(45) / 100;
        let per_bucket_cap = (outline_budget / buckets).clamp(180, 480);
        let mut seen_tokens: BTreeSet<String> = BTreeSet::new();

        for b in 0..buckets {
            let lo = (b * turns.len()) / buckets;
            let hi = (((b + 1) * turns.len()) / buckets)
                .max(lo + 1)
                .min(turns.len());
            let mut best_turn: Option<(usize, f64)> = None;
            for idx in lo..hi {
                // Prefer user turns for topic milestones; allow any turn if bucket has no user turns.
                let role_bonus = if turns[idx].role == "user" { 1.5 } else { 0.0 };
                let novelty = compute_lexical_novelty(turns[idx].text, &seen_tokens);
                scratch_lower.clear();
                scratch_lower.push_str(turns[idx].text);
                scratch_lower.make_ascii_lowercase();
                let milestone = if has_milestone_cue(&scratch_lower) {
                    0.5
                } else {
                    0.0
                };
                let val =
                    lex_scores[idx] * 2.0 + scores[idx] * 0.5 + role_bonus + novelty + milestone;
                let better = match best_turn {
                    None => true,
                    Some((prev_idx, prev_val)) => {
                        val > prev_val + 1e-12
                            || ((val - prev_val).abs() <= 1e-12 && idx < prev_idx)
                    }
                };
                if better {
                    best_turn = Some((idx, val));
                }
            }
            if let Some((idx, _)) = best_turn
                && !chosen_text.contains_key(&idx)
            {
                let excerpt = if turns[idx].text.chars().count() <= per_bucket_cap {
                    turns[idx].text.to_owned()
                } else {
                    clip_turn_for_mode(turns[idx].text, weighted_terms, per_bucket_cap, opts)
                };
                let cost = excerpt.chars().count() + 1;
                if used_chars + cost <= outline_budget {
                    record_novelty_tokens(turns[idx].text, &mut seen_tokens);
                    chosen_text.insert(idx, excerpt);
                    used_chars += cost;
                }
            }
        }
    }

    // Reserve the single highest-scoring turn first (user OR assistant) so
    // neither verbose assistant turns nor lower-scoring user turns can evict
    // the primary evidence turn.
    let top_overall = (0..turns.len())
        .max_by(|&a, &b| scores[a].total_cmp(&scores[b]).then_with(|| b.cmp(&a)))
        .unwrap_or(0);
    if any_positive && !chosen_text.contains_key(&top_overall) {
        let top_len = turns[top_overall].text.chars().count() + 1;
        let rem = budget.saturating_sub(used_chars);
        if top_len <= rem {
            used_chars += top_len;
            chosen_text.insert(top_overall, turns[top_overall].text.to_owned());
        } else if rem >= 160 {
            let reserve = (rem.saturating_mul(65) / 100).max(256).min(rem);
            let clipped =
                clip_turn_for_mode(turns[top_overall].text, weighted_terms, reserve, opts);
            used_chars += clipped.chars().count() + 1;
            chosen_text.insert(top_overall, clipped);
        }
    }

    // Pass 0b: Facet-preserving turn reservation. When a page has lexically
    // supported turns spanning multiple query facets (and chronological outline
    // mode is not already reserving bucketed turns), reserve one concise
    // supported turn per uncovered facet so Pass 1 user turns are not starved.
    if opts.focused && opts.outline_buckets == 0 {
        let available_facets: u32 = turn_facet_masks
            .iter()
            .enumerate()
            .filter(|&(i, _)| lex_scores[i] > 0.0 && scores[i] > 0.0)
            .fold(0_u32, |acc, (_, &m)| acc | m);
        if available_facets.count_ones() >= 2 {
            let per_facet_cap = (budget.saturating_mul(32) / 100).max(320);
            let mut covered_facets: u32 = chosen_text
                .keys()
                .fold(0_u32, |acc, &i| acc | turn_facet_masks[i]);
            while (available_facets & !covered_facets) != 0 {
                let uncovered = available_facets & !covered_facets;
                let rem = budget.saturating_sub(used_chars);
                if rem < 80 {
                    break;
                }
                let best_facet_turn = (0..turns.len())
                    .filter(|&i| {
                        !chosen_text.contains_key(&i)
                            && lex_scores[i] > 0.0
                            && (turn_facet_masks[i] & uncovered) != 0
                    })
                    .max_by(|&a, &b| {
                        let gain_a = (turn_facet_masks[a] & uncovered).count_ones();
                        let gain_b = (turn_facet_masks[b] & uncovered).count_ones();
                        let user_a = u8::from(turns[a].role == "user");
                        let user_b = u8::from(turns[b].role == "user");
                        gain_a
                            .cmp(&gain_b)
                            .then_with(|| user_a.cmp(&user_b))
                            .then_with(|| scores[a].total_cmp(&scores[b]))
                            .then_with(|| b.cmp(&a))
                    });
                let Some(idx) = best_facet_turn else {
                    break;
                };
                let t_len = turns[idx].text.chars().count() + 1;
                let cap = per_facet_cap.min(rem);
                if t_len <= cap {
                    chosen_text.insert(idx, turns[idx].text.to_owned());
                    used_chars += t_len;
                } else {
                    let clipped = clip_turn_for_mode(turns[idx].text, weighted_terms, cap, opts);
                    used_chars += clipped.chars().count() + 1;
                    chosen_text.insert(idx, clipped);
                }
                covered_facets |= turn_facet_masks[idx];
            }
        }
    }

    // Pass 1: Prioritize complete user turns up to 70% (or 55% for assistant-recall) of budget.
    // Filter to positive-scoring turns before sorting so huge transcripts skip sorting zeros.
    let user_pct = if opts.focused && opts.prefer_assistant {
        55
    } else {
        70
    };
    let user_budget = budget.saturating_mul(user_pct) / 100;
    let mut user_order: Vec<usize> = (0..turns.len())
        .filter(|&i| {
            turns[i].role == "user"
                && !chosen_text.contains_key(&i)
                && (scores[i] > 0.0 || (!any_positive && chosen_text.is_empty()))
        })
        .collect();
    user_order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then_with(|| a.cmp(&b)));
    for idx in user_order {
        if scores[idx] <= 0.0 && (any_positive || !chosen_text.is_empty()) {
            break;
        }
        let cost = turns[idx].text.chars().count() + 1;
        if used_chars + cost <= user_budget || (chosen_text.is_empty() && cost <= budget) {
            chosen_text.insert(idx, turns[idx].text.to_owned());
            used_chars += cost;
        }
    }

    // Pass 2: Fill remaining budget across all turns (user + assistant) with an
    // adjacency cohesion bonus for turns directly paired with already-selected turns.
    let mut remaining: Vec<usize> = (0..turns.len())
        .filter(|&i| {
            !chosen_text.contains_key(&i)
                && (scores[i] > 0.0
                    || (!any_positive && chosen_text.is_empty())
                    || (i > 0 && chosen_text.contains_key(&(i - 1)))
                    || chosen_text.contains_key(&(i + 1)))
        })
        .collect();
    remaining.sort_by(|&a, &b| {
        let adj_a = f64::from(u8::from(
            (a > 0 && chosen_text.contains_key(&(a - 1))) || chosen_text.contains_key(&(a + 1)),
        )) * 1.5;
        let adj_b = f64::from(u8::from(
            (b > 0 && chosen_text.contains_key(&(b - 1))) || chosen_text.contains_key(&(b + 1)),
        )) * 1.5;
        (scores[b] + adj_b)
            .total_cmp(&(scores[a] + adj_a))
            .then_with(|| a.cmp(&b))
    });
    for idx in remaining {
        let adj = (idx > 0 && chosen_text.contains_key(&(idx - 1)))
            || chosen_text.contains_key(&(idx + 1));
        if scores[idx] <= 0.0 && !adj && (any_positive || !chosen_text.is_empty()) {
            break;
        }
        let cost = turns[idx].text.chars().count() + 1;
        if used_chars + cost <= budget {
            chosen_text.insert(idx, turns[idx].text.to_owned());
            used_chars += cost;
        }
    }

    // Pass 2b: Rescue the highest-scoring unchosen turn (e.g. a long assistant
    // reply paired with a chosen user question) via sentence-bounded clipping
    // whenever meaningful budget remains (or if nothing fit yet).
    let best_unchosen = (0..turns.len())
        .filter(|i| !chosen_text.contains_key(i))
        .max_by(|&a, &b| {
            let adj_a = f64::from(u8::from(
                (a > 0 && chosen_text.contains_key(&(a - 1))) || chosen_text.contains_key(&(a + 1)),
            )) * 1.5;
            let adj_b = f64::from(u8::from(
                (b > 0 && chosen_text.contains_key(&(b - 1))) || chosen_text.contains_key(&(b + 1)),
            )) * 1.5;
            (scores[a] + adj_a)
                .total_cmp(&(scores[b] + adj_b))
                .then_with(|| b.cmp(&a))
        });
    if let Some(idx) = best_unchosen {
        let rem_budget = budget.saturating_sub(used_chars);
        let is_relevant = scores[idx] > 0.0
            || (idx > 0 && chosen_text.contains_key(&(idx - 1)))
            || chosen_text.contains_key(&(idx + 1));
        if chosen_text.is_empty() || (is_relevant && rem_budget >= 256) {
            let clip_limit = if chosen_text.is_empty() {
                budget
            } else {
                rem_budget
            };
            let clipped = clip_turn_for_mode(turns[idx].text, weighted_terms, clip_limit, opts);
            chosen_text.insert(idx, clipped);
        }
    }

    // Pass 3: Restore exact source chronological order and merge contiguous
    // turns only when they share the same enclosing heading (preventing
    // cross-date heading boundaries from blurring turn anchor dates).
    let ordered: Vec<usize> = chosen_text.keys().copied().collect();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for idx in ordered {
        let cur_heading = line_map.lines[turns[idx].start_line].enclosing_heading;
        match groups.last_mut() {
            Some(group)
                if group.last().is_some_and(|&prev| {
                    prev + 1 == idx
                        && line_map.lines[turns[prev].start_line].enclosing_heading == cur_heading
                }) =>
            {
                group.push(idx);
            }
            _ => groups.push(vec![idx]),
        }
    }

    groups
        .into_iter()
        .map(|group| {
            let first = &turns[group[0]];
            let last = &turns[*group.last().expect("non-empty turn group")];
            let heading = line_map.lines[first.start_line]
                .enclosing_heading
                .map(|h| &line_map.headings[h]);
            let (p_date, p_at) = heading.and_then(|h| h.date.clone()).map_or_else(
                || (event_date.map(str::to_owned), event_at),
                |(d, ts)| (Some(d), Some(ts)),
            );
            let mut roles = BTreeSet::new();
            let mut combined = String::new();
            for (pos, &idx) in group.iter().enumerate() {
                if pos > 0 {
                    combined.push('\n');
                }
                if let Some(txt) = chosen_text.get(&idx) {
                    combined.push_str(txt);
                }
                roles.insert(turns[idx].role.as_str());
            }
            let role = if roles.len() == 1 {
                roles.into_iter().next().map(str::to_owned)
            } else {
                Some("mixed".to_owned())
            };
            Passage {
                span: line_map.span_for_lines(first.start_line, last.end_line),
                heading: heading.map(|h| h.text.clone()),
                heading_line: heading.map(|h| h.line_number),
                event_date: p_date,
                event_at: p_at,
                text: combined,
                match_field: None,
                role,
                resolved_dates: Vec::new(),
            }
        })
        .collect()
}

/// Parses speaker-labeled turns (`user:`, `assistant:`, or repeated named
/// speakers) from `line_map`, skipping YAML frontmatter and fenced code blocks.
///
/// Uses a two-pass policy: when at least two explicit standard role markers
/// (`user`/`human`/`assistant`/`ai`/`bot`/`system`) exist at column 0, only
/// standard role markers start turns so structured prose labels inside
/// assistant replies (`Pros:`, `Example:`, `Step 1:`) never split turns.
fn parse_conversation_turns<'a>(line_map: &'a LineMap) -> Vec<ConversationTurn<'a>> {
    if line_map.lines.is_empty() {
        return Vec::new();
    }
    let (_, body) = wiki_format::parse_page(&line_map.text);
    let body_offset = line_map.text.len().saturating_sub(body.len());
    let first_body_line = line_map
        .line_index_for_decoded_offset(body_offset)
        .unwrap_or(0);

    let mut std_starts: Vec<(usize, String)> = Vec::new();
    let mut named_starts: Vec<(usize, String)> = Vec::new();
    let mut fence: Option<(u8, usize)> = None;

    for line_idx in first_body_line..line_map.lines.len() {
        let rec = line_map.lines[line_idx];
        let raw_line = &line_map.text[rec.decoded_start..rec.decoded_end];
        if let Some((f_char, f_len)) = fence {
            if is_closing_fence(raw_line, f_char, f_len) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = opening_fence(raw_line) {
            fence = Some(opened);
            continue;
        }
        if let Some(role) = detect_standard_turn_role(raw_line) {
            std_starts.push((line_idx, role));
        } else if let Some(speaker) = detect_named_speaker(raw_line) {
            named_starts.push((line_idx, speaker));
        }
    }

    let starts: Vec<(usize, String)> = if std_starts.len() >= 2 {
        std_starts
    } else if named_starts.len() >= 2 {
        let mut counts = std::collections::HashMap::<&str, usize>::new();
        for (_, sp) in &named_starts {
            *counts.entry(sp.as_str()).or_insert(0) += 1;
        }
        if counts.values().any(|&c| c >= 2) {
            named_starts
                .into_iter()
                .map(|(line_idx, _)| (line_idx, "user".to_owned()))
                .collect()
        } else {
            return Vec::new();
        }
    } else {
        return Vec::new();
    };

    let mut turns = Vec::with_capacity(starts.len());
    for (ord, (start_line, role)) in starts.iter().enumerate() {
        let mut end_line = if ord + 1 < starts.len() {
            starts[ord + 1].0.saturating_sub(1)
        } else {
            line_map.lines.len().saturating_sub(1)
        };
        while end_line > *start_line {
            let rec = line_map.lines[end_line];
            if text::strip(&line_map.text[rec.decoded_start..rec.decoded_end]).is_empty() {
                end_line -= 1;
            } else {
                break;
            }
        }
        let text = line_map.slice_lines(*start_line, end_line);
        turns.push(ConversationTurn {
            role: role.clone(),
            start_line: *start_line,
            end_line,
            span: line_map.span_for_lines(*start_line, end_line),
            text,
        });
    }
    turns
}

/// Detects an explicit column-0 standard role marker (`user:`, `human:`,
/// `assistant:`, `ai:`, `bot:`, `system:`) followed by end-of-line or space.
fn detect_standard_turn_role(line: &str) -> Option<String> {
    if line.is_empty() || line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let colon = line.find(':')?;
    if colon == 0 || colon > 16 {
        return None;
    }
    let after = &line[colon + 1..];
    if !after.is_empty() && !after.starts_with(' ') {
        return None;
    }
    let label = text::strip(&line[..colon]).to_ascii_lowercase();
    match label.as_str() {
        "user" | "human" => Some("user".to_owned()),
        "assistant" | "ai" | "bot" => Some("assistant".to_owned()),
        "system" => Some("system".to_owned()),
        _ => None,
    }
}

/// Detects a column-0 capitalized named speaker (`Alice: ...`, `Sarah Garcia: ...`)
/// while excluding common prose/metadata labels.
fn detect_named_speaker(line: &str) -> Option<String> {
    const EXCLUDED: &[&str] = &[
        "session timestamp",
        "timestamp",
        "date",
        "time",
        "note",
        "summary",
        "warning",
        "tip",
        "example",
        "pros",
        "cons",
        "step",
        "title",
        "desc",
        "author",
        "source",
        "status",
        "result",
        "answer",
        "question",
        "context",
        "http",
        "https",
    ];
    if line.is_empty() || line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let colon = line.find(':')?;
    if colon == 0 || colon > 32 {
        return None;
    }
    if !line[colon + 1..].starts_with(' ') {
        return None;
    }
    let label = text::strip(&line[..colon]);
    let words: Vec<&str> = text::split(label).collect();
    if words.is_empty() || words.len() > 3 {
        return None;
    }
    let low = label.to_ascii_lowercase();
    if EXCLUDED.contains(&low.as_str()) {
        return None;
    }
    if words.iter().all(|w| {
        let mut chars = w.chars();
        chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && chars.all(|c| unicode::ALPHA.contains(c) || c == '-')
    }) {
        return Some(low);
    }
    None
}

/// Clips an oversized single turn on sentence boundaries centered around its
/// highest-scoring sentence so no excerpt is ever empty or truncated mid-word.
fn clip_turn_by_sentences(
    turn_text: &str,
    weighted_terms: &[(String, f64)],
    max_chars: usize,
) -> String {
    if turn_text.chars().count() <= max_chars {
        return turn_text.to_owned();
    }
    // Preserve the speaker prefix (e.g., "User: ") at the front.
    let (prefix, rest) = match turn_text.find(": ") {
        Some(pos) if pos <= 32 => (&turn_text[..pos + 2], &turn_text[pos + 2..]),
        _ => ("", turn_text),
    };
    let mut sentences: Vec<&str> = Vec::new();
    let mut start = 0_usize;
    for (idx, ch) in rest.char_indices() {
        if matches!(ch, '.' | '!' | '?' | '\n') {
            let end = idx + ch.len_utf8();
            let seg = text::strip(&rest[start..end]);
            if !seg.is_empty() {
                sentences.push(seg);
            }
            start = end;
        }
    }
    if start < rest.len() {
        let seg = text::strip(&rest[start..]);
        if !seg.is_empty() {
            sentences.push(seg);
        }
    }
    if sentences.is_empty() {
        return trim_around_hit(turn_text, max_chars);
    }

    let best_idx = sentences
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let low = s.to_ascii_lowercase();
            let score: f64 = weighted_terms
                .iter()
                .filter(|(t, _)| low.contains(t.as_str()))
                .map(|(_, w)| *w)
                .sum();
            (i, score)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map_or(0, |(i, _)| i);

    let budget = max_chars
        .saturating_sub(prefix.chars().count() + 10)
        .max(64);
    let mut lo = best_idx;
    let mut hi = best_idx;
    let mut used = sentences[best_idx].chars().count();
    loop {
        let mut grew = false;
        if lo > 0 {
            let add = sentences[lo - 1].chars().count() + 1;
            if used + add <= budget {
                lo -= 1;
                used += add;
                grew = true;
            }
        }
        if hi + 1 < sentences.len() {
            let add = sentences[hi + 1].chars().count() + 1;
            if used + add <= budget {
                hi += 1;
                used += add;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }

    let joined = sentences[lo..=hi].join(" ");
    let body = if joined.chars().count() > budget {
        trim_around_hit(&joined, budget)
    } else {
        joined
    };
    let mut out = String::from(prefix);
    if lo > 0 {
        out.push_str("... ");
    }
    out.push_str(&body);
    if hi + 1 < sentences.len() {
        out.push_str(" ...");
    }
    out
}

/// Dispatches oversized-turn clipping to multi-window sentence selection when
/// `--focused` mode is active, preserving standard single-window
/// behavior otherwise.
fn clip_turn_for_mode(
    turn_text: &str,
    weighted_terms: &[(String, f64)],
    max_chars: usize,
    opts: &ConversationOptions<'_>,
) -> String {
    if opts.focused {
        clip_turn_multi_window(turn_text, weighted_terms, max_chars, opts.prefer_operands)
    } else {
        clip_turn_by_sentences(turn_text, weighted_terms, max_chars)
    }
}

/// Multi-window sentence clipping for oversized turns: greedily selects up to
/// 3 seed sentences maximizing uncovered query-term IDF weight (plus numeric/
/// date operands when requested), expands each window symmetrically within the
/// budget, merges overlapping spans, and emits them in source order.
fn clip_turn_multi_window(
    turn_text: &str,
    weighted_terms: &[(String, f64)],
    max_chars: usize,
    prefer_operands: bool,
) -> String {
    if turn_text.chars().count() <= max_chars {
        return turn_text.to_owned();
    }
    let (prefix, rest) = match turn_text.find(": ") {
        Some(pos) if pos <= 32 => (&turn_text[..pos + 2], &turn_text[pos + 2..]),
        _ => ("", turn_text),
    };
    let mut sentences: Vec<&str> = Vec::new();
    let mut start = 0_usize;
    for (idx, ch) in rest.char_indices() {
        if matches!(ch, '.' | '!' | '?' | '\n') {
            let end = idx + ch.len_utf8();
            let seg = text::strip(&rest[start..end]);
            if !seg.is_empty() {
                sentences.push(seg);
            }
            start = end;
        }
    }
    if start < rest.len() {
        let seg = text::strip(&rest[start..]);
        if !seg.is_empty() {
            sentences.push(seg);
        }
    }
    if sentences.is_empty() {
        return trim_around_hit(turn_text, max_chars);
    }

    let budget = max_chars
        .saturating_sub(prefix.chars().count() + 18)
        .max(64);

    // Precompute matched query-term indices and operand presence per sentence
    // in a single linear token pass (avoids O(sentences * terms * 7) rescans).
    let matcher = QueryTermIndex::new(weighted_terms, &[]);
    let mut word_buf = String::with_capacity(64);
    let mut sent_terms: Vec<Vec<usize>> = Vec::with_capacity(sentences.len());
    let mut sent_operand: Vec<bool> = Vec::with_capacity(sentences.len());
    for s in &sentences {
        let (matched, has_digit) = matcher.matched_term_indices(s, &mut word_buf);
        sent_operand.push(prefer_operands && has_digit);
        sent_terms.push(matched);
    }

    // Greedily pick up to 3 distinct seed sentences maximizing uncovered IDF gain.
    let mut covered_terms = vec![false; weighted_terms.len()];
    let mut seeds: Vec<usize> = Vec::new();
    let max_seeds = 3_usize.min(sentences.len());
    for _ in 0..max_seeds {
        let mut best: Option<(usize, f64)> = None;
        for i in 0..sentences.len() {
            if seeds.iter().any(|&s| s.abs_diff(i) <= 1) {
                continue;
            }
            let mut gain = 0.0_f64;
            for &t_idx in &sent_terms[i] {
                let w = weighted_terms[t_idx].1;
                if !covered_terms[t_idx] {
                    gain += w;
                } else {
                    gain += w * 0.20;
                }
            }
            if sent_operand[i] && (!sent_terms[i].is_empty() || !seeds.is_empty()) {
                gain += 1.25;
            }
            if gain <= 0.0 && !seeds.is_empty() {
                continue;
            }
            let better = match best {
                None => true,
                Some((prev_i, prev_g)) => {
                    gain > prev_g + 1e-12 || ((gain - prev_g).abs() <= 1e-12 && i < prev_i)
                }
            };
            if better {
                best = Some((i, gain));
            }
        }
        let Some((pick, gain)) = best else {
            break;
        };
        if !seeds.is_empty() && gain <= 0.0 {
            break;
        }
        for &t_idx in &sent_terms[pick] {
            covered_terms[t_idx] = true;
        }
        seeds.push(pick);
    }
    if seeds.is_empty() {
        seeds.push(0);
    }

    // Initialize windows on chosen seeds (respecting budget) and expand round-robin.
    let mut windows: Vec<(usize, usize)> = Vec::new();
    let mut used = 0_usize;
    for seed in seeds {
        let s_len = sentences[seed].chars().count();
        if windows.is_empty() || used + s_len + 5 <= budget {
            windows.push((seed, seed));
            used += s_len + if windows.len() > 1 { 5 } else { 0 };
        }
    }

    loop {
        let mut grew = false;
        for win in &mut windows {
            if win.0 > 0 {
                let add = sentences[win.0 - 1].chars().count() + 1;
                if used + add <= budget {
                    win.0 -= 1;
                    used += add;
                    grew = true;
                }
            }
            if win.1 + 1 < sentences.len() {
                let add = sentences[win.1 + 1].chars().count() + 1;
                if used + add <= budget {
                    win.1 += 1;
                    used += add;
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }

    // Sort and merge overlapping/adjacent sentence windows.
    windows.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(windows.len());
    for (lo, hi) in windows {
        if let Some(prev) = merged.last_mut()
            && lo <= prev.1 + 1
        {
            prev.1 = prev.1.max(hi);
        } else {
            merged.push((lo, hi));
        }
    }

    let mut body = String::new();
    for (idx, &(lo, hi)) in merged.iter().enumerate() {
        if idx > 0 {
            body.push_str(" ... ");
        }
        body.push_str(&sentences[lo..=hi].join(" "));
    }
    let body = if body.chars().count() > budget {
        trim_around_hit(&body, budget)
    } else {
        body
    };
    let first_lo = merged.first().map_or(0, |&(lo, _)| lo);
    let last_hi = merged.last().map_or(0, |&(_, hi)| hi);
    let mut out = String::from(prefix);
    if first_lo > 0 {
        out.push_str("... ");
    }
    out.push_str(&body);
    if last_hi + 1 < sentences.len() {
        out.push_str(" ...");
    }
    out
}

/// Deterministic morphological stemmer matching `contains_term_boundary`'s
/// exact precision floor (`stem.len() >= 5` across `ing/es/ed/er/ly/s/d`).
fn normalize_morph_stem(word_lower: &str) -> &str {
    if word_lower.len() >= 6 {
        for suffix in ["ing", "es", "ed", "er", "ly", "s", "d"] {
            if let Some(stem) = word_lower.strip_suffix(suffix)
                && stem.len() >= 5
            {
                return stem;
            }
        }
    }
    word_lower
}

/// Precomputed single-pass query term matcher used by focused conversational
/// scoring and multi-window sentence clipping.
struct QueryTermIndex {
    weights: Vec<f64>,
    facet_masks: Vec<u32>,
    exact_map: std::collections::HashMap<String, Vec<usize>>,
    stem_map: std::collections::HashMap<String, Vec<usize>>,
    /// Fallback non-single-token terms (e.g. hyphenated `"high-tech"` or multi-word).
    phrase_terms: Vec<(usize, String)>,
}

impl QueryTermIndex {
    fn new(weighted_terms: &[(String, f64)], term_facet_masks: &[u32]) -> Self {
        let mut weights = Vec::with_capacity(weighted_terms.len());
        let mut facet_masks = Vec::with_capacity(weighted_terms.len());
        let mut exact_map: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::with_capacity(weighted_terms.len());
        let mut stem_map: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::with_capacity(weighted_terms.len());
        let mut phrase_terms = Vec::new();

        for (idx, (raw_term, weight)) in weighted_terms.iter().enumerate() {
            weights.push(*weight);
            facet_masks.push(term_facet_masks.get(idx).copied().unwrap_or(0));
            let term = text::lower(raw_term);
            let is_single_token =
                !term.is_empty() && term.chars().all(|c| unicode::ALNUM.contains(c));
            if is_single_token {
                exact_map.entry(term.clone()).or_default().push(idx);
                if term.len() >= 5 {
                    let stem = normalize_morph_stem(&term);
                    if stem.len() >= 5 {
                        stem_map.entry(stem.to_owned()).or_default().push(idx);
                    }
                    // Also register every valid >=5-char prefix stem matching
                    // `contains_term_boundary` (e.g. `improvements` -> `improvement`).
                    if term.len() >= 6 {
                        for suffix in ["ing", "es", "ed", "er", "ly", "s", "d"] {
                            if let Some(s) = term.strip_suffix(suffix)
                                && s.len() >= 5
                                && s != stem
                            {
                                stem_map.entry(s.to_owned()).or_default().push(idx);
                            }
                        }
                    }
                }
            } else if !term.is_empty() {
                phrase_terms.push((idx, term));
            }
        }
        Self {
            weights,
            facet_masks,
            exact_map,
            stem_map,
            phrase_terms,
        }
    }

    /// Scans `text` in a single zero-allocation pass, returning
    /// `(distinct_idf_score, matched_facet_mask, has_ascii_digit)`.
    fn score_text(&self, text: &str, word_buf: &mut String, state: &mut [u8]) -> (f64, u32, bool) {
        let n_terms = self.weights.len();
        if n_terms == 0 {
            return (0.0, 0, text.bytes().any(|b| b.is_ascii_digit()));
        }
        state.fill(0);
        let mut lex = 0.0_f64;
        let mut fmask = 0_u32;
        let mut has_digit = false;

        let mut mark_term = |t_idx: usize, _exact: bool| {
            if state[t_idx] == 0 {
                state[t_idx] = 1;
                lex += self.weights[t_idx];
                fmask |= self.facet_masks[t_idx];
            }
        };

        word_buf.clear();
        for ch in text.chars() {
            if ch.is_ascii_digit() {
                has_digit = true;
            }
            if unicode::ALNUM.contains(ch) {
                if ch.is_ascii() {
                    word_buf.push(ch.to_ascii_lowercase());
                } else {
                    match unicode::LOWER.get(ch) {
                        Some(mapped) => word_buf.push_str(mapped),
                        None => word_buf.push(ch),
                    }
                }
            } else if !word_buf.is_empty() {
                self.match_word(word_buf.as_str(), &mut mark_term);
                word_buf.clear();
            }
        }
        if !word_buf.is_empty() {
            self.match_word(word_buf.as_str(), &mut mark_term);
            word_buf.clear();
        }
        if !self.phrase_terms.is_empty() {
            let low = text.to_ascii_lowercase();
            for (t_idx, phrase) in &self.phrase_terms {
                if contains_term_boundary(&low, phrase.as_str()) {
                    mark_term(*t_idx, true);
                }
            }
        }
        (lex, fmask, has_digit)
    }

    fn matched_term_indices(&self, text: &str, word_buf: &mut String) -> (Vec<usize>, bool) {
        let n_terms = self.weights.len();
        let mut seen = vec![false; n_terms];
        let mut matched = Vec::new();
        let mut has_digit = false;
        let mut mark_term = |t_idx: usize, _exact: bool| {
            if !seen[t_idx] {
                seen[t_idx] = true;
                matched.push(t_idx);
            }
        };
        word_buf.clear();
        for ch in text.chars() {
            if ch.is_ascii_digit() {
                has_digit = true;
            }
            if unicode::ALNUM.contains(ch) {
                if ch.is_ascii() {
                    word_buf.push(ch.to_ascii_lowercase());
                } else {
                    match unicode::LOWER.get(ch) {
                        Some(mapped) => word_buf.push_str(mapped),
                        None => word_buf.push(ch),
                    }
                }
            } else if !word_buf.is_empty() {
                self.match_word(word_buf.as_str(), &mut mark_term);
                word_buf.clear();
            }
        }
        if !word_buf.is_empty() {
            self.match_word(word_buf.as_str(), &mut mark_term);
            word_buf.clear();
        }
        if !self.phrase_terms.is_empty() {
            let low = text.to_ascii_lowercase();
            for (t_idx, phrase) in &self.phrase_terms {
                if contains_term_boundary(&low, phrase.as_str()) {
                    mark_term(*t_idx, true);
                }
            }
        }
        (matched, has_digit)
    }

    #[inline]
    fn match_word(&self, word: &str, mark: &mut impl FnMut(usize, bool)) {
        if let Some(indices) = self.exact_map.get(word) {
            for &i in indices {
                mark(i, true);
            }
        }
        if word.len() >= 5 {
            if let Some(indices) = self.stem_map.get(word) {
                for &i in indices {
                    mark(i, false);
                }
            }
            if word.len() >= 6 {
                for suffix in ["ing", "es", "ed", "er", "ly", "s", "d"] {
                    if let Some(stem) = word.strip_suffix(suffix)
                        && stem.len() >= 5
                        && let Some(indices) = self.stem_map.get(stem)
                    {
                        for &i in indices {
                            mark(i, false);
                        }
                    }
                }
            }
        }
    }
}

/// Binary-search check for any span `(s, e)` overlapping `[start, end)`.
fn overlaps_any_sorted(spans: &[(u64, u64)], start: u64, end: u64) -> bool {
    let hi = spans.partition_point(|&(s, _)| s < end);
    spans[..hi].iter().rev().any(|&(_, e)| e > start)
}

/// Binary-search max score across spans `(s, e, sc)` overlapping `[start, end)`.
fn max_overlapping_score(spans: &[(u64, u64, f64)], start: u64, end: u64) -> f64 {
    let hi = spans.partition_point(|&(s, _, _)| s < end);
    let mut best = 0.0_f64;
    for &(_, e, sc) in spans[..hi].iter().rev() {
        if e > start && sc > best {
            best = sc;
        }
    }
    best
}

/// Binary-search OR-ed facet bitmask across spans `(s, e, mask)` overlapping `[start, end)`.
fn overlapping_facet_mask(spans: &[(u64, u64, u32)], start: u64, end: u64) -> u32 {
    let hi = spans.partition_point(|&(s, _, _)| s < end);
    let mut mask = 0_u32;
    for &(_, e, m) in spans[..hi].iter().rev() {
        if e > start {
            mask |= m;
        }
    }
    mask
}

/// Token-boundary-aware term matcher (`haystack_lower` and `term_lower` are
/// already ASCII-lowercased). Prevents short substrings (`car` in `career`,
/// `age` in `language`) from spuriously scoring while permitting common English
/// inflections (`-ies`/`-ied` <-> `-y`, `s`, `es`, `ed`, `d`, `ing`, `er`, `ly`).
pub(crate) fn contains_term_boundary(haystack_lower: &str, term_lower: &str) -> bool {
    if contains_term_boundary_exact(haystack_lower, term_lower) {
        return true;
    }
    // `-ies`/`-ied` <-> `-y` inflection parity (`hobbies` <-> `hobby`, `married` <-> `marry`).
    if term_lower.len() >= 5 {
        if let Some(base) = term_lower
            .strip_suffix("ies")
            .or_else(|| term_lower.strip_suffix("ied"))
            && base.len() >= 2
        {
            let y_form = format!("{base}y");
            if contains_term_boundary_exact(haystack_lower, &y_form) {
                return true;
            }
        }
        if let Some(base) = term_lower.strip_suffix('y')
            && base.len() >= 2
        {
            for suf in ["ies", "ied"] {
                let inflected = format!("{base}{suf}");
                if contains_term_boundary_exact(haystack_lower, &inflected) {
                    return true;
                }
            }
        }
    }
    // Reverse inflection fallback (`gardening` -> `garden`, `pets` -> `pet`, `moved` -> `move`).
    if term_lower.len() >= 6 {
        for suffix in ["ing", "es", "ed", "er", "ly", "s"] {
            if let Some(stem) = term_lower.strip_suffix(suffix)
                && stem.len() >= 4
                && contains_term_boundary_exact(haystack_lower, stem)
            {
                return true;
            }
        }
    } else if term_lower.len() >= 4 {
        if let Some(stem) = term_lower.strip_suffix('s')
            && !stem.ends_with('s')
            && stem.len() >= 3
            && contains_term_boundary_exact(haystack_lower, stem)
        {
            return true;
        }
        if let Some(stem) = term_lower.strip_suffix("ed")
            && stem.len() >= 3
            && (contains_term_boundary_exact(haystack_lower, stem)
                || contains_term_boundary_exact(haystack_lower, &format!("{stem}e")))
        {
            return true;
        }
    }
    false
}

/// Core Unicode-boundary token matcher for a single lowercased term.
fn contains_term_boundary_exact(haystack_lower: &str, term_lower: &str) -> bool {
    if term_lower.is_empty() || haystack_lower.len() < term_lower.len() {
        return false;
    }
    let t_len = term_lower.len();
    let mut search_from = 0_usize;
    while let Some(rel) = haystack_lower[search_from..].find(term_lower) {
        let pos = search_from + rel;
        let left_ok = haystack_lower[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| !unicode::ALNUM.contains(c));
        if left_ok {
            let after = pos + t_len;
            let right_ok = haystack_lower[after..]
                .chars()
                .next()
                .is_none_or(|c| !unicode::ALNUM.contains(c));
            if right_ok {
                return true;
            }
            if t_len >= 3 {
                let tail = &haystack_lower[after..];
                let suffixes: &[&str] = if t_len >= 5 {
                    &["ing", "es", "ed", "er", "ly", "s", "d"]
                } else if term_lower.ends_with('e') {
                    &["s", "d"]
                } else {
                    &["s", "ed"]
                };
                for suffix in suffixes {
                    if let Some(rest) = tail.strip_prefix(suffix)
                        && rest
                            .chars()
                            .next()
                            .is_none_or(|c| !unicode::ALNUM.contains(c))
                    {
                        return true;
                    }
                }
            }
        }
        let step = if term_lower.bytes().all(|b| b.is_ascii_alphanumeric()) {
            t_len
        } else {
            1
        };
        search_from = (pos + step).min(haystack_lower.len());
        while search_from < haystack_lower.len() && !haystack_lower.is_char_boundary(search_from) {
            search_from += 1;
        }
    }
    false
}

/// Returns whether `lower` contains a topical transition or milestone cue
/// helpful when building deterministic chronological outlines.
fn has_milestone_cue(lower: &str) -> bool {
    const CUES: &[&str] = &[
        "started",
        "starting",
        "finished",
        "completed",
        "decided",
        "moved",
        "set up",
        "setting up",
        "implemented",
        "implementing",
        "added",
        "adding",
        "switched",
        "updated",
        "planned",
        "launched",
        "visited",
        "bought",
        "first ",
        "next ",
        "finally",
    ];
    CUES.iter().any(|cue| lower.contains(cue))
}

/// Computes lexical novelty (`0.0..=1.2`) of a candidate outline turn against
/// previously chosen outline tokens so repeated discussion turns are deduplicated.
fn compute_lexical_novelty(text: &str, seen: &BTreeSet<String>) -> f64 {
    let mut total = 0_usize;
    let mut novel = 0_usize;
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            if cur.len() >= 5 {
                total += 1;
                if !seen.contains(&cur) {
                    novel += 1;
                }
            }
            cur.clear();
        }
    }
    if cur.len() >= 5 {
        total += 1;
        if !seen.contains(&cur) {
            novel += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        1.2 * (f64::from(u32::try_from(novel).unwrap_or(0))
            / f64::from(u32::try_from(total).unwrap_or(1)))
    }
}

/// Records long content tokens from an outline turn into `seen` for novelty scoring.
fn record_novelty_tokens(text: &str, seen: &mut BTreeSet<String>) {
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            if cur.len() >= 5 {
                seen.insert(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.len() >= 5 {
        seen.insert(cur);
    }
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
                    role: None,
                    resolved_dates: Vec::new(),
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
                    role: None,
                    resolved_dates: Vec::new(),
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

    #[test]
    fn conversation_passages_preserve_user_turns_and_clip_oversized_turns() {
        let filler = "commute ".repeat(120);
        let doc = format!(
            "---\ntitle: Session 1\nevent_date: '2023-05-02'\n---\n\
             # Session 1\n\n\
             Session timestamp: 2023-05-02T14:30:00Z\n\n\
             user: My daily commute takes 45 minutes by train.\n\
             assistant: That sounds manageable! Here is a long essay about {filler} tips.\n\
             user: Also I bought a new Nike running shoe yesterday.\n\
             assistant: Nice choice on the Nike shoes.\n"
        );
        let queries = vec![
            "daily".to_owned(),
            "commute".to_owned(),
            "minutes".to_owned(),
        ];
        let passages = build_conversation_passages(
            doc.as_bytes(),
            &queries,
            &[],
            Some("2023-05-02"),
            None,
            400,
        );
        assert!(!passages.is_empty());
        let combined: String = passages
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            combined.contains("45 minutes"),
            "must keep concise user fact despite verbose assistant reply"
        );
        assert_eq!(passages[0].event_date.as_deref(), Some("2023-05-02"));

        // Oversized single turn clips on sentence boundary around matching sentence.
        let huge_turn = format!(
            "---\ntitle: Huge\n---\n\
             user: {} My spare screwdriver is a Torx T5. {}\n\
             assistant: Noted.\n",
            "Unrelated background sentence. ".repeat(40),
            "More unrelated tail text. ".repeat(40),
        );
        let clipped = build_conversation_passages(
            huge_turn.as_bytes(),
            &["screwdriver".to_owned(), "Torx".to_owned()],
            &[],
            None,
            None,
            300,
        );
        assert!(!clipped.is_empty());
        assert!(clipped[0].text.contains("Torx T5"));

        // Plain non-conversational Markdown returns empty (defers to standard passages).
        let plain = b"---\ntitle: Doc\n---\n# Heading\nJust regular prose without speaker turns.\n";
        assert!(
            build_conversation_passages(plain, &["prose".to_owned()], &[], None, None, 400)
                .is_empty()
        );
    }

    #[test]
    fn focused_multi_window_clipping_and_token_boundaries_preserve_distant_facts() {
        // Token-boundary matcher rejects short substring & Unicode collisions, accepts inflections.
        assert!(!contains_term_boundary("career path in carpentry", "car"));
        assert!(!contains_term_boundary("visiting a café downtown", "caf"));
        assert!(contains_term_boundary("my car broke down", "car"));
        assert!(contains_term_boundary(
            "attending a gardening workshop",
            "garden"
        ));
        assert!(contains_term_boundary("planted a new garden", "gardening"));
        assert!(!contains_term_boundary("bookmark the page", "book"));

        // Long turn where entity name is near start and answer year (`2014`) is far away:
        // Multi-window focused clipping must retain BOTH sentences within a tight budget.
        let filler = "Background procedural detail about contract filings. ".repeat(35);
        let doc = format!(
            "---\ntitle: Case Review\nevent_date: '2023-05-10'\n---\n\
             user: Let us review the Acme v Northwind Holdings Ltd dispute. {filler} \
             The construction of the warehouse facility began in 2014 under the builder contract. {filler}\n\
             assistant: Understood.\n"
        );
        let weights = vec![
            ("acme".to_owned(), 4.2),
            ("northwind".to_owned(), 3.8),
            ("construction".to_owned(), 3.2),
            ("began".to_owned(), 2.5),
            ("year".to_owned(), 1.5),
        ];
        let opts = ConversationOptions {
            weighted_terms: &weights,
            term_facet_masks: &[],
            scored_spans: &[],
            facet_spans: &[],
            focused: true,
            prefer_operands: true,
            prefer_assistant: false,
            outline_buckets: 0,
        };
        let passages = build_conversation_passages_with_options(
            doc.as_bytes(),
            &[],
            &[],
            Some("2023-05-10"),
            None,
            500,
            &opts,
        );
        assert_eq!(passages.len(), 1);
        assert!(
            passages[0].text.contains("Northwind"),
            "must preserve entity sentence: {}",
            passages[0].text
        );
        assert!(
            passages[0].text.contains("2014"),
            "must preserve distant construction-year sentence: {}",
            passages[0].text
        );
    }

    #[test]
    fn facet_preserving_turn_reservation_and_word_boundaries() {
        // Word-bounded `age` must not match inside `language` or `page`, while
        // `-ies`/`-ied` <-> `-y` inflections match across boundaries.
        assert!(contains_term_boundary("what is her age today", "age"));
        assert!(!contains_term_boundary(
            "favorite programming language",
            "age"
        ));
        assert!(!contains_term_boundary("front page summary", "age"));
        assert!(!contains_term_boundary("credit card statement", "car"));
        assert!(contains_term_boundary("they moved to boston", "move"));
        assert!(contains_term_boundary(
            "my favorite hobby is pottery",
            "hobbies"
        ));
        assert!(contains_term_boundary("listing new hobbies", "hobby"));

        // Multi-facet page: facet 0 has repeated verbose turns; facet 1 has one concise
        // turn. Pass 0b must preserve both facets inside the tight turn budget.
        let doc = "---\ntitle: Dual Facet\nevent_date: '2024-04-01'\n---\n\
            user: Tell me about telescope optics and telescope mirrors.\n\
            assistant: Telescope optics rely on parabolic telescope mirrors and careful telescope collimation.\n\
            user: Also remind me about telescope eyepiece magnification.\n\
            assistant: Telescope magnification depends on eyepiece focal length and telescope aperture.\n\
            user: By the way, my bicycle uses ceramic bearings.\n\
            assistant: Ceramic bearings reduce friction on road bicycles.\n";
        let weights = vec![
            ("telescope".to_owned(), 3.0),
            ("optics".to_owned(), 2.5),
            ("bicycle".to_owned(), 2.4),
        ];
        let masks = vec![1_u32, 1_u32, 2_u32];
        let opts = ConversationOptions {
            weighted_terms: &weights,
            term_facet_masks: &masks,
            scored_spans: &[],
            facet_spans: &[],
            focused: true,
            prefer_operands: false,
            prefer_assistant: false,
            outline_buckets: 0,
        };
        let passages = build_conversation_passages_with_options(
            doc.as_bytes(),
            &[],
            &[],
            Some("2024-04-01"),
            None,
            260,
            &opts,
        );
        let combined: String = passages
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            combined.contains("telescope"),
            "missing facet 0: {combined}"
        );
        assert!(combined.contains("bicycle"), "missing facet 1: {combined}");
    }
}
